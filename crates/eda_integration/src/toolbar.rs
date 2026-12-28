//! The bar below the title: what runs, how it runs, and how it went.

use crate::dock::DockPanel;
use crate::files::{change_manifest, open_manifest};
use crate::problems::ProblemsPanel;
use crate::situation::{Situation, Stage};
use crate::{lint, open_source, reveal_log, run_sim, run_sweep};
use eda_core::{RunState, SimEngine};
use eda_manifest::Profile;
use eda_panels::actions::{FastLint, RunSeedSweep, RunSim, StopJob};
use eda_panels::{EdaWorkspaceState, SeedState, StatusItem};
use eda_project::edit::ManifestEditor;
use gpui::{Action, Anchor, Entity, Role, Subscription, WeakEntity};
use ui::prelude::*;
use ui::{ButtonLike, ContextMenu, ContextMenuEntry, Divider, PopoverMenu, TintColor, Tooltip};
use workspace::Workspace;
use zed_actions::eda::{
    GenerateTestbench, ImportProject, NewProject, NewSvModule, NewUvmComponent, NewVerilogProject,
};

type Command = fn(&mut Workspace, &mut Window, &mut Context<Workspace>);

pub struct Toolbar {
    workspace: WeakEntity<Workspace>,
    situation: Entity<Situation>,
    state: Entity<EdaWorkspaceState>,
    _subscriptions: [Subscription; 2],
}

/// More seeds than this do not fit into a menu anybody would read.
const LISTED_SEEDS: usize = 50;

const VERBOSITIES: [&str; 6] =
    ["UVM_NONE", "UVM_LOW", "UVM_MEDIUM", "UVM_HIGH", "UVM_FULL", "UVM_DEBUG"];

impl Toolbar {
    pub fn new(
        workspace: WeakEntity<Workspace>,
        situation: Entity<Situation>,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = situation.read(cx).state();
        let subscriptions = [
            cx.observe(&situation, |_, _, cx| cx.notify()),
            cx.observe(&state, |_, _, cx| cx.notify()),
        ];
        Self { workspace, situation, state, _subscriptions: subscriptions }
    }

    fn command(
        &self,
        label: impl Into<SharedString>,
        icon: Icon,
        action: &dyn Action,
        explanation: &'static str,
        run: Command,
    ) -> Button {
        let label = label.into();
        let workspace = self.workspace.clone();
        let action = action.boxed_clone();
        Button::new(label.clone(), label.clone())
            .label_size(LabelSize::Small)
            .tab_index(0_isize)
            .start_icon(icon.size(IconSize::Small))
            .tooltip(move |_, cx| {
                Tooltip::with_meta(label.clone(), Some(&*action), explanation, cx)
            })
            .on_click(move |_, window, cx| {
                workspace.update(cx, |workspace, cx| run(workspace, window, cx)).ok();
            })
    }

