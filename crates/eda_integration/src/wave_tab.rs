//! Waveform files as tabs. A `.vcd`, `.fst` or `.ghw` of any simulator opens like a source does.

use crate::dock::PANEL;
use crate::{icons, open_source, state_of};
use anyhow::Result;
use eda_panels::{EdaEvent, EdaWorkspaceState, WaveformPanel};
use gpui::{
    App, Context, Entity, EntityId, EventEmitter, FocusHandle, Focusable, Subscription, Task,
};
use project::{Project, ProjectEntryId, ProjectPath};
use std::path::PathBuf;
use std::time::Duration;
use ui::prelude::*;
use workspace::item::{Item, ItemBufferKind, ProjectItem};
use workspace::{Pane, Workspace};

/// Simulators write a waveform in many small steps.
const SETTLE: Duration = Duration::from_millis(500);

/// A waveform in the folder of a window.
pub struct WaveFile {
    path: ProjectPath,
    entry: Option<ProjectEntryId>,
    file: PathBuf,
}

impl project::ProjectItem for WaveFile {
    fn try_open(
        project: &Entity<Project>,
        path: &ProjectPath,
        cx: &mut App,
    ) -> Option<Task<Result<Entity<Self>>>> {
        let extension = path.path.extension()?.to_ascii_lowercase();
        let project = project.read(cx);
        if !["fst", "vcd", "ghw"].contains(&extension.as_str()) || !project.is_local() {
            return None;
        }
        let file = project.absolute_path(path, cx)?;
        let entry = project.entry_for_path(path, cx).map(|entry| entry.id);
        let path = path.clone();
        Some(Task::ready(Ok(cx.new(|_| Self { path, entry, file }))))
    }

    fn entry_id(&self, _: &App) -> Option<ProjectEntryId> {
        self.entry
    }

    fn project_path(&self, _: &App) -> Option<ProjectPath> {
        Some(self.path.clone())
    }

    fn is_dirty(&self) -> bool {
        false
    }
}

pub struct WaveTab {
    file: Entity<WaveFile>,
    /// Of this waveform alone. A simulation in the same window does not replace it.
    state: Entity<EdaWorkspaceState>,
    view: Entity<WaveformPanel>,
    reading_again: Option<Task<()>>,
    _changes: Subscription,
    _window: Vec<Subscription>,
}

impl WaveTab {
    /// Shows the file as it is now. The view stays where it is.
    fn read(&mut self, cx: &mut Context<Self>) {
        let file = self.file.read(cx).file.clone();
        self.state.update(cx, |state, cx| state.load_wave(file, cx));
    }

    fn on_project_event(&mut self, event: &project::Event, cx: &mut Context<Self>) {
        let project::Event::WorktreeUpdatedEntries(worktree, entries) = event else {
            return;
        };
        let own = &self.file.read(cx).path;
        if *worktree == own.worktree_id && entries.iter().any(|(path, ..)| *path == own.path) {
            self.reading_again = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SETTLE).await;
                this.update(cx, |this, cx| this.read(cx)).ok();
            }));
        }
    }

    /// A signal leads to its declaration in the project of the window.
    fn learn(&mut self, project: &Entity<EdaWorkspaceState>, cx: &mut Context<Self>) {
        let index = project.read(cx).index().clone();
        self.state.update(cx, |state, cx| state.use_index(index, cx));
    }
}

impl ProjectItem for WaveTab {
    type Item = WaveFile;

    fn for_project_item(
        project: Entity<Project>,
        _: Option<&Pane>,
        file: Entity<WaveFile>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = EdaWorkspaceState::create(cx);
        let view = cx.new(|cx| WaveformPanel::new(state.clone(), cx));
        let changes = cx.subscribe(&project, |this, _, event, cx| this.on_project_event(event, cx));
        let mut this =
            Self { file, state, view, reading_again: None, _changes: changes, _window: Vec::new() };
        this.read(cx);
        this
    }
}

impl Item for WaveTab {
    type Event = ();

    fn tab_content_text(&self, _: usize, cx: &App) -> SharedString {
        let file = &self.file.read(cx).file;
        file.file_name().unwrap_or_default().to_string_lossy().into_owned().into()
    }

    fn tab_icon(&self, _: &Window, _: &App) -> Option<Icon> {
        Some(icons::waveform())
    }

    fn tab_tooltip_text(&self, cx: &App) -> Option<SharedString> {
        Some(self.file.read(cx).file.to_string_lossy().into_owned().into())
    }

    fn for_each_project_item(
        &self,
        cx: &App,
        visit: &mut dyn FnMut(EntityId, &dyn project::ProjectItem),
    ) {
        visit(self.file.entity_id(), self.file.read(cx));
    }

    fn buffer_kind(&self, _: &App) -> ItemBufferKind {
        ItemBufferKind::Singleton
    }

    fn show_toolbar(&self) -> bool {
        false
    }

    fn added_to_workspace(
        &mut self,
        workspace: &mut Workspace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = state_of(workspace, cx);
        self.learn(&project, cx);
        let workspace = workspace.weak_handle();
        self._window = vec![
            cx.observe(&project, |this, project, cx| this.learn(&project, cx)),
            cx.subscribe_in(&self.state, window, move |_, _, event, window, cx| match event {
                EdaEvent::OpenSource(location) => {
                    workspace
                        .update(cx, |workspace, cx| open_source(workspace, location, window, cx))
                        .ok();
                }
                EdaEvent::InspectNet(net) => {
                    project.update(cx, |state, cx| state.inspect(net.clone(), cx));
                }
                _ => {}
            }),
        ];
    }
}

impl EventEmitter<()> for WaveTab {}

impl Focusable for WaveTab {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.view.focus_handle(cx)
    }
}

impl Render for WaveTab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().key_context(PANEL).size_full().child(self.view.clone())
    }
}
