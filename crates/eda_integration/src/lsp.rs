//! The language servers of the bundled toolchain.
//!
//! They come from the verified toolchain only. There is no lookup on the `PATH` and no download: if
//! the toolchain is missing or changed, the servers do not start, and the reason is shown.

use crate::language::NAME;
use crate::situation::state_for;
use ::lsp::notification::DidChangeConfiguration;
use ::lsp::{
    DiagnosticMessage, LanguageServerId, LanguageServerSelector, PublishDiagnosticsParams,
};
use ::lsp::{DidChangeConfigurationParams, LanguageServerBinary, LanguageServerName};
use anyhow::{Result, bail};
use async_trait::async_trait;
use collections::HashSet;
use eda_manifest::{LspSync, ServerAction, standalone_language_servers};
use eda_panels::verified_toolchain;
use eda_toolchain::{Tool, Toolchain};
use gpui::{App, AppContext as _, AsyncApp, Entity};
use language::{
    Buffer, DiagnosticSourceKind, LanguageName, LanguageRegistry, LspAdapter, LspAdapterDelegate,
    LspInstaller,
};
use project::Project;
use project::project_settings::ProjectSettings;
use settings::{Settings as _, SettingsStore};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use util::ResultExt as _;

pub const SVLS: BundledServer = BundledServer { name: "svls", tool: Tool::Svls };
pub const VERIBLE: BundledServer =
    BundledServer { name: "verible-verilog-ls", tool: Tool::VeribleLs };

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct BundledServer {
    pub name: &'static str,
    tool: Tool,
}

/// Whether Zed asks servers for their diagnostics, a setting.
static IS_PULLING: AtomicBool = AtomicBool::new(true);

/// Zed starts a server when the first file of its language is opened, and in Restricted Mode not
/// before the folder is trusted.
pub fn init(languages: &LanguageRegistry, cx: &mut App) {
    for server in [VERIBLE, SVLS] {
        languages.register_lsp_adapter(LanguageName::new_static(NAME), Arc::new(server));
    }
    cx.observe_global::<SettingsStore>(|cx| {
        let is_pulling = ProjectSettings::get_global(cx).diagnostics.lsp_pull_diagnostics.enabled;
        IS_PULLING.store(is_pulling, Ordering::Relaxed);
    })
    .detach();
}

/// How the diagnostics of Verible get into Zed.
pub fn report_kind() -> DiagnosticSourceKind {
    if IS_PULLING.load(Ordering::Relaxed) {
        DiagnosticSourceKind::Pulled
    } else {
        DiagnosticSourceKind::Pushed
    }
}

/// Makes running servers use the project as it is now.
///
/// Both are sent `workspace/didChangeConfiguration`, which neither implements. Verible looks at the
/// time stamp of its filelist before every query, and svls has to be restarted.
pub fn update(project: &Entity<Project>, files: Option<LspSync>, cx: &mut App) {
    let Some(files) = files else {
        return;
    };
    let store = project.read(cx).lsp_store();
    let mut outdated = HashSet::default();
    let mut current: Vec<LanguageServerId> = Vec::new();
    for (id, status) in store.read(cx).language_server_statuses() {
        let is_ours = |server: &BundledServer| status.name.0.as_ref() == server.name;
        let Some(server) = [SVLS, VERIBLE].into_iter().find(is_ours) else {
            continue;
        };
        let has_these_files =
            status.binary.as_ref().is_some_and(|binary| server.uses(binary, &files));
        let has_to_restart = server == SVLS && files.svls == ServerAction::Restart;
        if has_these_files && !has_to_restart {
            current.push(id);
        } else {
            outdated.insert(LanguageServerSelector::Name(status.name.clone()));
        }
    }
    for id in current {
        if let Some(server) = store.read(cx).language_server_for_id(id) {
            let settings = serde_json::json!({ "file_list_path": files.verible_filelist });
            let params = DidChangeConfigurationParams { settings };
            server.notify::<DidChangeConfiguration>(params).log_err();
        }
    }
    if outdated.is_empty() {
        return;
    }
    let is_ours = |buffer: &Entity<Buffer>| {
        let language = buffer.read(cx).language();
        language.is_some_and(|language| language.name().as_ref() == NAME)
    };
    let buffers = project.read(cx).opened_buffers(cx).into_iter().filter(is_ours).collect();
    project.update(cx, |project, cx| {
        project.restart_language_servers_for_buffers(buffers, outdated, cx);
    });
}

