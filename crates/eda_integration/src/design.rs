//! The design at a glance: the steps from source to result, the module hierarchy, and the tests
//! with their last results.

use crate::dock::{EdaPanel, PanelContext, ToggleDesign};
use crate::files::{change_manifest, generate_testbench_for, open_manifest};
use crate::{lint, run_sim, run_sweep};
use collections::HashSet;
use eda_core::{Location, RunState};
use eda_manifest::{Instance, SourceIndex};
use eda_panels::actions::{FastLint, RunSeedSweep, RunSim};
use eda_panels::{EdaWorkspaceState, Outcome, SeedState};
use gpui::{
    Action, Anchor, ClickEvent, DismissEvent, Entity, FocusHandle, Focusable, MouseButton,
    MouseDownEvent, Point, ScrollStrategy, Subscription, UniformListScrollHandle, WeakEntity,
    anchored, deferred, uniform_list,
};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use ui::prelude::*;
use ui::{CommonAnimationExt as _, ContextMenu, Disclosure, Tooltip, WithScrollbar as _};
use workspace::Workspace;
use workspace::dock::DockPosition;

/// A module cannot contain itself, but broken code can say so.
const MAX_DEPTH: usize = 64;

pub struct DesignPanel {
    workspace: WeakEntity<Workspace>,
    state: Entity<EdaWorkspaceState>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    rows: Vec<Row>,
    /// What `rows` were made from.
    index: Arc<SourceIndex>,
    obstacle: Option<Obstacle>,
    closed_sections: HashSet<Section>,
    /// Instances that are open although they begin closed, or the other way round.
    toggled: HashSet<String>,
    selected: Option<usize>,
    context_menu: Option<(Entity<ContextMenu>, Point<Pixels>, Subscription)>,
    _subscription: Subscription,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Section {
    Flow,
    Hierarchy,
    Tests,
    /// Modules the simulation top does not contain.
    Others,
}

impl Section {
    fn title(self) -> &'static str {
        match self {
            Self::Flow => "Flow",
            Self::Hierarchy => "Hierarchy",
            Self::Tests => "Tests",
            Self::Others => "Not in This Simulation",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Check,
    Simulate,
    Regression,
}

#[derive(Clone, Debug, PartialEq)]
enum Row {
    Section { section: Section, count: usize },
    Step(Step),
    Module(Module),
    Test { name: String, is_uvm: bool, location: Option<Location> },
    Note(&'static str),
}

/// Why there is nothing to say about the design.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Obstacle {
    Reading,
    Error,
}

impl Obstacle {
    /// After an error in a manifest that was fine before, the design is shown as it was.
    fn of(state: &EdaWorkspaceState) -> Option<Self> {
        match (state.graph(), state.manifest_error()) {
            (Some(_), _) => None,
            (None, None) => Some(Self::Reading),
            (None, Some(_)) => Some(Self::Error),
        }
    }
}

/// An instance, or a top.
#[derive(Clone, Debug, PartialEq)]
struct Module {
    depth: usize,
    /// Hierarchical path from the top.
    path: String,
    /// Empty for a top.
    instance: String,
    module: String,
    instantiation: Option<Location>,
    begins_open: bool,
    /// `None` if nothing is inside.
    is_open: Option<bool>,
}

impl Module {
    fn top(name: &str, begins_open: bool) -> Self {
        Self {
            depth: 0,
            path: name.to_owned(),
            instance: String::new(),
            module: name.to_owned(),
            instantiation: None,
            begins_open,
            is_open: None,
        }
    }

    fn part(&self, instance: Instance<'_>) -> Self {
        Self {
            depth: self.depth + 1,
            path: format!("{}.{}", self.path, instance.name),
            instance: instance.name.to_owned(),
            module: instance.module.to_owned(),
            instantiation: Some(instance.location),
            begins_open: false,
            is_open: None,
        }
    }
}

impl EdaPanel for DesignPanel {
    const NAME: &'static str = "Design";
    const KEY: &'static str = "EdaDesign";
    const TITLE: &'static str = "Design: hierarchy, tests and results";
    const ICON: IconName = IconName::Blocks;
    const POSITION: DockPosition = DockPosition::Right;
    const PRIORITY: u32 = 45;
    const SIZE: f32 = 290.;

