//! The bundled EDA tools: which files they consist of, the environment they run in, and the job
//! that ends them together with everything they started.

mod job;
mod lock;
mod process;

pub use lock::{IntegrityReport, Lock, LockError, LockedTool, ToolSource, Verify};
pub use process::{Exit, ExitCause, ToolCommand};

use eda_core::CanonPath;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    Verilator,
    Iverilog,
    Vvp,
    Yosys,
    /// Runs [`Toolchain::slang_module`].
    Wasmtime,
    Svls,
    VeribleLs,
    VeribleFormat,
}

impl Tool {
    fn relative_path(self) -> &'static str {
        match self {
            // `verilator` itself is a Perl script. The binary behind it takes the same options.
            Self::Verilator => "verilator/bin/verilator_bin",
            Self::Iverilog => "iverilog/bin/iverilog",
            Self::Vvp => "iverilog/bin/vvp",
            Self::Yosys => "yosys/bin/yosys",
            Self::Wasmtime => "yosys/slang/wasmtime",
            Self::Svls => "lsp/svls",
            Self::VeribleLs => "lsp/verible-verilog-ls",
            Self::VeribleFormat => "lsp/verible-verilog-format",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ToolchainError {
    #[error("no toolchain at {0}: run tools/fetch-toolchains.ps1")]
    Missing(PathBuf),
    #[error("{0}")]
    Lock(#[from] LockError),
    #[error("the toolchain does not match manifest.lock:\n{0}")]
    Integrity(IntegrityReport),
    #[error(
        "the toolchain path `{0}` contains a space, which GNU make cannot handle, and the volume \
         has no short names; move the toolchain"
    )]
    SpaceInPath(PathBuf),
}

/// Directories on the child's `PATH`, in order.
///
/// `mingw-llvm/busybox/bin` holds `sh`, `uname`, `xargs`, `cat` and `make`. Verilator's makefiles
/// call all of them, and none is on a stock Windows machine.
const PATH: &[&str] = &[
    "mingw-llvm/bin",
    "verilator/bin",
    "iverilog/bin",
    "yosys/bin",
    "lsp",
    "mingw-llvm/busybox/bin",
];

/// The only variables inherited from the parent process.
const INHERITED: &[&str] = &["SYSTEMROOT", "TEMP", "TMP", "COMSPEC"];

/// A toolchain whose files matched `manifest.lock`.
///
/// [`Toolchain::open`] is the only constructor and [`Toolchain::command`] the only way to start a
/// tool, so nothing unverified can run.
#[derive(Clone, Debug)]
pub struct Toolchain {
    /// Without whitespace, so that it can appear in a makefile.
    root: PathBuf,
    uvm_home: CanonPath,
    hash: [u8; 32],
}

impl Toolchain {
    /// `toolchains` next to the executable, or next to its folder if that is `bin`, where the setup
    /// program puts the commands. A build in Cargo's `target` directory also finds the one of its
    /// repository.
    ///
    /// The workspace is never searched: a repository from the internet could bring tools of its own
    /// together with a matching `manifest.lock`.
    pub fn locate() -> Option<PathBuf> {
        let executable = std::env::current_exe().ok()?;
        let directory = executable.parent()?;
        let is_development = directory.components().any(|part| part.as_os_str() == "target");
        let levels = match directory.file_name() {
            _ if is_development => usize::MAX,
            Some(name) if name == "bin" => 2,
            _ => 1,
        };
        let mut candidates = directory.ancestors().take(levels).map(|dir| dir.join("toolchains"));
        candidates.find(|dir| dir.join(lock::LOCK_NAME).is_file())
    }

    pub fn open(root: &Path, verify: Verify) -> Result<Self, ToolchainError> {
        let missing = |_| ToolchainError::Missing(root.to_path_buf());
        let canon = CanonPath::new(root).map_err(missing)?;
        let lock = Lock::read(canon.as_path())?;
        let report = lock.verify(canon.as_path(), verify)?;
        if !report.is_clean() {
            return Err(ToolchainError::Integrity(report));
        }
        let root = eda_core::space_free_alias(canon.as_path())
            .ok_or_else(|| ToolchainError::SpaceInPath(canon.as_path().to_path_buf()))?;
        let uvm_home = CanonPath::new(canon.as_path().join("uvm/src")).map_err(missing)?;
        Ok(Self { root, uvm_home, hash: lock.content_hash() })
    }

    /// Changes whenever any locked file does. Part of every build key.
    pub fn hash(&self) -> &[u8; 32] {
        &self.hash
    }

    pub fn uvm_home(&self) -> &CanonPath {
        &self.uvm_home
    }

    /// Path inside the toolchain with forward slashes.
    pub fn tool_path(&self, relative: &str) -> String {
        eda_core::to_tool_string(self.root.join(relative))
    }

    /// Yosys with the slang front end, compiled ahead of time from WebAssembly. There is no native
    /// Windows build of that combination.
    pub fn slang_module(&self) -> String {
        self.tool_path("yosys/slang/yosys.cwasm")
    }

    /// For programs that start the tool themselves and cannot pass an environment on.
    pub fn program(&self, tool: Tool) -> String {
        self.tool_path(tool.relative_path()) + std::env::consts::EXE_SUFFIX
    }

    pub fn command(&self, tool: Tool, cwd: &Path) -> ToolCommand {
        ToolCommand::new(self.program(tool), cwd, self.environment())
    }

    /// A simulation built by these tools runs in the same environment. UVM needs it: Verilator's
    /// runtime starts `z3` from `PATH` to solve constraints.
    pub fn simulation(&self, executable: &Path, cwd: &Path) -> ToolCommand {
        ToolCommand::new(executable, cwd, self.environment())
    }

    fn environment(&self) -> Vec<(OsString, OsString)> {
        let mut environment: Vec<(OsString, OsString)> = INHERITED
            .iter()
            .filter_map(|name| Some((OsString::from(name), std::env::var_os(name)?)))
            .collect();
        let path = std::env::join_paths(PATH.iter().map(|dir| {
            let dir = self.root.join(dir);
            if cfg!(windows) { dir.to_string_lossy().replace('/', "\\").into() } else { dir }
        }))
        .expect("a verified toolchain path contains no separator");
        environment.push(("PATH".into(), path));
        for (name, value) in [
            ("VERILATOR_ROOT", "verilator"),
            // Yosys finds its data relative to its own executable and ignores this variable.
            ("YOSYS_DATADIR", "yosys/share"),
            ("UVM_HOME", "uvm/src"),
        ] {
            environment.push((name.into(), self.tool_path(value).into()));
        }
        environment
    }
}
