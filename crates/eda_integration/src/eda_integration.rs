//! Makes Zed an IDE for SystemVerilog.
//!
//! Zed calls [`init`], and [`extend_menus`] whenever it builds its menus. SystemVerilog as a
//! language, with its servers and formatter, is there for every file. Every window has the run
//! toolbar, the activity bar and the panels; without an `ide.toml` they say how to get one. A folder
//! with an `ide.toml` has its problems collected and its files followed. Nothing runs in a folder
//! that is not trusted.

mod activity;
mod design;
mod diagnostics;
mod dock;
mod edit;
mod file_bar;
mod files;
mod forms;
mod frame;
mod icons;
mod keys;
mod language;
mod lsp;
mod menus;
mod notice;
mod problems;
mod projects;
mod services;
mod situation;
mod slots;
mod status;
mod sync;
mod syntax;
mod tabs;
mod theme;
mod toolbar;
mod trust;
mod wave_tab;

pub use menus::extend as extend_menus;

/// The same manual ships offline and on the release tag.
pub const USER_MANUAL: &str = include_str!("../../../docs/USER_MANUAL.md");

use ::language::{Buffer, CharKind, Point};
use anyhow::{Context as _, Result};
use collections::HashSet;
use db::kvp::KeyValueStore;
use design::DesignPanel;
use dock::{
    DockPanel, EdaPanel, PanelContext, ToggleDesign, ToggleLog, ToggleProblems, ToggleSchematic,
    ToggleSeeds, ToggleWaveform, add_panel,
};
use eda_core::Location;
use eda_manifest::MANIFEST_NAME;
use eda_panels::actions::{FastLint, RunSeedSweep, RunSim, ShowSchematic};
use eda_panels::{
    EdaEvent, EdaWorkspaceState, SchematicPanel, SeedMatrixPanel, UvmLogPanel, View, WaveformPanel,
};
use editor::Editor;
use gpui::{App, AppContext as _, Context, Entity, Task, TaskExt as _, Window};
use problems::ProblemsPanel;
use project::WorktreeId;
use situation::{Situation, Stage};
use std::path::{Path, PathBuf};
use syntax::SyntaxErrors;
use util::ResultExt as _;
use wave_tab::WaveTab;
use workspace::{
    AppState, MultiWorkspace, MultiWorkspaceEvent, OpenOptions, OpenVisible, Workspace,
};

/// Call once, after Zed's own crates are initialised and before the first window opens.
pub fn init(cx: &mut App) {
    theme::init(cx);
    eda_panels::init(cx);
    keys::init(cx);
    language::init(&AppState::global(cx).languages.clone(), cx);
    icons::init(cx);
    frame::init(cx);
    services::init(cx);
    workspace::register_project_item::<WaveTab>(cx);
    cx.observe_new(watch_workspace).detach();
    cx.observe_new(watch_window).detach();
}

/// Application-wide commands go to the project of the window in front.
fn watch_window(
    _: &mut MultiWorkspace,
    window: Option<&mut Window>,
    cx: &mut Context<MultiWorkspace>,
) {
    let Some(window) = window else {
        return;
    };
    cx.observe_window_activation(window, |this, window, cx| {
        if window.is_window_active() {
            bring_to_front(this.workspace(), cx);
        }
    })
    .detach();
    let this = cx.entity();
    cx.subscribe_in(&this, window, |this, _, event, _, cx| {
        if let MultiWorkspaceEvent::ActiveWorkspaceChanged { .. } = event {
            bring_to_front(this.workspace(), cx);
        }
    })
    .detach();
}

fn bring_to_front(workspace: &Entity<Workspace>, cx: &mut App) {
    if let Some(situation) = Situation::of(workspace.entity_id(), cx) {
        let state = situation.read(cx).state();
        EdaWorkspaceState::set_global(state, cx);
    }
}

/// The state of the project in a window.
fn state_of(workspace: &Workspace, cx: &App) -> Entity<EdaWorkspaceState> {
    let situation = Situation::of(workspace.weak_handle().entity_id(), cx);
    situation.map_or_else(|| EdaWorkspaceState::global(cx), |situation| situation.read(cx).state())
}

/// The folder with the manifest.
fn eda_root(workspace: &Workspace, cx: &App) -> Option<(PathBuf, WorktreeId)> {
    // The tools run on this machine, so the sources have to be here as well.
    if !workspace.project().read(cx).is_local() {
        return None;
    }
    workspace.visible_worktrees(cx).find_map(|worktree| {
        let worktree = worktree.read(cx);
        let root = worktree.abs_path().to_path_buf();
        root.join(MANIFEST_NAME).is_file().then(|| (root, worktree.id()))
    })
}

