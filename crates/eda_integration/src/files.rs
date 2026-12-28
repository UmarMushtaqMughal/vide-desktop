//! New files in a project: modules, testbenches and UVM classes. Each is added to `ide.toml` and
//! opened.

use crate::edit::rewrite;
use crate::forms::NewUnitForm;
use crate::situation::state_for;
use crate::{eda_root, edit, notice};
use anyhow::{Context as _, Result, anyhow};
use eda_core::CanonPath;
use eda_manifest::{BuildGraph, MANIFEST_NAME};
use eda_project::edit::ManifestEditor;
use eda_project::{
    NewFile, UvmComponent, UvmPackage, include_in_package, is_verilog, new_module,
    new_uvm_component, testbench_for, testbench_name, uvm_package_for,
};
use editor::Editor;
use gpui::{App, AppContext as _, AsyncWindowContext, Context, Entity, Focusable as _, WeakEntity};
use gpui::{Task, TaskExt as _, Window};
use language::Point;
use project::Project;
use project_panel::ProjectPanel;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use workspace::{OpenOptions, Workspace};
use zed_actions::eda::{GenerateTestbench, NewSvModule, NewUvmComponent};

pub fn register_actions(workspace: &mut Workspace) {
    workspace
        .register_action(|workspace, _: &NewSvModule, window, cx| {
            show_form(workspace, None, window, cx);
        })
        .register_action(|workspace, _: &NewUvmComponent, window, cx| {
            show_form(workspace, Some(UvmComponent::Driver), window, cx);
        })
        .register_action(|workspace, _: &GenerateTestbench, window, cx| {
            generate_testbench(workspace, window, cx);
        });
}

/// A module, or a UVM class of some kind, that is to be created.
#[derive(Clone)]
pub struct NewUnit {
    /// `None` for a module.
    pub component: Option<UvmComponent>,
    pub name: String,
    pub directory: PathBuf,
}

impl NewUnit {
    fn file(&self) -> NewFile {
        match self.component {
            Some(kind) => new_uvm_component(kind, &self.name),
            None => new_module(&self.name),
        }
    }

    pub fn path(&self) -> PathBuf {
        self.directory.join(self.file().name)
    }
}

fn show_form(
    workspace: &mut Workspace,
    component: Option<UvmComponent>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some((root, directory)) = place(workspace, component.is_some(), window, cx) else {
        return notice::show(workspace, "Open a folder first, or create a project.", cx);
    };
    let graph = graph_of(&root, cx);
    let handle = workspace.weak_handle();
    workspace.toggle_modal(window, cx, |window, cx| {
        NewUnitForm::new(handle, component, (root, directory), graph, window, cx)
    });
}

/// The root of the project and the directory for a new module or class: the one selected in the
/// project panel, or else that of the open source, or else the usual one.
fn place(
    workspace: &Workspace,
    is_class: bool,
    window: &Window,
    cx: &App,
) -> Option<(PathBuf, PathBuf)> {
    if !workspace.project().read(cx).is_local() {
        return None;
    }
    if let Some((path, is_directory)) = selected_in_panel(workspace, window, cx) {
        let directory = if is_directory { path } else { path.parent()?.to_path_buf() };
        return Some((root_of(workspace, &directory, cx)?, directory));
    }
    let open = active_source(workspace, cx).map(|(path, _)| path);
    let open = open.filter(|path| is_verilog(&path.to_string_lossy()));
    if let Some(path) = &open
        && let Some(root) = root_of(workspace, path, cx)
        // A class belongs to the testbench, also while a file of the design is open.
        && !(is_class && is_design(path, &root, cx))
    {
        return Some((root, path.parent()?.to_path_buf()));
    }
    let root = match eda_root(workspace, cx) {
        Some((root, _)) => root,
        None => workspace.visible_worktrees(cx).next()?.read(cx).abs_path().to_path_buf(),
    };
    let with_tests = if is_class { uvm_directory(&root, cx) } else { None };
    let directory = with_tests.unwrap_or_else(|| {
        let usual = root.join(if is_class { "tb" } else { "rtl" });
        if usual.is_dir() { usual } else { root.clone() }
    });
    Some((root, directory))
}

/// Whether a source is a part of the design, and not of its testbench.
fn is_design(path: &Path, root: &Path, cx: &App) -> bool {
    let (Some(graph), Ok(path)) = (graph_of(root, cx), CanonPath::new(path)) else {
        return false;
    };
    graph.rtl().any(|source| source.path == path)
}

