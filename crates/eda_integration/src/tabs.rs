//! The tabs of the bottom dock. They stay when the dock is closed, so the results of a simulation
//! are always one click away.

use crate::problems::ProblemsPanel;
use crate::slots::{Slot, slots};
use eda_panels::{EdaWorkspaceState, SeedState};
use gpui::{Anchor, Bounds, Entity, EntityId, Role, Subscription, WeakEntity, canvas};
use settings::SettingsStore;
use ui::prelude::*;
use ui::{ButtonLike, Tooltip, right_click_menu};
use workspace::dock::{Dock, DockPosition, PanelSizeState};
use workspace::{ToggleZoom, Workspace};

pub struct DockTabs {
    workspace: WeakEntity<Workspace>,
    dock: Entity<Dock>,
    state: Entity<EdaWorkspaceState>,
    problems: Entity<ProblemsPanel>,
    /// The panel on display, and its height.
    shown: Option<(EntityId, Pixels)>,
    /// Only the tab in front has room for its name.
    is_narrow: bool,
    _subscriptions: [Subscription; 4],
}

/// What all the names, some badges and the buttons at the right end take.
const WIDE: Rems = rems(39.);

/// From left to right. What is not in this list comes after it.
const ORDER: [&str; 7] =
    ["Problems", "Log", "Seeds", "Waveform", "Schematic", "TerminalPanel", "DebugPanel"];

