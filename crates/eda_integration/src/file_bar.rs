//! What can be done with the open Verilog file, next to its breadcrumbs.

use crate::files::add_to_project;
use crate::situation::Situation;
use crate::{run_test, show_schematic};
use eda_core::CanonPath;
use eda_panels::EdaWorkspaceState;
use eda_panels::actions::ShowSchematic;
use editor::{Editor, EditorEvent};
use gpui::{Entity, EventEmitter, Subscription, WeakEntity, canvas};
use std::path::PathBuf;
use ui::prelude::*;
use ui::{ButtonLike, Tooltip};
use workspace::{ItemHandle, ToolbarItemEvent, ToolbarItemLocation, ToolbarItemView, Workspace};
use zed_actions::eda::GenerateTestbench;

pub struct FileBar {
    workspace: WeakEntity<Workspace>,
    situation: Entity<Situation>,
    state: Entity<EdaWorkspaceState>,
    /// The file in the pane, if it is a Verilog file: as Zed knows it, and as the project does.
    file: Option<(PathBuf, CanonPath)>,
    /// The editor in the pane. Its file can be renamed.
    editor: Option<(WeakEntity<Editor>, Subscription)>,
    /// The breadcrumbs need the room more than the names of the buttons.
    is_narrow: bool,
    _subscriptions: [Subscription; 2],
}

/// Width of an editor in which the buttons have names.
const WIDE: Rems = rems(38.);

impl FileBar {
    pub fn new(
        workspace: WeakEntity<Workspace>,
        situation: Entity<Situation>,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = situation.read(cx).state();
        let subscriptions = [
            cx.observe(&situation, |this, _, cx| {
                cx.emit(ToolbarItemEvent::ChangeLocation(this.location(cx)));
                cx.notify();
            }),
            cx.observe(&state, |_, _, cx| cx.notify()),
        ];
        Self {
            workspace,
            situation,
            state,
            file: None,
            editor: None,
            is_narrow: false,
            _subscriptions: subscriptions,
        }
    }

    /// Learns the width of the pane from a frame, for the next one.
    fn measure(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        let look = move |_, window: &mut Window, cx: &mut App| {
            window.defer(cx, move |window, cx| {
                let wide = WIDE.to_pixels(window.rem_size());
                this.update(cx, |this, cx| {
                    let editor = this.editor.as_ref().and_then(|(editor, _)| editor.upgrade());
                    let bounds = editor.and_then(|editor| editor.read(cx).last_bounds().copied());
                    let is_narrow = bounds.is_some_and(|bounds| bounds.size.width < wide);
                    if is_narrow != this.is_narrow {
                        this.is_narrow = is_narrow;
                        cx.notify();
                    }
                })
                .ok();
            });
        };
        canvas(look, |_, (), _, _| {}).absolute().size_0()
    }

    fn follow(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let buffer = editor.read(cx).buffer().read(cx).as_singleton();
        let path = buffer.and_then(|buffer| {
            let buffer = buffer.read(cx);
            Some(buffer.file()?.as_local()?.abs_path(cx))
        });
        let path = path.filter(|path| eda_project::is_verilog(&path.to_string_lossy()));
        self.file = path.and_then(|path| Some((path.clone(), CanonPath::new(path).ok()?)));
        cx.emit(ToolbarItemEvent::ChangeLocation(self.location(cx)));
        cx.notify();
    }

    fn location(&self, cx: &App) -> ToolbarItemLocation {
        if self.file.is_some() && self.situation.read(cx).manifest().is_some() {
            ToolbarItemLocation::PrimaryRight
        } else {
            ToolbarItemLocation::Hidden
        }
    }