    fn render_commands(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = self.state.read(cx);
        let is_busy = state.is_busy();
        let seeds = state.graph().map_or(1, |graph| graph.manifest.regression.seeds.0.len());
        let icon = |name| Icon::new(name).color(Color::Muted);
        let run = self
            .command(
                "Run",
                Icon::new(IconName::PlayFilled).color(Color::Success),
                &RunSim,
                "Builds what has changed and runs the selected test and seed",
                run_sim,
            )
            .style(ButtonStyle::Tinted(TintColor::Success))
            .disabled(is_busy);
        let sweep = self
            .command(
                if seeds == 1 { "All Seeds".to_owned() } else { format!("All {seeds} Seeds") },
                icon(IconName::Table),
                &RunSeedSweep,
                "Runs every seed of the regression, several at a time",
                run_sweep,
            )
            .disabled(is_busy);
        let check = self
            .command(
                "Lint",
                icon(IconName::Check),
                &FastLint,
                "Checks the design without building it",
                lint,
            )
            .loading(state.is_linting())
            .disabled(state.is_linting());
        let can_stop = is_busy || state.is_linting();
        let color = if can_stop { Color::Error } else { Color::Disabled };
        let stop = IconButton::new("stop", IconName::Stop)
            .icon_size(IconSize::Small)
            .icon_color(color)
            .tab_index(0_isize)
            .aria_label("Stop")
            .disabled(!can_stop)
            .tooltip(Tooltip::for_action_title("Stop", &StopJob))
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |state, cx| state.cancel(cx));
            }));
        h_flex().flex_none().gap_1().child(run).child(stop).child(sweep).child(check)
    }

    /// A caption and the present choice, with a menu behind it.
    fn choice(
        &self,
        id: &'static str,
        value: String,
        explanation: &'static str,
        menu: fn(ContextMenu, &Choices, &App) -> ContextMenu,
    ) -> impl IntoElement + use<> {
        let choices = Choices { workspace: self.workspace.clone(), state: self.state.clone() };
        PopoverMenu::new(id)
            .anchor(Anchor::TopLeft)
            .attach(Anchor::BottomLeft)
            .trigger_with_tooltip(
                ButtonLike::new((id, 0_usize))
                    .tab_index(0_isize)
                    .aria_label(format!("{id}: {value}"))
                    .child(Label::new(id).size(LabelSize::Small).color(Color::Muted))
                    .child(
                        div().max_w_40().child(Label::new(value).size(LabelSize::Small).truncate()),
                    )
                    .child(
                        Icon::new(IconName::ChevronDown).size(IconSize::XSmall).color(Color::Muted),
                    ),
                Tooltip::text(explanation),
            )
            .menu(move |window, cx| {
                let choices = choices.clone();
                Some(ContextMenu::build(window, cx, move |empty, _, cx| menu(empty, &choices, cx)))
            })
    }

    fn render_choices(&self, is_wide: bool, cx: &App) -> impl IntoElement + use<> {
        let state = self.state.read(cx);
        let Some(graph) = state.graph() else {
            return h_flex();
        };
        let manifest = &graph.manifest;
        let seeds = &manifest.regression.seeds.0;
        let seed = state.selected_seed().or(seeds.first().copied()).unwrap_or(1);
        let test = manifest.uvm.enabled.then(|| {
            let test = state.uvm_test().unwrap_or("none").to_owned();
            self.choice("Test", test, "The UVM test that runs", test_menu)
        });
        let engine = match manifest.sim.engine {
            SimEngine::Verilator => "Verilator",
            SimEngine::Icarus => "Icarus",
        };
        let profile = match manifest.sim.profile {
            Profile::DebugWaves => "Waveform",
            Profile::Fast => "Fast",
        };
        let top = self.choice(
            "Top",
            manifest.project.top.clone(),
            "The module that is simulated, usually a testbench",
            top_menu,
        );
        h_flex()
            .min_w_0()
            .overflow_hidden()
            .gap_0p5()
            .child(top)
            .children(test)
            .child(self.choice("Seed", seed.to_string(), "The seed that Run uses", seed_menu))
            .when(is_wide, |this| {
                this.child(self.choice("Engine", engine.into(), "The simulator", engine_menu))
                    .child(self.choice(
                        "Mode",
                        profile.into(),
                        "Record a waveform, or run as fast as possible",
                        profile_menu,
                    ))
            })
    }

    /// How the present or last job is doing. A click opens the log, or the place in `ide.toml` that
    /// has to be corrected before anything can run.
    fn render_result(&self, cx: &App) -> impl IntoElement + use<> {
        let state = self.state.read(cx);
        let problem = state.manifest_error().filter(|_| !state.is_busy()).cloned();
        let (color, icon) = match state.run_state() {
            _ if problem.is_some() => (Color::Error, IconName::XCircle),
            _ if state.is_linting() => (Color::Accent, IconName::LoadCircle),
            RunState::Compiling { .. } | RunState::Running { .. } => {
                (Color::Accent, IconName::LoadCircle)
            }
            RunState::Done(summary) if summary.failed() == 0 => (Color::Success, IconName::Check),
            RunState::Done(_) | RunState::Failed(_) => (Color::Error, IconName::XCircle),
            RunState::Idle => (Color::Muted, IconName::Circle),
        };
        let detail = match state.run_state() {
            _ if problem.is_some() => String::new(),
            RunState::Done(summary) => format!("{:.1} s", summary.total_time.as_secs_f64()),
            RunState::Failed(error) => error.clone(),
            RunState::Compiling { .. } | RunState::Running { .. } => {
                state.run_name().unwrap_or_default().to_owned()
            }
            RunState::Idle => String::new(),
        };
        let workspace = self.workspace.clone();
        let explanation: SharedString = match &problem {
            Some(problem) => problem.message.clone().into(),
            None => "Open the log".into(),
        };
        let place = problem.map(|problem| problem.location);
        ButtonLike::new("result")
            .tab_index(0_isize)
            .aria_label("Result")
            .child(Icon::new(icon).size(IconSize::Small).color(color))
            .child(Label::new(StatusItem::verdict(state)).size(LabelSize::Small).color(color))
            .child(
                div().max_w_40().child(
                    Label::new(detail).size(LabelSize::Small).color(Color::Muted).truncate(),
                ),
            )
            .tooltip(Tooltip::text(explanation))
            .on_click(move |_, window, cx| {
                let result = workspace.update(cx, |workspace, cx| match &place {
                    None => reveal_log(workspace, window, cx),
                    Some(place) => {
                        workspace.reveal_panel::<DockPanel<ProblemsPanel>>(window, cx);
                        if let Some(place) = place {
                            open_source(workspace, place, window, cx);
                        }
                    }
                });
                result.ok();
            })
    }

    fn render_new_menu(&self) -> impl IntoElement + use<> {
        PopoverMenu::new("new")
            .anchor(Anchor::TopRight)
            .attach(Anchor::BottomRight)
            .trigger_with_tooltip(
                Button::new("new-button", "New")
                    .label_size(LabelSize::Small)
                    .tab_index(0_isize)
                    .start_icon(Icon::new(IconName::Plus).size(IconSize::Small).color(Color::Muted))
                    .end_icon(
                        Icon::new(IconName::ChevronDown).size(IconSize::XSmall).color(Color::Muted),
                    ),
                Tooltip::text("New module, testbench, UVM class or project"),
            )
            .menu(|window, cx| {
                Some(ContextMenu::build(window, cx, |menu, _, _| {
                    menu.action("Module…", NewSvModule.boxed_clone())
                        .action("Testbench for This File", GenerateTestbench.boxed_clone())
                        .action("UVM Component…", NewUvmComponent.boxed_clone())
                        .separator()
                        .action("Verilog Project…", NewVerilogProject.boxed_clone())
                        .action("SystemVerilog Project…", NewProject.boxed_clone())
                        .action("Import Folder…", ImportProject.boxed_clone())
                }))
            })
    }

    fn render_manifest_button(&self) -> impl IntoElement + use<> {
        let workspace = self.workspace.clone();
        IconButton::new("manifest", IconName::FileToml)
            .icon_size(IconSize::Small)
            .icon_color(Color::Muted)
            .tab_index(0_isize)
            .aria_label("Open ide.toml")
            .tooltip(|_, cx| {
                Tooltip::with_meta("Open ide.toml", None, "Sources, defines, seeds and options", cx)
            })
            .on_click(move |_, window, cx| open_manifest(&workspace, window, cx))
    }
}

