//! New projects, and `ide.toml` for folders that have none yet.

use crate::forms::NewProjectForm;
use crate::{notice, trust};
use anyhow::Result;
use eda_manifest::MANIFEST_NAME;
use eda_project::{Import, Template, create_project, is_verilog};
use gpui::{
    App, AppContext as _, AsyncWindowContext, Context, Entity, PathPromptOptions, Task, WeakEntity,
    Window,
};
use project::DirectoryLister;
use settings::{DefaultOpenBehavior, Settings as _};
use std::path::PathBuf;
use workspace::{
    MultiWorkspace, OpenMode, OpenOptions, OpenPathPromptMode, Workspace, WorkspaceMatching,
    WorkspaceSettings,
};
use zed_actions::eda::{ImportProject, NewProject, NewVerilogProject};

pub fn register_actions(workspace: &mut Workspace) {
    workspace
        .register_action(|workspace, _: &NewProject, window, cx| {
            show_form(workspace, Template::Directed, window, cx);
        })
        .register_action(|workspace, _: &NewVerilogProject, window, cx| {
            show_form(workspace, Template::Verilog, window, cx);
        })
        .register_action(import);
}

fn show_form(
    workspace: &mut Workspace,
    template: Template,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    // Next to the project that is open, or else in the home directory.
    let open = workspace.visible_worktrees(cx).next();
    let beside = open.and_then(|tree| Some(tree.read(cx).abs_path().parent()?.to_path_buf()));
    let selected = workspace
        .project()
        .read(cx)
        .is_local()
        .then(|| {
            crate::files::selected_in_panel(workspace, window, cx).and_then(|(path, directory)| {
                if directory { Some(path) } else { path.parent().map(ToOwned::to_owned) }
            })
        })
        .flatten();
    let folder = selected.or(beside).unwrap_or_else(|| paths::home_dir().join("Projects"));
    let handle = workspace.weak_handle();
    workspace.toggle_modal(window, cx, |window, cx| {
        NewProjectForm::new(handle, &folder, template, window, cx)
    });
}

/// Creates a project and opens it.
pub fn create(
    workspace: WeakEntity<Workspace>,
    folder: PathBuf,
    name: String,
    template: Template,
    window: &mut Window,
    cx: &mut gpui::App,
) -> Task<Result<()>> {
    window.spawn(cx, async move |cx| {
        let creating = cx.background_spawn(async move { create_project(&folder, &name, template) });
        let created = creating.await?;
        workspace.update(cx, |workspace, cx| {
            // The folder was empty a moment ago, so there is nothing in it to be suspicious of.
            trust::trust_own_folder(workspace.project(), &created.root, cx);
        })?;
        open_project(&workspace, created.root, Some(created.start), cx).await?;
        Ok(())
    })
}

/// Opens a folder, and a file in it. This happens in the present window if it is empty, and
/// otherwise where Zed's setting `default_open_behavior` wants projects.
async fn open_project(
    workspace: &WeakEntity<Workspace>,
    folder: PathBuf,
    file: Option<PathBuf>,
    cx: &mut AsyncWindowContext,
) -> Result<Entity<Workspace>> {
    let opening = workspace.update_in(cx, |workspace, window, cx| {
        let is_empty = workspace.visible_worktrees(cx).next().is_none()
            && !workspace.items(cx).any(|item| item.is_dirty(cx));
        let behavior = WorkspaceSettings::get_global(cx).default_open_behavior;
        let (open_mode, workspace_matching) = match behavior {
            DefaultOpenBehavior::NewWindow if !is_empty => {
                (OpenMode::NewWindow, WorkspaceMatching::None)
            }
            _ => (OpenMode::Activate, WorkspaceMatching::default()),
        };
        let options = OpenOptions {
            requesting_window: window.window_handle().downcast::<MultiWorkspace>(),
            open_mode,
            workspace_matching,
            ..OpenOptions::default()
        };
        let paths: Vec<PathBuf> = std::iter::once(folder).chain(file).collect();
        workspace::open_paths(&paths, workspace.app_state().clone(), options, cx)
    })?;
    Ok(opening.await?.workspace)
}