    fn create(context: &PanelContext, cx: &mut Context<Self>) -> Self {
        let state = context.state.clone();
        let subscription = cx.observe(&state, |this, _, cx| this.follow(cx));
        let mut this = Self {
            workspace: context.workspace.clone(),
            state,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            rows: Vec::new(),
            index: Arc::default(),
            obstacle: None,
            closed_sections: HashSet::default(),
            toggled: HashSet::default(),
            selected: None,
            context_menu: None,
            _subscription: subscription,
        };
        this.build(cx);
        this
    }

    fn toggle_action() -> Box<dyn Action> {
        Box::new(ToggleDesign)
    }
}

/// Rows.
impl DesignPanel {
    fn follow(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if !Arc::ptr_eq(&self.index, state.index()) || self.obstacle != Obstacle::of(state) {
            self.build(cx);
        }
        cx.notify();
    }

    fn build(&mut self, cx: &mut Context<Self>) {
        self.index = self.state.read(cx).index().clone();
        self.obstacle = Obstacle::of(self.state.read(cx));
        let has_uvm = self.state.read(cx).graph().is_some_and(|graph| graph.manifest.uvm.enabled);
        let index = self.index.clone();
        let mut rows = Vec::new();

        let steps = [Step::Check, Step::Simulate, Step::Regression].map(Row::Step);
        self.add_section(&mut rows, Section::Flow, 0, steps.into());
        if let Some(obstacle) = self.obstacle {
            let note = Row::Note(match obstacle {
                Obstacle::Reading => "Reading the project…",
                Obstacle::Error => "ide.toml has to be corrected first",
            });
            self.add_section(&mut rows, Section::Hierarchy, 0, vec![note]);
            self.rows = rows;
            return cx.notify();
        }

        let mut tree = Vec::new();
        let mut used = HashSet::default();
        if index.defines(index.top()) {
            self.add_module(&mut tree, &mut used, Module::top(index.top(), true));
        } else {
            tree.push(Row::Note("No source defines the top module"));
        }
        self.add_section(&mut rows, Section::Hierarchy, used.len(), tree);

        let uvm_tests = index.uvm_tests().into_iter().filter(|_| has_uvm).map(|test| Row::Test {
            name: test.name.to_owned(),
            is_uvm: true,
            location: Some(test.location),
        });
        // The top of a UVM project only starts the tests.
        let is_bench = |name: &&str| index.is_testbench(name) && !(has_uvm && *name == index.top());
        let benches = index.tops().into_iter().filter(is_bench).map(|name| Row::Test {
            name: name.to_owned(),
            is_uvm: false,
            location: index.definition(name),
        });
        let mut tests: Vec<Row> = uvm_tests.chain(benches).collect();
        let count = tests.len();
        if tests.is_empty() {
            tests.push(Row::Note("No testbench yet: New → Testbench for This File"));
        }
        self.add_section(&mut rows, Section::Tests, count, tests);

        let is_other = |name: &&str| !used.contains(*name) && !index.is_testbench(name);
        let others: Vec<&str> = index.tops().into_iter().filter(is_other).collect();
        if !others.is_empty() {
            let mut tree = Vec::new();
            for name in &others {
                self.add_module(&mut tree, &mut HashSet::default(), Module::top(name, false));
            }
            self.add_section(&mut rows, Section::Others, others.len(), tree);
        }
        self.selected = self.selected.filter(|selected| *selected < rows.len());
        self.rows = rows;
        cx.notify();
    }

    fn add_section(&self, rows: &mut Vec<Row>, section: Section, count: usize, content: Vec<Row>) {
        rows.push(Row::Section { section, count });
        if !self.closed_sections.contains(&section) {
            rows.extend(content);
        }
    }