fn watch_workspace(
    workspace: &mut Workspace,
    window: Option<&mut Window>,
    cx: &mut Context<Workspace>,
) {
    let Some(window) = window else {
        return;
    };
    register_actions(workspace);
    files::register_actions(workspace);
    projects::register_actions(workspace);
    let situation = Situation::new(&workspace.weak_handle(), cx);
    add_panels(workspace, &situation, window, cx);
    frame::attach(workspace, &situation, window, cx);

    let project = workspace.project().clone();
    let syntax_errors = cx.new(|_| SyntaxErrors::default());
    cx.subscribe_in(&project, window, {
        let situation = situation.clone();
        move |workspace, project, event, window, cx| match event {
            // Folders arrive after the workspace, and a manifest can be created at any time.
            project::Event::WorktreeAdded(_)
            | project::Event::WorktreeRemoved(_)
            | project::Event::WorktreeUpdatedEntries(..) => {
                refresh(workspace, &situation, window, cx);
            }
            project::Event::DiagnosticsUpdated { paths, language_server_id } => {
                syntax_errors.update(cx, |errors, cx| {
                    errors.follow(project, *language_server_id, paths, cx);
                });
            }
            _ => {}
        }
    })
    .detach();
    trust::on_trusted(window, cx, {
        let situation = situation.clone();
        move |workspace, window, cx| refresh(workspace, &situation, window, cx)
    });
    refresh(workspace, &situation, window, cx);
}

fn add_panels(
    workspace: &mut Workspace,
    situation: &Entity<Situation>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let state = situation.read(cx).state();
    let context = PanelContext {
        state: state.clone(),
        workspace: workspace.weak_handle(),
        project: workspace.project().clone(),
        situation: situation.clone(),
    };
    add_panel::<WaveformPanel>(workspace, &context, window, cx);
    add_panel::<UvmLogPanel>(workspace, &context, window, cx);
    add_panel::<SeedMatrixPanel>(workspace, &context, window, cx);
    add_panel::<SchematicPanel>(workspace, &context, window, cx);
    add_panel::<ProblemsPanel>(workspace, &context, window, cx);
    add_panel::<DesignPanel>(workspace, &context, window, cx);
    let item = cx.new(|cx| eda_panels::StatusItem::new(state, cx));
    let status = cx.new(|_| status::EdaStatus::new(item));
    workspace.status_bar().update(cx, |bar, cx| bar.add_left_item(status, window, cx));
}

/// Finds out what the tools can do in this window, and begins once they can work.
fn refresh(
    workspace: &mut Workspace,
    situation: &Entity<Situation>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let stage = Stage::of(workspace, cx);
    if let Some(manifest) = situation.update(cx, |situation, cx| situation.set(stage, cx)) {
        attach(workspace, manifest, window, cx);
    }
}

/// Follows a project that is trusted, from its first appearance in a window.
fn attach(
    workspace: &mut Workspace,
    manifest: PathBuf,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some((root, worktree)) = eda_root(workspace, cx) else {
        return;
    };
    let project = workspace.project().clone();
    let state = state_of(workspace, cx);
    let handle = workspace.weak_handle();
    let follower = cx.new(|_| sync::Follower::new(handle, root, worktree));
    let on_files = follower.clone();
    cx.subscribe_in(&project, window, move |_, project, event, window, cx| {
        if let project::Event::WorktreeUpdatedEntries(id, entries) = event
            && let Some(worktree) = project.read(cx).worktree_for_id(*id, cx)
        {
            on_files.update(cx, |follower, cx| follower.on_change(&worktree, entries, window, cx));
        }
    })
    .detach();

    let mut attachment = Attachment::default();
    let own = manifest.clone();
    cx.subscribe_in(&state, window, move |workspace, state, event, window, cx| {
        // Another folder may have taken the place of this one.
        if state.read(cx).manifest_path() == Some(own.as_path()) {
            if *event == EdaEvent::ManifestReloaded {
                let graph = state.read(cx).graph().cloned();
                follower.update(cx, |follower, _| follower.remember(graph.as_ref()));
            }
            attachment.handle(workspace, event, window, cx);
        }
    })
    .detach();
    show_first_time(workspace, &manifest, window, cx);
    state.update(cx, |state, cx| state.open(manifest, cx));
}

/// A project begins with its design next to the source. What the user opens or closes after that
/// is remembered by Zed.
fn show_first_time(
    workspace: &mut Workspace,
    manifest: &Path,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let key = format!("eda-seen:{}", manifest.display());
    let store = KeyValueStore::global(cx);
    if store.read_kvp(&key).log_err().flatten().is_some() {
        return;
    }
    cx.background_spawn(async move {
        store.write_kvp(key, "1".to_owned()).await.log_err();
    })
    .detach();
    let is_wide = window.viewport_size().width / window.rem_size() > 70.;
    if is_wide {
        workspace.open_panel::<DockPanel<DesignPanel>>(window, cx);
    }
}