impl DockTabs {
    pub fn new(
        workspace: WeakEntity<Workspace>,
        dock: Entity<Dock>,
        state: Entity<EdaWorkspaceState>,
        problems: Entity<ProblemsPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = [
            cx.observe_in(&dock, window, |this, _, window, cx| this.keep_height(window, cx)),
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&problems, |_, _, cx| cx.notify()),
            cx.observe_global::<SettingsStore>(|_, cx| cx.notify()),
        ];
        Self {
            workspace,
            dock,
            state,
            problems,
            shown: None,
            is_narrow: false,
            _subscriptions: subscriptions,
        }
    }

    /// Learns the width from a frame, for the next one.
    fn measure(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let was_narrow = self.is_narrow;
        let this = cx.weak_entity();
        let look = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            let is_narrow = bounds.size.width < WIDE.to_pixels(window.rem_size());
            if is_narrow != was_narrow {
                window.defer(cx, move |_, cx| {
                    this.update(cx, |this, cx| {
                        this.is_narrow = is_narrow;
                        cx.notify();
                    })
                    .ok();
                });
            }
        };
        canvas(look, |_, (), _, _| {}).absolute().size_full()
    }

    /// Zed gives each panel a height of its own, which would make the tabs jump with every click.
    fn keep_height(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let dock = self.dock.read(cx);
        let Some(panel) = dock.visible_panel().cloned() else {
            return;
        };
        let id = panel.panel_id();
        let stored = dock.active_panel_size().and_then(|state| state.size);
        let height = stored.unwrap_or_else(|| panel.default_size(window, cx));
        match self.shown {
            Some((before, wanted)) if before != id && wanted != height => {
                self.shown = Some((id, wanted));
                let size = PanelSizeState { size: Some(wanted), flex: None };
                self.dock.update(cx, |dock, cx| {
                    dock.set_panel_size_state(panel.as_ref(), size, cx);
                });
            }
            _ => self.shown = Some((id, height)),
        }
    }

    /// What is worth a look, and how urgent it is.
    fn badge(&self, slot: &Slot, cx: &App) -> Option<(SharedString, Color)> {
        match slot.name {
            "Problems" => match self.problems.read(cx).counts() {
                (0, 0) => None,
                (0, warnings) => Some((warnings.to_string().into(), Color::Warning)),
                (errors, _) => Some((errors.to_string().into(), Color::Error)),
            },
            "Seeds" => {
                let is_failed =
                    |seed: &&SeedState| seed.verdict().is_some_and(|verdict| !verdict.passed());
                let seeds = self.state.read(cx).seeds();
                let failed = seeds.values().filter(is_failed).count();
                (failed > 0).then(|| (format!("{failed} failed").into(), Color::Error))
            }
            _ => slot.badge.clone().map(|badge| (badge, Color::Muted)),
        }
    }

    fn render_tab(&self, slot: &Slot, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let color = if slot.is_shown { Color::Default } else { Color::Muted };
        let colors = cx.theme().colors();
        let line = if slot.is_shown { colors.text_accent } else { gpui::transparent_black() };
        let badge = self.badge(slot, cx);
        let button = ButtonLike::new(slot.name)
            .toggle_state(slot.is_shown)
            .tab_index(0_isize)
            .aria_label(slot.label.clone())
            .child(slot.icon.clone().size(IconSize::Small).color(color))
            .map(|button| {
                if self.is_narrow && !slot.is_shown {
                    button.tooltip(Tooltip::text(slot.label.clone()))
                } else {
                    button.child(Label::new(slot.label.clone()).size(LabelSize::Small).color(color))
                }
            })
            .when_some(badge, |button, (text, color)| {
                button.child(Label::new(text).size(LabelSize::XSmall).color(color))
            })
            .on_click(slot.on_click(window, cx));
        right_click_menu((slot.name, 1_usize))
            .menu(slot.menu())
            .anchor(Anchor::BottomLeft)
            .attach(Anchor::TopLeft)
            .trigger(move |_, _, _| v_flex().child(button).child(div().w_full().h_0p5().bg(line)))
    }

    fn render_controls(&self, is_open: bool, cx: &App) -> impl IntoElement + use<> {
        let focus =
            self.dock.read(cx).active_panel().map(|panel| panel.activation_focus_handle(cx));
        let toggle = self.workspace.clone();
        h_flex()
            .gap_0p5()
            .when(is_open, |this| {
                this.child(
                    IconButton::new("maximize", IconName::Maximize)
                        .icon_size(IconSize::Small)
                        .tooltip(Tooltip::for_action_title("Maximize", &ToggleZoom))
                        .on_click(move |_, window, cx| {
                            if let Some(focus) = &focus {
                                window.focus(focus, cx);
                                focus.dispatch_action(&ToggleZoom, window, cx);
                            }
                        }),
                )
            })
            .child(
                IconButton::new(
                    "open",
                    if is_open { IconName::ChevronDown } else { IconName::ChevronUp },
                )
                .icon_size(IconSize::Small)
                .tooltip(Tooltip::for_action_title(
                    if is_open { "Close Panel" } else { "Open Panel" },
                    &workspace::ToggleBottomDock,
                ))
                .on_click(move |_, window, cx| {
                    toggle
                        .update(cx, |workspace, cx| {
                            workspace.toggle_dock(DockPosition::Bottom, window, cx);
                        })
                        .ok();
                }),
            )
    }
}

impl Render for DockTabs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_open = self.dock.read(cx).is_open();
        let mut slots = slots(&self.dock, window, cx);
        let place = |name: &str| ORDER.iter().position(|known| *known == name);
        slots.sort_by_key(|slot| place(slot.name).unwrap_or(ORDER.len()));
        let tabs: Vec<AnyElement> =
            slots.iter().map(|slot| self.render_tab(slot, window, cx).into_any_element()).collect();
        let colors = cx.theme().colors();
        h_flex()
            .id("dock-tabs")
            .role(Role::Toolbar)
            .aria_label("Results")
            .tab_group()
            .relative()
            .flex_none()
            .w_full()
            .h(rems_from_px(30_f32))
            .px_1()
            .justify_between()
            .bg(colors.tab_bar_background)
            .when(is_open, |this| this.border_b_1().border_color(colors.border_variant))
            .child(self.measure(cx))
            .child(h_flex().id("tabs").min_w_0().overflow_x_scroll().gap_0p5().children(tabs))
            .child(self.render_controls(is_open, cx))
    }
}
