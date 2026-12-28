//! What the tools can do in a window. Its folder may have no `ide.toml`, or may not be trusted.

use crate::{eda_root, projects, trust};
use collections::HashMap;
use eda_manifest::MANIFEST_NAME;
use eda_panels::EdaWorkspaceState;
use gpui::{
    Action, App, AppContext as _, Context, Entity, EntityId, Focusable as _, Global, WeakEntity,
    Window,
};
use std::path::{Path, PathBuf};
use ui::prelude::*;
use workspace::Workspace;
use zed_actions::eda::{ImportProject, NewProject};

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Stage {
    #[default]
    NoFolder,
    /// A folder without `ide.toml`.
    NoProject { has_sources: bool },
    /// Not trusted yet, so no tool runs.
    Restricted,
    /// On another machine, where the tools are not.
    Remote,
    /// With the path of its manifest.
    Project(PathBuf),
}

/// The stage of one window, and the state of its project. What shows the stage observes this.
pub struct Situation {
    stage: Stage,
    state: Entity<EdaWorkspaceState>,
    /// The project whose files are followed, once there has been one.
    followed: Option<PathBuf>,
}

/// By workspace.
#[derive(Default)]
struct Situations(HashMap<EntityId, WeakEntity<Situation>>);

impl Global for Situations {}

/// The state of the project with this root, if a window has it open.
pub fn state_for(root: &Path, cx: &App) -> Option<Entity<EdaWorkspaceState>> {
    let manifest = root.join(MANIFEST_NAME);
    let situations = cx.try_global::<Situations>()?.0.values();
    let states = situations.filter_map(|situation| Some(situation.upgrade()?.read(cx).state()));
    let has_it = |state: &Entity<EdaWorkspaceState>| {
        state.read(cx).manifest_path() == Some(manifest.as_path())
    };
    states.into_iter().find(has_it)
}

impl Situation {
    pub fn new(workspace: &WeakEntity<Workspace>, cx: &mut App) -> Entity<Self> {
        let state = EdaWorkspaceState::create(cx);
        let situation = cx.new(|_| Self { stage: Stage::default(), state, followed: None });
        let all = &mut cx.default_global::<Situations>().0;
        all.retain(|_, situation| situation.is_upgradable());
        all.insert(workspace.entity_id(), situation.downgrade());
        situation
    }

    pub fn of(workspace: EntityId, cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<Situations>()?.0.get(&workspace)?.upgrade()
    }

    pub fn state(&self) -> Entity<EdaWorkspaceState> {
        self.state.clone()
    }

    pub fn stage(&self) -> &Stage {
        &self.stage
    }

    /// The manifest, if the tools can work with it.
    pub fn manifest(&self) -> Option<&Path> {
        match &self.stage {
            Stage::Project(manifest) => Some(manifest),
            _ => None,
        }
    }

    /// Returns the manifest when it is one that has not been here before.
    pub fn set(&mut self, stage: Stage, cx: &mut Context<Self>) -> Option<PathBuf> {
        if self.stage != stage {
            self.stage = stage;
            cx.notify();
        }
        let manifest = self.manifest()?.to_path_buf();
        let is_new = self.followed.as_ref() != Some(&manifest);
        is_new.then(|| self.followed.insert(manifest).clone())
    }
}

impl Stage {
    pub fn of(workspace: &Workspace, cx: &mut App) -> Self {
        let project = workspace.project().clone();
        let is_folder = |tree: gpui::Entity<project::Worktree>| {
            tree.read(cx).root_entry().is_some_and(|root| root.is_dir())
        };
        if !workspace.visible_worktrees(cx).any(is_folder) {
            return Self::NoFolder;
        }
        if !project.read(cx).is_local() {
            return Self::Remote;
        }
        match eda_root(workspace, cx) {
            Some((root, worktree)) if trust::is_trusted(&project, worktree, cx) => {
                Self::Project(root.join(MANIFEST_NAME))
            }
            Some(_) => Self::Restricted,
            None => Self::NoProject { has_sources: projects::has_sources(workspace, cx) },
        }
    }

    /// What is missing, in one sentence.
    pub fn explanation(&self) -> &'static str {
        match self {
            Self::NoFolder => {
                "Create a Verilog or SystemVerilog project, or import a folder with RTL."
            }
            Self::NoProject { has_sources: true } => {
                "This folder has Verilog files, but no ide.toml that says how to build them."
            }
            Self::NoProject { has_sources: false } => {
                "Choose a project template or import this RTL folder."
            }
            Self::Restricted => "Restricted Mode: no tool runs before you trust this folder.",
            Self::Remote => "The simulators run on this machine and need the sources here.",
            Self::Project(_) => "",
        }
    }

    /// The ways on from here.
    pub fn buttons(&self, workspace: &WeakEntity<Workspace>) -> Vec<Button> {
        let button = |label: &'static str, icon: IconName, action: Box<dyn Action>| {
            let workspace = workspace.clone();
            self.button(label, icon).on_click(move |_, window, cx| {
                dispatch(&workspace, action.boxed_clone(), window, cx);
            })
        };
        let create = || button("New Project…", IconName::Plus, Box::new(NewProject));
        match self {
            Self::NoFolder => {
                vec![
                    create(),
                    button("Import Folder…", IconName::FolderOpen, Box::new(ImportProject)),
                ]
            }
            Self::NoProject { has_sources: true } => vec![
                button("Import This Folder", IconName::FolderAdd, Box::new(ImportProject))
                    .style(ButtonStyle::Filled),
                create(),
            ],
            Self::NoProject { has_sources: false } => {
                vec![
                    create(),
                    button("Import Folder…", IconName::FolderOpen, Box::new(ImportProject)),
                ]
            }
            Self::Restricted => {
                let workspace = workspace.clone();
                let ask = self.button("Trust This Folder…", IconName::Lock);
                vec![ask.style(ButtonStyle::Filled).on_click(move |_, window, cx| {
                    workspace
                        .update(cx, |workspace, cx| {
                            workspace.show_worktree_trust_security_modal(true, window, cx);
                        })
                        .ok();
                })]
            }
            Self::Remote | Self::Project(_) => Vec::new(),
        }
    }

    fn button(&self, label: &'static str, icon: IconName) -> Button {
        Button::new(label, label)
            .label_size(LabelSize::Small)
            .style(ButtonStyle::Outlined)
            .start_icon(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
    }
}

/// Runs a command of the workspace, wherever the focus is.
pub fn dispatch(
    workspace: &WeakEntity<Workspace>,
    action: Box<dyn Action>,
    window: &mut Window,
    cx: &mut App,
) {
    if window.focused(cx).is_none()
        && let Some(workspace) = workspace.upgrade()
    {
        window.focus(&workspace.focus_handle(cx), cx);
    }
    window.dispatch_action(action, cx);
}