    fn add_module(&self, rows: &mut Vec<Row>, used: &mut HashSet<String>, mut module: Module) {
        let index = self.index.clone();
        let parts =
            if module.depth < MAX_DEPTH { index.instances(&module.module) } else { Vec::new() };
        used.insert(module.module.clone());
        let is_toggled = self.toggled.contains(&module.path);
        module.is_open = (!parts.is_empty()).then_some(module.begins_open != is_toggled);
        let mut inside = Vec::new();
        for part in parts {
            if module.is_open == Some(true) {
                inside.push(module.part(part));
            } else {
                self.mark_used(part.module, used);
            }
        }
        rows.push(Row::Module(module));
        for part in inside {
            self.add_module(rows, used, part);
        }
    }

    /// What is inside a closed instance is a part of the design all the same.
    fn mark_used(&self, module: &str, used: &mut HashSet<String>) {
        if used.insert(module.to_owned()) {
            for part in self.index.instances(module) {
                self.mark_used(part.module, used);
            }
        }
    }
}

/// What the user does.
impl DesignPanel {
    fn toggle(&mut self, at: usize, cx: &mut Context<Self>) {
        match self.rows.get(at) {
            Some(Row::Section { section, .. }) => {
                let section = *section;
                if !self.closed_sections.remove(&section) {
                    self.closed_sections.insert(section);
                }
            }
            Some(Row::Module(module)) if module.is_open.is_some() => {
                let path = module.path.clone();
                if !self.toggled.remove(&path) {
                    self.toggled.insert(path);
                }
            }
            _ => return,
        }
        self.build(cx);
    }

    /// Opens the source, or does what a step does.
    fn confirm(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(at);
        cx.notify();
        match self.rows.get(at).cloned() {
            Some(Row::Section { .. }) => self.toggle(at, cx),
            Some(Row::Step(step)) => self.run_step(step, window, cx),
            Some(Row::Module(module)) => self.open(self.index.definition(&module.module), cx),
            Some(Row::Test { location, .. }) => self.open(location, cx),
            Some(Row::Note(_)) | None => {}
        }
    }

    fn open(&self, location: Option<Location>, cx: &mut Context<Self>) {
        if let Some(location) = location {
            self.state.update(cx, |state, cx| state.open_source(location, cx));
        }
    }

    fn run_step(&self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        let command = match step {
            Step::Check => lint,
            Step::Simulate => run_sim,
            Step::Regression => run_sweep,
        };
        // The commands reveal other panels, which may be this one's neighbours.
        let workspace = self.workspace.clone();
        window.defer(cx, move |window, cx| {
            workspace.update(cx, |workspace, cx| command(workspace, window, cx)).ok();
        });
    }

    fn run_test(&self, name: String, is_uvm: bool, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        window.defer(cx, move |window, cx| {
            workspace
                .update(cx, |workspace, cx| crate::run_test(workspace, name, is_uvm, window, cx))
                .ok();
        });
    }