/// The settings for files below `root`: those of the project there, or else the defaults.
async fn settings_for(root: &Path, cx: &AsyncApp) -> Result<LspSync> {
    let of_project = |cx: &AsyncApp| {
        cx.update(|cx| {
            let state = state_for(root, cx)?;
            let state = state.read(cx);
            Some((state.lsp().cloned(), state.opening()))
        })
    };
    if let Some((present, opening)) = of_project(cx) {
        if let Some(files) = present {
            return Ok(files);
        }
        if let Some(opening) = opening {
            opening.await;
        }
        if let Some((Some(files), _)) = of_project(cx) {
            return Ok(files);
        }
    }
    let directory = paths::languages_dir().join("systemverilog");
    let writing = cx.background_spawn(async move { standalone_language_servers(&directory) });
    Ok(writing.await?)
}

impl BundledServer {
    fn binary(self, toolchain: &Toolchain, root: &Path, files: &LspSync) -> LanguageServerBinary {
        let mut command = toolchain.command(self.tool, root);
        if self == SVLS {
            command = command.env("SVLS_CONFIG", files.svls_config.as_os_str());
            if let Some(rules) = &files.svlint_config {
                command = command.env("SVLINT_CONFIG", rules.as_os_str());
            }
        } else {
            command = command.args(files.verible_options());
        }
        let text = |text: &std::ffi::OsString| text.to_string_lossy().into_owned();
        let environment = command.environment().iter();
        LanguageServerBinary {
            path: command.program().to_path_buf(),
            arguments: command.arguments().to_vec(),
            env: Some(environment.map(|(name, value)| (text(name), text(value))).collect()),
        }
    }

    fn uses(self, binary: &LanguageServerBinary, files: &LspSync) -> bool {
        if self == SVLS {
            let config = binary.env.as_ref().and_then(|env| env.get("SVLS_CONFIG"));
            config.is_some_and(|config| Path::new(config) == files.svls_config)
        } else {
            let wanted = files.verible_options();
            wanted
                .iter()
                .all(|option| binary.arguments.iter().any(|argument| *argument == **option))
        }
    }
}

#[async_trait(?Send)]
impl LspAdapter for BundledServer {
    fn name(&self) -> LanguageServerName {
        LanguageServerName::new_static(self.name)
    }

    /// Verible sends its diagnostics after every change and gives the same ones when asked. Zed
    /// would show them twice.
    ///
    /// The parser of svls gives up at some valid code, and says "parse error" at the module header
    /// wherever the reason is. Real errors come from Verible, with their place.
    fn process_diagnostics(&self, sent: &mut PublishDiagnosticsParams, _: LanguageServerId) {
        if *self == SVLS {
            let is_vague = |message: &DiagnosticMessage| matches!(message, DiagnosticMessage::String(text) if text == "parse error");
            sent.diagnostics.retain(|diagnostic| !is_vague(&diagnostic.message));
        } else if report_kind() == DiagnosticSourceKind::Pulled {
            sent.diagnostics.clear();
        }
    }
}

impl LspInstaller for BundledServer {
    type BinaryVersion = ();

    async fn check_if_user_installed(
        &self,
        delegate: &Arc<dyn LspAdapterDelegate>,
        _: Option<language::Toolchain>,
        cx: &AsyncApp,
    ) -> Option<LanguageServerBinary> {
        let toolchain = cx.update(verified_toolchain).await.ok()?;
        let root = delegate.worktree_root_path();
        let files = settings_for(root, cx).await.log_err()?;
        Some(self.binary(&toolchain, root, &files))
    }

    /// Only reached without a verified toolchain, and then the message is all there is.
    async fn fetch_latest_server_version(
        &self,
        _: &Arc<dyn LspAdapterDelegate>,
        _: bool,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        match cx.update(verified_toolchain).await {
            Ok(_) => bail!("the settings of {} could not be written", self.name),
            Err(reason) => bail!("{reason}"),
        }
    }

    fn fetch_server_binary(
        &self,
        (): (),
        _: PathBuf,
        _: &Arc<dyn LspAdapterDelegate>,
        _: AsyncApp,
    ) -> impl Future<Output = Result<LanguageServerBinary>> + use<> {
        async { bail!("language servers are never downloaded") }
    }

    async fn cached_server_binary(
        &self,
        _: PathBuf,
        _: &dyn LspAdapterDelegate,
        _: AsyncApp,
    ) -> Option<LanguageServerBinary> {
        None
    }
}