/// What has to be remembered for one workspace.
#[derive(Default)]
struct Attachment {
    problems: diagnostics::Publisher,
}

impl Attachment {
    fn handle(
        &mut self,
        workspace: &mut Workspace,
        event: &EdaEvent,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        match event {
            EdaEvent::ManifestReloaded => {
                let state = state_of(workspace, cx);
                lsp::update(workspace.project(), state.read(cx).lsp().cloned(), cx);
            }
            EdaEvent::DiagnosticsUpdated(problems) => {
                let state = state_of(workspace, cx);
                let manifest = state.read(cx).manifest_path().map(Path::to_path_buf);
                self.problems.publish(workspace.project(), manifest, problems.clone(), cx);
            }
            EdaEvent::JumpToTime(_) => {
                // Not in place of the messages or seeds somebody is looking at.
                let hides_something = is_in_front::<UvmLogPanel, WaveformPanel>(workspace, cx)
                    || is_in_front::<SeedMatrixPanel, WaveformPanel>(workspace, cx);
                if !hides_something {
                    workspace.reveal_panel::<DockPanel<WaveformPanel>>(window, cx);
                }
            }
            EdaEvent::Reveal(View::Log) => reveal_log(workspace, window, cx),
            EdaEvent::Reveal(View::Waveform) => {
                workspace.reveal_panel::<DockPanel<WaveformPanel>>(window, cx);
            }
            EdaEvent::InspectNet(_) => {
                workspace.reveal_panel::<DockPanel<SchematicPanel>>(window, cx);
            }
            EdaEvent::OpenSource(location) => open_source(workspace, location, window, cx),
            EdaEvent::UvmLogAppended(_) | EdaEvent::SimCompleted(_) => {}
        }
    }
}

fn open_source(
    workspace: &mut Workspace,
    location: &Location,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    // A file of the UVM library does not become part of the project.
    let options = OpenOptions { visible: Some(OpenVisible::None), ..OpenOptions::default() };
    let opening = workspace.open_abs_path(PathBuf::from(&location.file), options, window, cx);
    let column = location.column.unwrap_or(1).saturating_sub(1);
    let place = Point::new(location.line.saturating_sub(1), column);
    cx.spawn_in(window, async move |_, cx| {
        let editor = opening.await?.downcast::<Editor>().context("not a text file")?;
        editor.update_in(cx, |editor, window, cx| {
            editor.go_to_singleton_buffer_point(place, window, cx);
        })
    })
    .detach_and_log_err(cx);
}

/// Whether `A` is on display in the dock that `B` would open in.
fn is_in_front<A: EdaPanel, B: EdaPanel>(workspace: &Workspace, cx: &App) -> bool {
    let Some(panel) = workspace.panel::<DockPanel<A>>(cx) else {
        return false;
    };
    let docks = workspace.all_docks();
    let is_visible = docks.into_iter().any(|dock| {
        dock.read(cx).visible_panel().is_some_and(|shown| shown.panel_id() == panel.entity_id())
    });
    is_visible && dock::share_a_dock::<A, B>(workspace, cx)
}

fn register_actions(workspace: &mut Workspace) {
    workspace
        .register_action(|workspace, _: &ToggleDesign, window, cx| {
            workspace.toggle_panel_focus::<DockPanel<DesignPanel>>(window, cx);
        })
        .register_action(|workspace, _: &ToggleProblems, window, cx| {
            workspace.toggle_panel_focus::<DockPanel<ProblemsPanel>>(window, cx);
        })
        .register_action(|workspace, _: &ToggleWaveform, window, cx| {
            workspace.toggle_panel_focus::<DockPanel<WaveformPanel>>(window, cx);
        })
        .register_action(|workspace, _: &ToggleLog, window, cx| {
            workspace.toggle_panel_focus::<DockPanel<UvmLogPanel>>(window, cx);
        })
        .register_action(|workspace, _: &ToggleSeeds, window, cx| {
            workspace.toggle_panel_focus::<DockPanel<SeedMatrixPanel>>(window, cx);
        })
        .register_action(|workspace, _: &ToggleSchematic, window, cx| {
            workspace.toggle_panel_focus::<DockPanel<SchematicPanel>>(window, cx);
        })
        .register_action(|workspace, _: &RunSim, window, cx| run_sim(workspace, window, cx))
        .register_action(|workspace, _: &RunSeedSweep, window, cx| run_sweep(workspace, window, cx))
        .register_action(|workspace, _: &FastLint, window, cx| lint(workspace, window, cx))
        .register_action(|workspace, _: &ShowSchematic, window, cx| {
            show_schematic(workspace, window, cx);
        });
}