    fn select_by(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() - 1;
        let next = match self.selected {
            Some(at) => at.saturating_add_signed(step).min(last),
            None => 0,
        };
        self.selected = Some(next);
        self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn show_menu(
        &mut self,
        at: usize,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some(at);
        let workspace = self.workspace.clone();
        let state = self.state.clone();
        let open = |location: Option<Location>| {
            let state = state.clone();
            move |_: &mut Window, cx: &mut App| {
                if let Some(location) = location.clone() {
                    state.update(cx, |state, cx| state.open_source(location, cx));
                }
            }
        };
        let make_top = |name: &str| {
            let (workspace, name) = (workspace.clone(), name.to_owned());
            move |window: &mut Window, cx: &mut App| {
                let name = name.clone();
                change_manifest(&workspace, move |editor| editor.set_top(&name), window, cx);
            }
        };
        let menu = match self.rows.get(at).cloned() {
            Some(Row::Module(module)) => {
                let is_top = self.index.top() == module.module;
                let definition = self.index.definition(&module.module);
                let generate = {
                    let (workspace, definition) = (workspace.clone(), definition.clone());
                    move |window: &mut Window, cx: &mut App| {
                        if let Some(Location { file, line, .. }) = definition.clone() {
                            generate_testbench_for(
                                &workspace,
                                PathBuf::from(file),
                                line,
                                window,
                                cx,
                            );
                        }
                    }
                };
                let is_testbench = self.index.is_testbench(&module.module);
                let is_interface = self.index.is_interface(&module.module);
                let instantiation = module.instantiation.clone();
                ContextMenu::build(window, cx, |menu, _, _| {
                    menu.entry("Open Definition", None, open(definition))
                        .when_some(instantiation, |menu, place| {
                            menu.entry("Open Instantiation", None, open(Some(place)))
                        })
                        .when(!is_interface, |menu| {
                            menu.separator()
                                .when(!is_top, |menu| {
                                    menu.entry("Make This the Top", None, make_top(&module.module))
                                })
                                .when(!is_testbench, |menu| {
                                    menu.entry("Generate Testbench", None, generate)
                                })
                        })
                })
            }
            Some(Row::Test { name, is_uvm, location }) => {
                let run = {
                    let (workspace, name) = (workspace.clone(), name.clone());
                    move |window: &mut Window, cx: &mut App| {
                        let name = name.clone();
                        workspace
                            .update(cx, |workspace, cx| {
                                crate::run_test(workspace, name, is_uvm, window, cx);
                            })
                            .ok();
                    }
                };
                let make_usual = {
                    let (workspace, name) = (workspace.clone(), name.clone());
                    move |window: &mut Window, cx: &mut App| {
                        let name = name.clone();
                        let change = move |editor: &mut eda_project::edit::ManifestEditor| {
                            if is_uvm {
                                editor.set("uvm", "test", name);
                            } else {
                                editor.set_top(&name);
                            }
                        };
                        change_manifest(&workspace, change, window, cx);
                    }
                };
                let is_usual = self.state.read(cx).default_run() == Some(name.as_str());
                ContextMenu::build(window, cx, |menu, _, _| {
                    menu.entry("Run", None, run)
                        .when(!is_usual, |menu| {
                            menu.entry("Run This One with F5", None, make_usual)
                        })
                        .separator()
                        .entry("Open Source", None, open(location))
                })
            }
            _ => return,
        };
        window.focus(&menu.focus_handle(cx), cx);
        let subscription =
            cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
                if this
                    .context_menu
                    .as_ref()
                    .is_some_and(|menu| menu.0.focus_handle(cx).contains_focused(window, cx))
                {
                    window.focus(&this.focus, cx);
                }
                this.context_menu = None;
                cx.notify();
            });
        self.context_menu = Some((menu, position, subscription));
        cx.notify();
    }
}

/// Icon, its color and what stands next to it.
type Status = (IconName, Color, SharedString);

/// Drawing.
impl DesignPanel {
    fn status_of(&self, step: Step, cx: &App) -> Status {
        let state = self.state.read(cx);
        let old = |is_current: bool| if is_current { "" } else { ", outdated" };
        match step {
            Step::Check if state.is_linting() => {
                (IconName::LoadCircle, Color::Accent, "checking…".into())
            }
            Step::Check => match state.lint_outcome() {
                None => (IconName::Circle, Color::Muted, "not checked yet".into()),
                Some(found) => {
                    let old = old(found.is_current);
                    let count = |number: usize, what: &str| {
                        format!("{number} {what}{}", if number == 1 { "" } else { "s" })
                    };
                    match (found.errors, found.warnings) {
                        (0, 0) => {
                            // With UVM the quick check leaves the testbench to the build.
                            let is_rtl_only =
                                state.graph().is_some_and(|graph| graph.manifest.uvm.enabled);
                            let what = if is_rtl_only { "RTL clean" } else { "clean" };
                            (IconName::Check, Color::Success, format!("{what}{old}").into())
                        }
                        (0, warnings) => {
                            let text = count(warnings, "warning") + old;
                            (IconName::Warning, Color::Warning, text.into())
                        }
                        (errors, _) => {
                            (IconName::XCircle, Color::Error, (count(errors, "error") + old).into())
                        }
                    }
                }
            },
            Step::Simulate => {
                let name = state.default_run().unwrap_or_default();
                match state.run_state() {
                    RunState::Compiling { units } => {
                        let units =
                            units.map_or(String::new(), |(done, all)| format!(" {done}/{all}"));
                        (IconName::LoadCircle, Color::Accent, format!("building{units}").into())
                    }
                    RunState::Running { progress } => {
                        let text = format!("running {:.0} %", progress * 100.);
                        (IconName::LoadCircle, Color::Accent, text.into())
                    }
                    _ => describe(name, state.outcome(name)),
                }
            }
            Step::Regression => {
                let seeds =
                    state.graph().map_or(0, |graph| graph.manifest.regression.seeds.0.len());
                let count = |wanted: bool| {
                    let verdicts = state.seeds().values().filter_map(SeedState::verdict);
                    verdicts.filter(|verdict| verdict.passed() == wanted).count()
                };
                match (count(true), count(false)) {
                    _ if seeds == 0 => (IconName::Circle, Color::Muted, "no seeds".into()),
                    (0, 0) => {
                        let text =
                            if seeds == 1 { "1 seed".into() } else { format!("{seeds} seeds") };
                        (IconName::Circle, Color::Muted, text.into())
                    }
                    (1, 0) if seeds == 1 => (IconName::Check, Color::Success, "passed".into()),
                    (passed, 0) if passed >= seeds => {
                        (IconName::Check, Color::Success, format!("all {passed} passed").into())
                    }
                    (passed, 0) => (
                        IconName::Circle,
                        Color::Muted,
                        format!("{passed} of {seeds} passed").into(),
                    ),
                    (_, failed) => (
                        IconName::XCircle,
                        Color::Error,
                        format!("{failed} of {seeds} failed").into(),
                    ),
                }
            }
        }
    }