/// Where the UVM tests of a project are.
fn uvm_directory(root: &Path, cx: &App) -> Option<PathBuf> {
    let index = state_for(root, cx)?.read(cx).index().clone();
    let test = index.uvm_tests().into_iter().next()?;
    let directory: PathBuf = Path::new(&test.location.file).parent()?.components().collect();
    directory.starts_with(root).then_some(directory)
}

fn root_of(workspace: &Workspace, path: &Path, cx: &App) -> Option<PathBuf> {
    let mut roots =
        workspace.visible_worktrees(cx).map(|tree| tree.read(cx).abs_path().to_path_buf());
    roots.find(|root| path.starts_with(root))
}

/// What is selected in the project panel while it has the focus, and whether it is a directory.
pub(crate) fn selected_in_panel(
    workspace: &Workspace,
    window: &Window,
    cx: &App,
) -> Option<(PathBuf, bool)> {
    let panel = workspace.panel::<ProjectPanel>(cx)?;
    if !panel.focus_handle(cx).contains_focused(window, cx) {
        return None;
    }
    let (worktree, entry) = panel.read(cx).selected_entry(cx)?;
    Some((worktree.absolutize(&entry.path), entry.is_dir()))
}

/// The file in the active editor and the line of the cursor, from 1.
fn active_source(workspace: &Workspace, cx: &App) -> Option<(PathBuf, u32)> {
    let editor = workspace.active_item_as::<Editor>(cx)?;
    let editor = editor.read(cx);
    let buffer = editor.buffer().read(cx).as_singleton()?;
    let path = buffer.read(cx).file()?.as_local()?.abs_path(cx);
    let head = editor.selections.newest_anchor().head();
    let row = editor.buffer().read(cx).snapshot(cx).summary_for_anchor::<Point>(&head).row;
    Some((path, row + 1))
}

fn graph_of(root: &Path, cx: &App) -> Option<Arc<BuildGraph>> {
    state_for(root, cx)?.read(cx).graph().cloned()
}

fn is_source(path: &Path) -> bool {
    let extension = path.extension().and_then(|extension| extension.to_str());
    extension
        .is_some_and(|extension| ["sv", "v"].contains(&extension.to_ascii_lowercase().as_str()))
}

/// Never replaces a file.
async fn write_new(path: PathBuf, text: String, cx: &AsyncWindowContext) -> Result<()> {
    let shown = path.display().to_string();
    let writing = cx.background_spawn(async move {
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        std::fs::File::create_new(path)?.write_all(text.as_bytes())
    });
    writing.await.with_context(|| format!("cannot create {shown}"))
}

/// Opens a file at a line and column, from 1.
async fn open_at(
    workspace: &WeakEntity<Workspace>,
    path: PathBuf,
    (line, column): (u32, u32),
    cx: &mut AsyncWindowContext,
) -> Result<()> {
    let opening = workspace.update_in(cx, |workspace, window, cx| {
        let options = OpenOptions { focus: Some(true), ..OpenOptions::default() };
        workspace.open_abs_path(path, options, window, cx)
    })?;
    let editor = opening.await?.downcast::<Editor>().context("not a text file")?;
    editor.update_in(cx, |editor, window, cx| {
        let place = Point::new(line.saturating_sub(1), column.saturating_sub(1));
        editor.go_to_singleton_buffer_point(place, window, cx);
    })?;
    Ok(())
}

/// Changes `ide.toml` if the folder has one.
pub async fn edit_manifest(
    project: &Entity<Project>,
    root: &Path,
    change: impl FnOnce(&mut ManifestEditor),
    cx: &mut AsyncWindowContext,
) -> Result<bool> {
    let manifest = root.join(MANIFEST_NAME);
    if !manifest.is_file() {
        return Ok(false);
    }
    let edit = |text: &str| {
        let mut editor = ManifestEditor::parse(text)?;
        change(&mut editor);
        Ok(Some(editor.finish()))
    };
    let has_changed = edit::rewrite(project, manifest, edit, cx).await?;
    if has_changed {
        cx.update(|_, cx| reload(root, cx))?;
    }
    Ok(has_changed)
}

/// Changes an option of the project in this window, as from a menu.
pub fn change_manifest(
    workspace: &WeakEntity<Workspace>,
    change: impl FnOnce(&mut ManifestEditor) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let changing = workspace.update(cx, |workspace, cx| {
        let Some((root, _)) = eda_root(workspace, cx) else {
            return;
        };
        let project = workspace.project().clone();
        let task: Task<Result<()>> = cx.spawn_in(window, async move |_, cx| {
            edit_manifest(&project, &root, change, cx).await?;
            Ok(())
        });
        notice::on_error(task, window, cx);
    });
    changing.ok();
}