fn run_sim(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    if save_and(workspace, EdaWorkspaceState::run_sim, window, cx) {
        reveal_log(workspace, window, cx);
    }
}

fn run_sweep(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    if save_and(workspace, EdaWorkspaceState::run_sweep, window, cx) {
        workspace.reveal_panel::<DockPanel<SeedMatrixPanel>>(window, cx);
    }
}

/// Runs a UVM test, or a testbench, whatever the manifest says.
fn run_test(
    workspace: &mut Workspace,
    name: String,
    is_uvm: bool,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let run = move |state: &mut EdaWorkspaceState, cx: &mut Context<EdaWorkspaceState>| {
        if is_uvm {
            state.run_test(name, cx);
        } else {
            state.run_testbench(name, cx);
        }
    };
    if save_and(workspace, run, window, cx) {
        reveal_log(workspace, window, cx);
    }
}

fn reveal_log(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    workspace.reveal_panel::<DockPanel<UvmLogPanel>>(window, cx);
}

fn lint(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let file = workspace.active_item(cx).and_then(|item| item.project_path(cx));
    let project = workspace.project().read(cx);
    let file = file.and_then(|file| project.absolute_path(&file, cx));
    save_and(workspace, move |state, cx| state.lint(file, cx), window, cx);
}

/// Saves the sources and runs a command on them. Without an EDA project it does nothing and lets
/// the key do what it does in Zed. In Restricted Mode it asks for trust instead.
fn save_and(
    workspace: &mut Workspace,
    command: impl FnOnce(&mut EdaWorkspaceState, &mut Context<EdaWorkspaceState>) + 'static,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> bool {
    if !is_ready(workspace, window, cx) {
        return false;
    }
    let saving = save_sources(workspace, cx);
    let state = state_of(workspace, cx);
    cx.spawn_in(window, async move |_, cx| {
        saving.await.context("the sources could not be saved")?;
        state.update(cx, command);
        anyhow::Ok(())
    })
    .detach_and_log_err(cx);
    true
}

/// Whether there is a project whose tools may run.
fn is_ready(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> bool {
    let Some((_, worktree)) = eda_root(workspace, cx) else {
        cx.propagate();
        return false;
    };
    let is_trusted = trust::is_trusted(&workspace.project().clone(), worktree, cx);
    if !is_trusted {
        workspace.show_worktree_trust_security_modal(true, window, cx);
    }
    is_trusted
}

/// The tools read files, not editors. Other files with changes are none of their business.
fn save_sources(workspace: &Workspace, cx: &mut App) -> Task<Result<()>> {
    let project = workspace.project().clone();
    let is_changed_source = |buffer: &Entity<Buffer>| {
        let buffer = buffer.read(cx);
        let name = buffer.file().map(|file| file.file_name(cx));
        buffer.is_dirty() && name.is_some_and(is_source)
    };
    let buffers: HashSet<_> =
        project.read(cx).opened_buffers(cx).into_iter().filter(is_changed_source).collect();
    project.update(cx, |project, cx| project.save_buffers(buffers, cx))
}

fn is_source(name: &str) -> bool {
    let extension = Path::new(name).extension().and_then(|extension| extension.to_str());
    name == MANIFEST_NAME
        || extension.is_some_and(|extension| {
            ["sv", "svh", "v", "vh", "f", "vlt"].contains(&extension.to_lowercase().as_str())
        })
}

fn show_schematic(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let editor = workspace.active_item_as::<Editor>(cx);
    let Some((file, line, symbol)) =
        editor.and_then(|editor| editor.update(cx, symbol_under_cursor))
    else {
        return cx.propagate();
    };
    if is_ready(workspace, window, cx) {
        state_of(workspace, cx)
            .update(cx, |state, cx| state.inspect_symbol(&file, line, &symbol, cx));
    }
}

/// File, line (from 1) and the name under the cursor.
fn symbol_under_cursor(
    editor: &mut Editor,
    cx: &mut Context<Editor>,
) -> Option<(PathBuf, u32, String)> {
    let file = editor.buffer().read(cx).as_singleton()?.read(cx).file()?.as_local()?.abs_path(cx);
    let display = editor.display_snapshot(cx);
    let cursor = editor.selections.newest::<Point>(&display).head();
    let snapshot = display.buffer_snapshot();
    let (range, kind) = snapshot.surrounding_word(cursor, None);
    let symbol = snapshot.text_for_range(range).collect();
    (kind == Some(CharKind::Word)).then_some((file, cursor.row + 1, symbol))
}