impl Render for Toolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let stage = self.situation.read(cx).stage().clone();
        let width = window.viewport_size().width / window.rem_size();
        let is_wide = width > 72.;
        let bar = h_flex()
            .id("eda-toolbar")
            .role(Role::Toolbar)
            .aria_label("Simulation")
            .tab_group()
            .flex_none()
            .w_full()
            .h(rems_from_px(36_f32))
            .px_2()
            .gap_1p5()
            .border_t_1()
            .border_color(cx.theme().colors().border_variant)
            .bg(cx.theme().colors().title_bar_background);
        let bar = match &stage {
            Stage::Project(_) => bar
                .child(self.render_commands(cx))
                .child(Divider::vertical())
                .child(self.render_choices(is_wide, cx))
                .child(self.render_manifest_button())
                .child(div().flex_1())
                .child(self.render_result(cx)),
            other => bar
                .child(Icon::new(IconName::Info).size(IconSize::Small).color(Color::Muted))
                .child(
                    Label::new(other.explanation())
                        .size(LabelSize::Small)
                        .color(Color::Muted)
                        .truncate(),
                )
                .children(other.buttons(&self.workspace))
                .child(div().flex_1()),
        };
        bar.when(stage != Stage::NoFolder, |bar| {
            bar.child(Divider::vertical()).child(self.render_new_menu())
        })
    }
}

/// What the entries of a menu work with.
#[derive(Clone)]
struct Choices {
    workspace: WeakEntity<Workspace>,
    state: Entity<EdaWorkspaceState>,
}

impl Choices {
    /// An entry that writes one option to `ide.toml`.
    fn option(
        &self,
        menu: ContextMenu,
        label: impl Into<SharedString>,
        is_current: bool,
        change: impl Fn(&mut ManifestEditor) + Clone + 'static,
    ) -> ContextMenu {
        let workspace = self.workspace.clone();
        menu.toggleable_entry(label, is_current, IconPosition::Start, None, move |window, cx| {
            if !is_current {
                change_manifest(&workspace, change.clone(), window, cx);
            }
        })
    }
}