/// Lists a file that is in the folder of the project, but not a part of it yet.
pub fn add_to_project(
    workspace: &WeakEntity<Workspace>,
    path: &Path,
    window: &mut Window,
    cx: &mut App,
) {
    let listed = workspace.read_with(cx, |workspace, cx| {
        eda_root(workspace, cx).and_then(|(root, _)| relative(&root, path).ok())
    });
    if let Ok(Some(listed)) = listed {
        change_manifest(workspace, move |editor| editor.add_file(&listed), window, cx);
    }
}

pub fn open_manifest(workspace: &WeakEntity<Workspace>, window: &mut Window, cx: &mut App) {
    let opening = workspace.update(cx, |workspace, cx| {
        let Some((root, _)) = eda_root(workspace, cx) else {
            return;
        };
        let options = OpenOptions { focus: Some(true), ..OpenOptions::default() };
        workspace
            .open_abs_path(root.join(MANIFEST_NAME), options, window, cx)
            .detach_and_log_err(cx);
    });
    opening.ok();
}

/// Does not wait for the watcher to see the change.
pub fn reload(root: &Path, cx: &mut App) {
    if let Some(state) = state_for(root, cx) {
        state.update(cx, |state, cx| state.reload(cx));
    }
}

/// The path as `ide.toml` has it.
fn relative(root: &Path, path: &Path) -> Result<String> {
    let relative = path.strip_prefix(root).context("the file is outside of the project")?;
    Ok(eda_core::to_tool_string(relative))
}

pub fn create_unit(
    workspace: &mut Workspace,
    unit: NewUnit,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(root) = root_of(workspace, &unit.directory, cx) else {
        return;
    };
    let project = workspace.project().clone();
    let graph = graph_of(&root, cx);
    let task: Task<Result<()>> = cx.spawn_in(window, async move |workspace, cx| {
        let (path, file) = (unit.path(), unit.file());
        write_new(path.clone(), file.text, cx).await?;
        match unit.component {
            None => {
                let listed = relative(&root, &path)?;
                // The top of a new project is only a placeholder until there is a module.
                let has_no_top = graph
                    .is_some_and(|graph| graph.defined_in(&graph.manifest.project.top).is_none());
                let change = |editor: &mut ManifestEditor| {
                    editor.add_file(&listed);
                    if has_no_top {
                        editor.set_top(&unit.name);
                    }
                };
                edit_manifest(&project, &root, change, cx).await?;
            }
            Some(kind) => add_class(&workspace, &project, &root, &unit, kind, graph, cx).await?,
        }
        open_at(&workspace, path, file.cursor, cx).await
    });
    notice::on_error(task, window, cx);
}

/// Includes a new class in the package of its directory, which is created if there is none.
async fn add_class(
    workspace: &WeakEntity<Workspace>,
    project: &Entity<Project>,
    root: &Path,
    unit: &NewUnit,
    kind: UvmComponent,
    graph: Option<Arc<BuildGraph>>,
    cx: &mut AsyncWindowContext,
) -> Result<()> {
    let sources: Vec<PathBuf> = graph
        .iter()
        .flat_map(|graph| &graph.sources)
        .map(|source| source.path.as_path().to_path_buf())
        .collect();
    let name = match &graph {
        Some(graph) => graph.manifest.project.name.clone(),
        None => root.file_name().unwrap_or_default().to_string_lossy().into_owned(),
    };
    let directory = CanonPath::new(&unit.directory)?.as_path().to_path_buf();
    let finding = cx.background_spawn(async move {
        uvm_package_for(&directory, &name, sources.iter().map(PathBuf::as_path))
    });
    let header = unit.file().name;
    let read = |name: &str| std::fs::read_to_string(unit.directory.join(name)).ok();
    let include = |text: &str| include_in_package(text, &header, kind, &read);
    let (package, is_new) = match finding.await {
        UvmPackage::Present(path) => {
            rewrite(project, path.clone(), |text| Ok(Some(include(text))), cx).await?;
            (path, false)
        }
        UvmPackage::New(file) => {
            let path = unit.directory.join(&file.name);
            if path.exists() {
                rewrite(project, path.clone(), |text| Ok(Some(include(text))), cx).await?;
            } else {
                write_new(path.clone(), include(&file.text), cx).await?;
            }
            (path, true)
        }
    };

    let has_uvm = graph.as_ref().is_some_and(|graph| graph.manifest.uvm.enabled);
    let listed = if is_new { Some(relative(root, &package)?) } else { None };
    let include_dir = relative(root, &unit.directory)?;
    let test = (kind == UvmComponent::Test).then_some(unit.name.as_str());
    let change = |editor: &mut ManifestEditor| {
        if let Some(package) = &listed {
            editor.add_file(package);
        }
        editor.add_include_dir(if include_dir.is_empty() { "." } else { &include_dir });
        editor.enable_uvm(test);
    };
    let has_changed = edit_manifest(project, root, change, cx).await?;
    let package = package.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut message = format!("{header} is included in {package}.");
    if has_changed && !has_uvm {
        message += " UVM is now switched on in ide.toml.";
    }
    workspace.update(cx, |workspace, cx| notice::show(workspace, message, cx))?;
    Ok(())
}