    fn render_row(&self, at: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(at) else {
            return div().into_any_element();
        };
        let colors = cx.theme().colors();
        let (hover, selected) = (colors.ghost_element_hover, colors.ghost_element_selected);
        let is_selected = self.selected == Some(at) && self.focus.contains_focused(window, cx);
        let base = h_flex()
            .id(at)
            .group("row")
            .w_full()
            .h(rems_from_px(24_f32))
            .gap_1()
            .pr_2()
            .when(is_selected, |this| this.bg(selected));
        let clickable = |this: gpui::Stateful<gpui::Div>| {
            this.cursor_pointer().hover(move |style| style.bg(hover))
        };
        match row {
            Row::Section { section, count } => {
                let is_open = !self.closed_sections.contains(section);
                let count = (*count > 0).then(|| {
                    Label::new(count.to_string()).size(LabelSize::XSmall).color(Color::Muted)
                });
                clickable(base)
                    .pl_1()
                    .bg(colors.surface_background)
                    .border_t_1()
                    .border_color(colors.border_variant)
                    .child(Disclosure::new("open", is_open))
                    .child(
                        Label::new(section.title().to_uppercase())
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    )
                    .child(div().flex_1())
                    .children(count)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(at, cx)))
                    .into_any_element()
            }
            Row::Step(step) => self.render_step(base, *step, at, cx).into_any_element(),
            Row::Module(module) => {
                let icon = match (self.index.is_interface(&module.module), module.depth) {
                    (true, _) => IconName::ArrowRightLeft,
                    (false, 0) if self.index.is_testbench(&module.module) => IconName::Screen,
                    (false, _) => IconName::Box,
                };
                let (name, kind) = if module.instance.is_empty() {
                    (module.module.clone(), None)
                } else {
                    (module.instance.clone(), Some(module.module.clone()))
                };
                let chevron = match module.is_open {
                    Some(is_open) => Disclosure::new("open", is_open)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.toggle(at, cx);
                        }))
                        .into_any_element(),
                    None => div().w(rems_from_px(20_f32)).flex_none().into_any_element(),
                };
                let path = module.path.clone();
                clickable(base)
                    .pl(rems_from_px(4. + 14. * module.depth as f32))
                    .child(chevron)
                    .child(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
                    .child(Label::new(name).size(LabelSize::Small).single_line())
                    .children(kind.map(|kind| {
                        Label::new(kind).size(LabelSize::Small).color(Color::Muted).truncate()
                    }))
                    .tooltip(Tooltip::text(path))
                    .on_click(cx.listener(move |this, _, window, cx| this.confirm(at, window, cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.show_menu(at, event.position, window, cx);
                        }),
                    )
                    .into_any_element()
            }
            Row::Test { name, is_uvm, .. } => {
                let (name, is_uvm) = (name.clone(), *is_uvm);
                let state = self.state.read(cx);
                let is_running = state.is_busy() && state.run_name() == Some(name.as_str());
                let is_usual = state.default_run() == Some(name.as_str());
                let (icon, color, detail) = if is_running {
                    (IconName::LoadCircle, Color::Accent, "running".into())
                } else {
                    describe("", state.outcome(&name))
                };
                let is_busy = state.is_busy();
                let run = {
                    let name = name.clone();
                    IconButton::new("run", IconName::PlayFilled)
                        .icon_size(IconSize::Small)
                        .icon_color(if is_busy { Color::Disabled } else { Color::Success })
                        .disabled(is_busy)
                        .aria_label(format!("Run {name}"))
                        .tooltip(Tooltip::text(format!("Run {name}")))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.run_test(name.clone(), is_uvm, window, cx);
                        }))
                };
                clickable(base)
                    .pl_2()
                    .child(status_icon(icon, color))
                    .child(Label::new(name).size(LabelSize::Small).truncate())
                    .when(is_usual, |this| {
                        this.child(Label::new("F5").size(LabelSize::XSmall).color(Color::Accent))
                    })
                    .child(div().flex_1())
                    .child(
                        Label::new(detail)
                            .size(LabelSize::XSmall)
                            .color(Color::Muted)
                            .single_line(),
                    )
                    .child(run)
                    .on_click(cx.listener(move |this, _, window, cx| this.confirm(at, window, cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.show_menu(at, event.position, window, cx);
                        }),
                    )
                    .into_any_element()
            }
            Row::Note(text) => base
                .pl_3()
                .child(Label::new(*text).size(LabelSize::Small).color(Color::Muted).truncate())
                .into_any_element(),
        }
    }

    fn render_step(
        &self,
        base: gpui::Stateful<gpui::Div>,
        step: Step,
        at: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (name, action, explanation): (_, Box<dyn Action>, _) = match step {
            Step::Check => ("Lint", Box::new(FastLint), "Checks the design without building it"),
            Step::Simulate => {
                ("Simulate", Box::new(RunSim), "Builds if necessary and runs one seed")
            }
            Step::Regression => ("Regression", Box::new(RunSeedSweep), "Runs every seed"),
        };
        let (icon, color, detail) = self.status_of(step, cx);
        let is_busy = self.state.read(cx).is_busy() && step != Step::Check;
        let hover = cx.theme().colors().ghost_element_hover;
        base.pl_2()
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .child(status_icon(icon, color))
            .child(Label::new(name).size(LabelSize::Small).single_line())
            .child(
                div().flex_1().min_w_0().overflow_hidden().child(
                    Label::new(detail).size(LabelSize::Small).color(Color::Muted).truncate(),
                ),
            )
            .child(
                IconButton::new("run", IconName::PlayFilled)
                    .icon_size(IconSize::Small)
                    .icon_color(if is_busy { Color::Disabled } else { Color::Success })
                    .disabled(is_busy)
                    .aria_label(name)
                    .tooltip(move |_, cx| Tooltip::with_meta(name, Some(&*action), explanation, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.run_step(step, window, cx);
                    })),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.selected = Some(at);
                // The step itself does nothing at the first click: a build can take long.
                if event.click_count() == 2 {
                    this.run_step(step, window, cx);
                }
                cx.notify();
            }))
    }

    fn render_header(&self, cx: &App) -> impl IntoElement + use<> {
        let state = self.state.read(cx);
        let (name, files) = match state.graph() {
            Some(graph) => {
                let count = graph.sources.len() + graph.includes.len();
                let files = if count == 1 { "1 file".into() } else { format!("{count} files") };
                (graph.manifest.project.name.clone(), Some(files))
            }
            None => {
                let folder = state.manifest_path().and_then(|path| path.parent()?.file_name());
                (folder.unwrap_or_default().to_string_lossy().into_owned(), None)
            }
        };
        let workspace = self.workspace.clone();
        h_flex()
            .flex_none()
            .w_full()
            .h(rems_from_px(32_f32))
            .pl_2()
            .pr_1()
            .gap_1p5()
            .child(Icon::new(IconName::Blocks).size(IconSize::Small).color(Color::Accent))
            .child(Label::new(name).truncate())
            .children(files.map(|files| {
                Label::new(files).size(LabelSize::Small).color(Color::Muted).single_line()
            }))
            .child(div().flex_1())
            .child(
                IconButton::new("manifest", IconName::Settings)
                    .icon_size(IconSize::Small)
                    .icon_color(Color::Muted)
                    .aria_label("Open ide.toml")
                    .tooltip(Tooltip::text("Open ide.toml"))
                    .on_click(move |_, window, cx| open_manifest(&workspace, window, cx)),
            )
    }
}