/// Makes a project of the open folder, or asks for a folder when none is open or the open one
/// already is a project.
fn import(
    workspace: &mut Workspace,
    _: &ImportProject,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let is_local = workspace.project().read(cx).is_local();
    let folders: Vec<PathBuf> = workspace
        .visible_worktrees(cx)
        .filter(|tree| tree.read(cx).root_entry().is_some_and(|root| root.is_dir()))
        .map(|tree| tree.read(cx).abs_path().to_path_buf())
        .collect();
    let open = match &folders[..] {
        [folder] if is_local && !folder.join(MANIFEST_NAME).exists() => Some(folder.clone()),
        _ => None,
    };
    let options = PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Import".into()),
    };
    let lister =
        DirectoryLister::Local(workspace.project().clone(), workspace.app_state().fs.clone());
    let task: Task<Result<()>> = match open {
        Some(folder) => cx.spawn_in(window, async move |workspace, cx| {
            import_folder(&workspace, folder, false, cx).await
        }),
        None => {
            let mode = OpenPathPromptMode::SelectPath;
            let choosing = workspace.prompt_for_open_path(options, lister, mode, window, cx);
            cx.spawn_in(window, async move |workspace, cx| {
                let chosen = choosing.await.ok().flatten();
                match chosen.and_then(|chosen| chosen.paths.into_iter().next()) {
                    Some(folder) => import_folder(&workspace, folder, true, cx).await,
                    None => Ok(()),
                }
            })
        }
    };
    notice::on_error(task, window, cx);
}

async fn import_folder(
    workspace: &WeakEntity<Workspace>,
    folder: PathBuf,
    has_to_be_opened: bool,
    cx: &mut AsyncWindowContext,
) -> Result<()> {
    if folder.join(MANIFEST_NAME).exists() {
        open_project(workspace, folder, None, cx).await?;
        return Ok(());
    }
    let scanning = cx.background_spawn(async move {
        let import = Import::scan(&folder)?;
        let manifest = import.write()?;
        anyhow::Ok((import, manifest))
    });
    let (import, manifest) = scanning.await?;
    // The tools still wait for the folder to be trusted: these files are not ours.
    let workspace = if has_to_be_opened {
        open_project(workspace, import.root.clone(), Some(manifest), cx).await?.downgrade()
    } else {
        let opening = workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_abs_path(manifest, OpenOptions::default(), window, cx)
        })?;
        opening.await?;
        workspace.clone()
    };
    for note in &import.notes {
        log::info!("import: {note}");
    }
    let files = if import.sources == 1 { "file" } else { "files" };
    let top = import.top.as_deref().unwrap_or("not found");
    let mut message = format!("Imported {} {files}. Simulation top: {top}.", import.sources);
    for note in import.notes.iter().take(3) {
        message += &format!("\n{}{}.", note[..1].to_uppercase(), &note[1..]);
    }
    if import.notes.len() > 3 {
        message += &format!("\n{} more notes are in the log.", import.notes.len() - 3);
    }
    workspace.update(cx, |workspace, cx| {
        let answer = "Choose another top in ide.toml";
        if import.top.is_none() || !import.notes.is_empty() {
            notice::ask(workspace, message, answer, cx, |_, _| {});
        } else {
            notice::show(workspace, message, cx);
        }
    })?;
    Ok(())
}

/// Whether there are Verilog files in a folder of this window.
pub fn has_sources(workspace: &Workspace, cx: &App) -> bool {
    workspace.visible_worktrees(cx).any(|tree| {
        // Enough to find some, and nothing a large repository would notice.
        let mut files = tree.read(cx).files(false, 0).take(20_000);
        files.any(|entry| is_verilog(entry.path.as_unix_str()))
    })
}