/// For the file selected in the project panel, or else the one in the active editor.
fn generate_testbench(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let selected = selected_in_panel(workspace, window, cx).filter(|(path, _)| is_source(path));
    let source = selected.map(|(path, _)| (path, 1)).or_else(|| active_source(workspace, cx));
    match source.filter(|(path, _)| is_source(path)) {
        Some((path, line)) => write_testbench(workspace, path, line, window, cx),
        None => notice::show(workspace, "Open or select the .sv or .v file of the module.", cx),
    }
}

/// For the module at a line of a file.
pub fn generate_testbench_for(
    workspace: &WeakEntity<Workspace>,
    path: PathBuf,
    line: u32,
    window: &mut Window,
    cx: &mut App,
) {
    workspace.update(cx, |workspace, cx| write_testbench(workspace, path, line, window, cx)).ok();
}

fn write_testbench(
    workspace: &mut Workspace,
    path: PathBuf,
    line: u32,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(root) = root_of(workspace, &path, cx) else {
        return notice::show(workspace, "The module is not in the folder of this window.", cx);
    };
    let project = workspace.project().clone();
    let graph = graph_of(&root, cx);
    let task: Task<Result<()>> = cx.spawn_in(window, async move |workspace, cx| {
        // Text that has not been saved yet counts.
        let opening = project.update(cx, |project, cx| project.open_local_buffer(&path, cx));
        let text = opening.await?.read_with(cx, |buffer, _| buffer.text());
        let sources: Vec<PathBuf> = graph
            .iter()
            .flat_map(|graph| &graph.sources)
            .map(|source| source.path.as_path().to_path_buf())
            .collect();
        let writing = cx.background_spawn({
            let root = root.clone();
            async move {
                let sources = sources.iter().map(PathBuf::as_path);
                testbench_for(&root, &path, &text, line, sources)
                    .map_err(|problem| anyhow!(problem))
            }
        });
        let bench = writing.await?;
        let path = bench.directory.join(&bench.file.name);
        let name = testbench_name(&bench.module);
        if path.exists() {
            let message = format!("{} already exists and was not changed.", bench.file.name);
            workspace.update(cx, |workspace, cx| notice::show(workspace, message, cx))?;
            return open_at(&workspace, path, (1, 1), cx).await;
        }
        write_new(path.clone(), bench.file.text, cx).await?;
        let listed = relative(&root, &path)?;
        // Another testbench stays the one that F5 runs until somebody decides otherwise.
        let becomes_top = graph.as_ref().is_none_or(|graph| {
            !graph.has_testbench || graph.defined_in(&graph.manifest.project.top).is_none()
        });
        let change = |editor: &mut ManifestEditor| {
            editor.add_file(&listed);
            if becomes_top {
                editor.set_top(&name);
            }
        };
        let is_in_manifest = edit_manifest(&project, &root, change, cx).await?;
        open_at(&workspace, path, bench.file.cursor, cx).await?;
        if is_in_manifest && !becomes_top {
            let message = format!("F5 still runs another testbench than {name}.");
            workspace.update(cx, |workspace, cx| {
                let project = project.clone();
                notice::ask(
                    workspace,
                    message,
                    format!("Run {name} instead"),
                    cx,
                    move |window, cx| {
                        let (project, root, name) = (project.clone(), root.clone(), name.clone());
                        window
                            .spawn(cx, async move |cx| {
                                edit_manifest(&project, &root, |editor| editor.set_top(&name), cx)
                                    .await
                            })
                            .detach_and_log_err(cx);
                    },
                );
            })?;
        }
        Ok(())
    });
    notice::on_error(task, window, cx);
}