    fn content(&self, cx: &App) -> Content {
        let state = self.state.read(cx);
        let (Some((path, file)), Some(graph)) = (&self.file, state.graph()) else {
            return Content::default();
        };
        let index = state.index();
        let shown = file.to_tool();
        let tests = index.uvm_tests();
        let mut here = tests.iter().filter(|test| test.location.file == shown);
        // Of several tests, the one F5 runs.
        let usual = here.clone().find(|test| state.uvm_test() == Some(test.name));
        let test = usual.or_else(|| here.next()).map(|test| (test.name.to_owned(), true));
        let modules = index.modules_in(file);
        // The top of a UVM project only starts the tests.
        let is_starter = |name: &str| graph.manifest.uvm.enabled && name == index.top();
        let is_bench = |name: &&&str| index.is_testbench(name) && !is_starter(name);
        let bench = modules.iter().find(is_bench).map(|name| ((*name).to_owned(), false));
        let is_design = |name: &&str| !index.is_testbench(name) && !index.is_interface(name);
        let extension = path.extension().and_then(|extension| extension.to_str());
        let is_source = matches!(extension, Some("sv" | "v"));
        let is_known = graph.sources.iter().any(|source| source.path == *file)
            || graph.includes.iter().any(|include| include.path == *file);
        Content {
            test: test.or(bench),
            has_design: modules.iter().any(is_design),
            is_missing: is_source && !is_known,
        }
    }
}

#[derive(Default)]
struct Content {
    /// A test or testbench, with whether it is a UVM test.
    test: Option<(String, bool)>,
    /// There is a module that can have a testbench and a schematic.
    has_design: bool,
    /// The project does not list the file.
    is_missing: bool,
}

impl EventEmitter<ToolbarItemEvent> for FileBar {}

impl ToolbarItemView for FileBar {
    fn set_active_pane_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> ToolbarItemLocation {
        self.file = None;
        self.editor = None;
        if let Some(editor) = item.and_then(|item| item.downcast::<Editor>()) {
            let subscription = cx.subscribe(&editor, |this, editor, event, cx| {
                if matches!(event, EditorEvent::TitleChanged | EditorEvent::Saved) {
                    this.follow(&editor, cx);
                }
            });
            self.editor = Some((editor.downgrade(), subscription));
            self.follow(&editor, cx);
        }
        self.location(cx)
    }
}

impl Render for FileBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Content { test, has_design, is_missing } = self.content(cx);
        let is_busy = self.state.read(cx).is_busy();
        let is_narrow = self.is_narrow;
        let button =
            |name: SharedString, icon: IconName, color: Color, explanation: &'static str| {
                ButtonLike::new(name.clone())
                    .tab_index(0_isize)
                    .aria_label(name.clone())
                    .child(Icon::new(icon).size(IconSize::Small).color(color))
                    .when(!is_narrow, |button| {
                        button.child(Label::new(name.clone()).size(LabelSize::Small))
                    })
                    .tooltip(move |_, cx| Tooltip::with_meta(name.clone(), None, explanation, cx))
            };
        let run = test.map(|(name, is_uvm)| {
            let workspace = self.workspace.clone();
            let color = if is_busy { Color::Disabled } else { Color::Success };
            let explanation = "Builds if necessary and runs this one";
            button(format!("Run {name}").into(), IconName::PlayFilled, color, explanation)
                .disabled(is_busy)
                .on_click(move |_, window, cx| {
                    let name = name.clone();
                    workspace
                        .update(cx, |workspace, cx| run_test(workspace, name, is_uvm, window, cx))
                        .ok();
                })
        });
        let add = self.file.as_ref().filter(|_| is_missing).map(|(path, _)| {
            let (workspace, path) = (self.workspace.clone(), path.clone());
            let explanation = "ide.toml does not list this file, so no tool reads it";
            button("Add to Project".into(), IconName::FolderAdd, Color::Warning, explanation)
                .on_click(move |_, window, cx| add_to_project(&workspace, &path, window, cx))
        });
        let testbench = has_design.then(|| {
            let explanation = "Generates a testbench for the module at the cursor";
            button("Testbench".into(), IconName::Plus, Color::Muted, explanation)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(GenerateTestbench), cx))
        });
        let schematic = has_design.then(|| {
            let workspace = self.workspace.clone();
            let explanation = "Shows the logic around the signal at the cursor";
            button("Schematic".into(), IconName::GitGraph, Color::Muted, explanation)
                .tooltip(move |_, cx| {
                    Tooltip::with_meta("Schematic", Some(&ShowSchematic), explanation, cx)
                })
                .on_click(move |_, window, cx| {
                    workspace
                        .update(cx, |workspace, cx| show_schematic(workspace, window, cx))
                        .ok();
                })
        });
        h_flex()
            .gap_0p5()
            .pr_1()
            .child(self.measure(cx))
            .children(add)
            .children(run)
            .children(testbench)
            .children(schematic)
    }
}