/// The result of a test in a few words, after its name if one is given. It is outdated once a file
/// has changed that the test depends on.
fn describe(name: &str, outcome: Option<Outcome>) -> Status {
    let with_name = |text: String| -> SharedString {
        match (name.is_empty(), text.is_empty()) {
            (true, _) => text.into(),
            (false, true) => name.to_owned().into(),
            (false, false) => format!("{name}: {text}").into(),
        }
    };
    let Some(Outcome { passed, failed, is_current }) = outcome else {
        return (IconName::Circle, Color::Muted, with_name(String::new()));
    };
    let old = if is_current { "" } else { ", outdated" };
    match (passed, failed) {
        (0, 0) => (IconName::XCircle, Color::Error, with_name(format!("does not build{old}"))),
        (_, 0) => {
            let color = if is_current { Color::Success } else { Color::Muted };
            (IconName::Check, color, with_name(format!("passed{old}")))
        }
        (0, 1) => (IconName::XCircle, Color::Error, with_name(format!("failed{old}"))),
        (passed, failed) => {
            let text = format!("{failed} of {} failed{old}", passed + failed);
            (IconName::XCircle, Color::Error, with_name(text))
        }
    }
}

fn status_icon(icon: IconName, color: Color) -> AnyElement {
    let shown = Icon::new(icon).size(IconSize::Small).color(color);
    match icon {
        IconName::LoadCircle => shown.with_rotate_animation(2).into_any_element(),
        _ => shown.into_any_element(),
    }
}

impl Focusable for DesignPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DesignPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = uniform_list(
            "design",
            self.rows.len(),
            cx.processor(|this, range: Range<usize>, window, cx| {
                range.map(|at| this.render_row(at, window, cx)).collect()
            }),
        )
        .size_full()
        .track_scroll(&self.scroll);
        v_flex()
            .id("design-panel")
            .key_context("DesignPanel menu")
            .track_focus(&self.focus)
            .size_full()
            .bg(cx.theme().colors().panel_background)
            .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| this.select_by(1, cx)))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, _, cx| this.select_by(-1, cx)))
            .on_action(cx.listener(|this, _: &menu::Confirm, window, cx| {
                if let Some(at) = this.selected {
                    this.confirm(at, window, cx);
                }
            }))
            .child(self.render_header(cx))
            .child(div().flex_1().min_h_0().child(list).vertical_scrollbar_for(
                &self.scroll,
                window,
                cx,
            ))
            .children(self.context_menu.as_ref().map(|(menu, position, _)| {
                deferred(anchored().position(*position).anchor(Anchor::TopLeft).child(menu.clone()))
                    .with_priority(1)
            }))
    }
}
