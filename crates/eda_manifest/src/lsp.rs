use crate::BuildGraph;
use eda_core::{CanonPath, write_atomic};
use serde::Serialize;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

/// How to make a running language server pick up new settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerAction {
    Nothing,
    /// The server watches the file itself.
    ReloadsByItself,
    /// The server reads its configuration once, during `initialize`.
    Restart,
}

/// Used until a project has a `.svlint.toml` of its own. Without any file, or with an unknown rule
/// in it, svls switches every rule on, and those include the copyright notice and the spacing. These
/// four find mistakes that Verible does not know.
const SVLINT_RULES: &str = "\
# Generated. A .svlint.toml in the project replaces it.
# All rules: https://github.com/dalance/svlint/blob/master/MANUAL.md
[syntaxrules]
blocking_assignment_in_always_at_edge = true
non_blocking_assignment_in_always_no_edge = true
implicit_case_default = true
procedural_continuous_assignment = true
";

/// The name of Verible's rules in a project.
const VERIBLE_PROJECT_RULES: &str = ".rules.verible_lint";

/// Used until a project has rules of its own. Verible's defaults are the style guide of one company:
/// they find hundreds of faults in any other code, and in Verilog 2001 they ask for what does not
/// exist there. These find mistakes.
const VERIBLE_RULES: &str = "\
# Generated. A .rules.verible_lint in the project replaces it.
# All rules: https://chipsalliance.github.io/verible/verilog_lint.html
always-comb-blocking
always-ff-non-blocking
create-object-name-match
forbid-defparam
forbid-negative-array-dim
mismatched-labels
module-begin-block
module-parameter
module-port
suspicious-semicolon
truncated-numeric-literal
undersized-binary-literal
v2001-generate-begin
void-cast
";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspSync {
    /// Pass as `SVLS_CONFIG`, always: the `.svls.toml` of a project can name plugins, which svls
    /// loads as code.
    pub svls_config: PathBuf,
    /// Pass as `SVLINT_CONFIG`. `None` when svls finds the file of the project.
    pub svlint_config: Option<PathBuf>,
    pub svls: ServerAction,
    pub verible_filelist: PathBuf,
    /// `None` when the project has rules of its own.
    pub verible_rules: Option<PathBuf>,
    pub verible: ServerAction,
}

impl LspSync {
    /// The arguments `verible-verilog-ls` is started with.
    pub fn verible_options(&self) -> Vec<String> {
        let mut options = vec![format!("--file_list_path={}", self.verible_filelist.display())];
        match &self.verible_rules {
            Some(rules) => {
                options.push("--ruleset=none".to_owned());
                options.push(format!("--rules_config={}", rules.display()));
            }
            None => options.push("--rules_config_search".to_owned()),
        }
        options
    }
}

/// Which linters use the rules of the IDE, because the project has none.
#[derive(Clone, Copy)]
struct OwnRules {
    svlint: bool,
    verible: bool,
}

#[derive(Serialize)]
struct SvlsConfig {
    verilog: SvlsVerilog,
    option: SvlsOption,
}

#[derive(Serialize)]
struct SvlsVerilog {
    include_paths: Vec<String>,
    defines: Vec<String>,
}

#[derive(Serialize)]
struct SvlsOption {
    linter: bool,
}

/// Writes the settings for a file that belongs to no project into `dir`.
pub fn standalone_language_servers(dir: &Path) -> io::Result<LspSync> {
    let rules = OwnRules { svlint: true, verible: true };
    write_files(dir, &[], &BTreeMap::new(), "", rules)
}

/// Writes `.sv-cache/svls.toml` and `.sv-cache/verible.filelist`.
///
/// Neither server implements `workspace/didChangeConfiguration`. svls 0.2.14 reads its file during
/// `initialize`, so it has to be restarted. Verible compares the filelist's modification time
/// before each project query, which is why unchanged content must not be rewritten.
pub fn sync_language_servers(
    graph: &BuildGraph,
    uvm_home: Option<&CanonPath>,
) -> io::Result<LspSync> {
    let mut incdirs: Vec<String> = graph.incdirs.iter().map(CanonPath::to_tool).collect();
    if graph.manifest.uvm.enabled {
        incdirs.extend(uvm_home.map(CanonPath::to_tool));
    }

    // One unquoted entry per line. Verible drops a define without a value.
    let mut filelist = String::new();
    for dir in &incdirs {
        filelist += &format!("+incdir+{dir}\n");
    }
    for (name, value) in &graph.defines {
        filelist += &format!("+define+{name}={}\n", value.as_deref().unwrap_or("1"));
    }
    if graph.manifest.uvm.enabled
        && let Some(home) = uvm_home
    {
        filelist += &format!("{}/uvm_pkg.sv\n", home.to_tool());
    }
    for source in &graph.sources {
        filelist += &format!("{}\n", source.path);
    }

    // Nothing in there belongs into a repository, not even this file.
    let cache = graph.cache_dir();
    write_atomic(&cache.join(".gitignore"), b"*\n")?;
    let has = |name: &str| graph.root.as_path().ancestors().any(|dir| dir.join(name).is_file());
    let rules = OwnRules { svlint: !has(".svlint.toml"), verible: !has(VERIBLE_PROJECT_RULES) };
    write_files(&cache, &incdirs, &graph.defines, &filelist, rules)
}

fn write_files(
    dir: &Path,
    incdirs: &[String],
    defines: &BTreeMap<String, Option<String>>,
    filelist: &str,
    rules: OwnRules,
) -> io::Result<LspSync> {
    let define = |(name, value): (&String, &Option<String>)| match value {
        // svls unescapes the value before using it.
        Some(value) => format!("{name}={}", value.replace('\\', r"\\")),
        None => name.clone(),
    };
    let config = SvlsConfig {
        verilog: SvlsVerilog {
            include_paths: incdirs.to_vec(),
            defines: defines.iter().map(define).collect(),
        },
        option: SvlsOption { linter: true },
    };
    let svls_text = toml::to_string(&config).map_err(io::Error::other)?;

    let (svls_config, svlint_config) = (dir.join("svls.toml"), dir.join("svlint.toml"));
    let (verible_filelist, verible_rules) =
        (dir.join("verible.filelist"), dir.join("verible.rules"));
    let mut svls_changed = write_atomic(&svls_config, svls_text.as_bytes())?;
    if rules.svlint {
        svls_changed |= write_atomic(&svlint_config, SVLINT_RULES.as_bytes())?;
    }
    if rules.verible {
        write_atomic(&verible_rules, VERIBLE_RULES.as_bytes())?;
    }
    let verible_changed = write_atomic(&verible_filelist, filelist.as_bytes())?;
    let action = |changed, action| if changed { action } else { ServerAction::Nothing };
    Ok(LspSync {
        svls_config,
        svlint_config: rules.svlint.then_some(svlint_config),
        svls: action(svls_changed, ServerAction::Restart),
        verible_filelist,
        verible_rules: rules.verible.then_some(verible_rules),
        verible: action(verible_changed, ServerAction::ReloadsByItself),
    })
}