fn top_menu(mut menu: ContextMenu, choices: &Choices, cx: &App) -> ContextMenu {
    let state = choices.state.read(cx);
    let (index, current) = (state.index(), state.index().top());
    let (benches, designs): (Vec<&str>, Vec<&str>) =
        index.tops().into_iter().partition(|top| index.is_testbench(top));
    if benches.is_empty() && designs.is_empty() {
        menu = menu.label("There is no module yet");
    }
    let groups = [("Testbenches", benches), ("Modules, driven by a generated clock", designs)];
    for (title, tops) in groups.into_iter().filter(|(_, tops)| !tops.is_empty()) {
        menu = menu.header(title);
        for top in tops {
            let name = top.to_owned();
            menu = choices.option(menu, name.clone(), top == current, move |editor| {
                editor.set_top(&name);
            });
        }
    }
    menu
}

fn test_menu(mut menu: ContextMenu, choices: &Choices, cx: &App) -> ContextMenu {
    let state = choices.state.read(cx);
    let tests = state.index().uvm_tests();
    menu = menu.header("UVM Test");
    if tests.is_empty() {
        menu = menu.label("No class extends uvm_test yet");
    }
    for test in tests {
        let name = test.name.to_owned();
        let is_current = state.uvm_test() == Some(test.name);
        menu = choices.option(menu, name.clone(), is_current, move |editor| {
            editor.set("uvm", "test", name.as_str());
        });
    }
    let current = state.graph().map(|graph| graph.manifest.uvm.verbosity.clone());
    let choices = choices.clone();
    menu.separator().submenu("Verbosity", move |mut menu, _, _| {
        for verbosity in VERBOSITIES {
            let is_current = current.as_deref() == Some(verbosity);
            menu = choices.option(menu, verbosity, is_current, move |editor| {
                editor.set("uvm", "verbosity", verbosity);
            });
        }
        menu
    })
}

fn seed_menu(mut menu: ContextMenu, choices: &Choices, cx: &App) -> ContextMenu {
    let state = choices.state.read(cx);
    let Some(graph) = state.graph() else {
        return menu;
    };
    let seeds = &graph.manifest.regression.seeds.0;
    let current = state.selected_seed().or(seeds.first().copied());
    menu = menu.header("Seed");
    for seed in seeds.iter().take(LISTED_SEEDS).copied() {
        let this = choices.state.clone();
        let label = match state.seeds().get(&seed).and_then(SeedState::verdict) {
            Some(verdict) if verdict.passed() => format!("{seed}, passed"),
            Some(_) => format!("{seed}, failed"),
            None => seed.to_string(),
        };
        let is_current = current == Some(seed);
        menu = menu.toggleable_entry(label, is_current, IconPosition::Start, None, move |_, cx| {
            this.update(cx, |state, cx| state.set_seed(seed, cx));
        });
    }
    if seeds.len() > LISTED_SEEDS {
        menu = menu.label(format!("and {} more", seeds.len() - LISTED_SEEDS));
    }
    let workspace = choices.workspace.clone();
    menu.separator().entry("Change the Range in ide.toml", None, move |window, cx| {
        open_manifest(&workspace, window, cx);
    })
}

fn engine_menu(mut menu: ContextMenu, choices: &Choices, cx: &App) -> ContextMenu {
    let state = choices.state.read(cx);
    let Some(manifest) = state.graph().map(|graph| &graph.manifest) else {
        return menu;
    };
    menu = menu.header("Simulator");
    let engines = [
        (SimEngine::Verilator, "Verilator: compiled, two states, UVM"),
        (SimEngine::Icarus, "Icarus: interpreted, four states, no UVM"),
    ];
    for (engine, label) in engines {
        let is_current = manifest.sim.engine == engine;
        if manifest.uvm.enabled && engine == SimEngine::Icarus && !is_current {
            menu = menu.item(
                ContextMenuEntry::new(label).toggleable(IconPosition::Start, false).disabled(true),
            );
            continue;
        }
        menu = choices.option(menu, label, is_current, move |editor| {
            editor.set("sim", "engine", engine.to_string());
        });
    }
    menu
}

fn profile_menu(mut menu: ContextMenu, choices: &Choices, cx: &App) -> ContextMenu {
    let state = choices.state.read(cx);
    let Some(manifest) = state.graph().map(|graph| &graph.manifest) else {
        return menu;
    };
    menu = menu.header("Mode");
    let profiles = [
        (Profile::DebugWaves, "Waveform: records every signal"),
        (Profile::Fast, "Fast: optimised, without a waveform"),
    ];
    for (profile, label) in profiles {
        menu = choices.option(menu, label, manifest.sim.profile == profile, move |editor| {
            editor.set("sim", "profile", profile.to_string());
        });
    }
    menu
}
