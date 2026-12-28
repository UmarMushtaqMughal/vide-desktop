use serde::{Serialize, Serializer};
use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// An absolute path that exists, with one spelling per file.
///
/// `std::fs::canonicalize` yields `\\?\C:\...` on Windows. That form is right for identity but no
/// EDA tool here accepts it: the prefix switches off separator translation, so `\\?\` and forward
/// slashes cannot be combined, and GNU make and MinGW programs reject it outright. The prefix is
/// therefore dropped and [`CanonPath::to_tool`] is the only way paths reach a command line.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CanonPath(Arc<Path>);

impl CanonPath {
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        let full = std::fs::canonicalize(path.as_ref())?;
        Ok(Self(strip_verbatim(full).into()))
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }

    /// Forward slashes, no `\\?\` prefix.
    pub fn to_tool(&self) -> String {
        to_tool_string(&self.0)
    }

    /// Path relative to `root` with forward slashes, or `None` when it lies elsewhere.
    pub fn relative_to(&self, root: &CanonPath) -> Option<String> {
        self.0.strip_prefix(&root.0).ok().map(to_tool_string)
    }

    /// Workspace-relative where possible, so that a key survives moving the workspace.
    pub fn key_name(&self, root: &CanonPath) -> String {
        self.relative_to(root).unwrap_or_else(|| self.to_tool())
    }
}

impl AsRef<Path> for CanonPath {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl fmt::Debug for CanonPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.to_tool())
    }
}

impl fmt::Display for CanonPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_tool())
    }
}

impl Serialize for CanonPath {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_tool())
    }
}

#[cfg(windows)]
fn strip_verbatim(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{share}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

#[cfg(not(windows))]
fn strip_verbatim(path: PathBuf) -> PathBuf {
    path
}

/// The spelling handed to EDA tools. Backslash is only a separator on Windows; elsewhere it is a
/// legal character in a file name and stays as it is.
pub fn to_tool_string(path: impl AsRef<Path>) -> String {
    let text = path.as_ref().to_string_lossy();
    if cfg!(windows) {
        text.trim_start_matches(r"\\?\").replace('\\', "/")
    } else {
        text.into_owned()
    }
}

/// A spelling of an existing directory without whitespace.
///
/// Verilator's makefiles stop with an error when the build directory contains a space, and quoting
/// does not help because GNU make splits words before any quoting applies. Windows keeps 8.3
/// aliases on most volumes; `None` means the caller has to build somewhere else.
pub fn space_free_alias(dir: &Path) -> Option<PathBuf> {
    let has_space = |path: &Path| path.to_string_lossy().contains(char::is_whitespace);
    if !has_space(dir) {
        return Some(dir.to_path_buf());
    }
    short_path(dir).filter(|alias| !has_space(alias))
}

#[cfg(windows)]
fn short_path(path: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut buffer = vec![0u16; 1024];
    // SAFETY: `wide` is NUL terminated and `buffer` is writable for the length passed.
    let length =
        unsafe { GetShortPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) };
    let length = length as usize;
    (length > 0 && length < buffer.len())
        .then(|| PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length])))
}

#[cfg(not(windows))]
fn short_path(_path: &Path) -> Option<PathBuf> {
    None
}

/// Replaces `path` in one step. Returns `false`, leaving the file and its modification time alone,
/// when the content is already there: watchers such as Verible's reload on every new timestamp.
pub fn write_atomic(path: &Path, content: &[u8]) -> io::Result<bool> {
    if std::fs::read(path).is_ok_and(|existing| existing == content) {
        return Ok(false);
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    std::fs::create_dir_all(parent)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temporary = parent.join(format!(".{name}.{}.tmp", std::process::id()));
    let written = std::fs::File::create(&temporary).and_then(|mut file| {
        file.write_all(content)?;
        file.sync_all()
    });
    if let Err(error) = written.and_then(|()| std::fs::rename(&temporary, path)) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_paths_have_no_verbatim_prefix_or_backslash() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("rtl")).unwrap();
        let file = dir.path().join("rtl").join("a b.sv");
        std::fs::write(&file, "").unwrap();
        let canon = CanonPath::new(dir.path().join("rtl/../rtl/a b.sv")).unwrap();
        let tool = canon.to_tool();
        assert!(!tool.contains('?') && !tool.contains('\\'), "{tool}");
        assert!(tool.ends_with("/rtl/a b.sv"), "{tool}");
        assert_eq!(canon, CanonPath::new(&file).unwrap());
        let root = CanonPath::new(dir.path()).unwrap();
        assert_eq!(canon.relative_to(&root).as_deref(), Some("rtl/a b.sv"));
    }

    #[cfg(windows)]
    #[test]
    fn spelling_does_not_depend_on_letter_case() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Fifo.sv"), "").unwrap();
        let lower = CanonPath::new(dir.path().join("fifo.sv")).unwrap();
        let upper = CanonPath::new(dir.path().join("FIFO.SV")).unwrap();
        assert_eq!(lower, upper);
        assert!(lower.to_tool().ends_with("/Fifo.sv"));
    }

    #[test]
    fn atomic_write_skips_identical_content() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub/file.txt");
        assert!(write_atomic(&file, b"one").unwrap());
        assert!(!write_atomic(&file, b"one").unwrap());
        assert!(write_atomic(&file, b"two").unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
    }
}
