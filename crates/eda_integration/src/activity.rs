//! The bar at the left edge: every view of the side docks, by name.

use crate::situation::dispatch;
use crate::slots::{Slot, slots};
use gpui::{Action, Anchor, Entity, Role, Subscription, WeakEntity};
use settings::SettingsStore;
use ui::prelude::*;
use ui::{ButtonLike, ContextMenu, CountBadge, PopoverMenu, Tooltip, right_click_menu};
use workspace::dock::Dock;
use workspace::{DeploySearch, Workspace};
use zed_actions::{Extensions, OpenKeymap, OpenSettings, command_palette};

pub struct ActivityBar {
    workspace: WeakEntity<Workspace>,
    /// Left and right.
    docks: [Entity<Dock>; 2],
    _subscriptions: [Subscription; 3],
}

impl ActivityBar {
    pub fn new(
        workspace: WeakEntity<Workspace>,
        docks: [Entity<Dock>; 2],
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = [
            cx.observe(&docks[0], |_, _, cx| cx.notify()),
            cx.observe(&docks[1], |_, _, cx| cx.notify()),
            cx.observe_global::<SettingsStore>(|_, cx| cx.notify()),
        ];
        Self { workspace, docks, _subscriptions: subscriptions }
    }
}

/// From top to bottom. What is not in this list comes after it.
const ORDER: [&str; 6] =
    ["Project Panel", "Design", "GitPanel", "Outline Panel", "AgentPanel", "CollabPanel"];

/// The search has no panel. It stands after this one.
const BEFORE_SEARCH: &str = "Design";

fn place(name: &str) -> usize {
    ORDER.iter().position(|known| *known == name).unwrap_or(ORDER.len())
}

/// An icon with its name below.
fn button(
    id: impl Into<ElementId>,
    icon: Icon,
    label: &SharedString,
    is_shown: bool,
) -> ButtonLike {
    let color = if is_shown { Color::Default } else { Color::Muted };
    ButtonLike::new(id)
        .width(rems_from_px(58_f32))
        .height(rems_from_px(46_f32).into())
        .toggle_state(is_shown)
        .tab_index(0_isize)
        .aria_label(label.clone())
        .child(
            v_flex()
                .w_full()
                .items_center()
                .gap_0p5()
                .child(icon.size(IconSize::Medium).color(color))
                .child(
                    Label::new(label.clone()).size(LabelSize::XSmall).color(color).single_line(),
                ),
        )
}

impl ActivityBar {
    fn render_slot(slot: &Slot, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let count = slot.badge.as_ref().and_then(|badge| badge.parse::<usize>().ok());
        let accent = cx.theme().colors().text_accent;
        let button = button(slot.name, slot.icon.clone(), &slot.label, slot.is_shown)
            .on_click(slot.on_click(window, cx));
        right_click_menu((slot.name, 1_usize))
            .menu(slot.menu())
            .anchor(Anchor::TopLeft)
            .attach(Anchor::TopRight)
            .trigger({
                let is_shown = slot.is_shown;
                move |_, _, _| {
                    div()
                        .relative()
                        .child(button)
                        .when(is_shown, |this| {
                            this.child(
                                div().absolute().left_0().top_1().bottom_1().w_0p5().bg(accent),
                            )
                        })
                        .when_some(count.filter(|count| *count > 0), |this, count| {
                            this.child(
                                div().absolute().top_0().right_1().child(CountBadge::new(count)),
                            )
                        })
                }
            })
    }

    fn render_search(&self) -> impl IntoElement + use<> {
        let workspace = self.workspace.clone();
        button("search", Icon::new(IconName::MagnifyingGlass), &"Search".into(), false)
            .tooltip(Tooltip::for_action_title("Search in all files", &DeploySearch::default()))
            .on_click(move |_, window, cx| {
                dispatch(&workspace, DeploySearch::default().boxed_clone(), window, cx);
            })
    }

    fn render_settings(&self) -> impl IntoElement + use<> {
        PopoverMenu::new("settings-menu")
            .anchor(Anchor::BottomLeft)
            .attach(Anchor::BottomRight)
            .trigger(button("settings", Icon::new(IconName::Settings), &"Settings".into(), false))
            .menu(|window, cx| {
                Some(ContextMenu::build(window, cx, |menu, _, _| {
                    menu.action("Settings", OpenSettings.boxed_clone())
                        .action("Keyboard Shortcuts", OpenKeymap.boxed_clone())
                        .action(
                            "Color Theme…",
                            zed_actions::theme_selector::Toggle::default().boxed_clone(),
                        )
                        .action("Extensions", Extensions::default().boxed_clone())
                        .separator()
                        .action("All Commands…", command_palette::Toggle.boxed_clone())
                }))
            })
    }
}

impl Render for ActivityBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut slots: Vec<Slot> =
            self.docks.iter().flat_map(|dock| slots(dock, window, cx)).collect();
        slots.sort_by_key(|slot| place(slot.name));
        let (before, after) =
            slots.split_at(slots.partition_point(|slot| place(slot.name) <= place(BEFORE_SEARCH)));
        let render = |slots: &[Slot]| -> Vec<AnyElement> {
            slots
                .iter()
                .map(|slot| Self::render_slot(slot, window, cx).into_any_element())
                .collect()
        };
        let (before, after) = (render(before), render(after));
        let colors = cx.theme().colors();
        v_flex()
            .id("activity-bar")
            .role(Role::Toolbar)
            .aria_label("Views")
            .tab_group()
            .flex_none()
            .h_full()
            .py_1()
            .items_center()
            .justify_between()
            .border_t_1()
            .border_b_1()
            .border_r_1()
            .border_color(colors.border)
            .bg(colors.title_bar_background)
            .child(
                v_flex()
                    .id("views")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap_0p5()
                    .children(before)
                    .child(self.render_search())
                    .children(after),
            )
            .child(self.render_settings())
    }
}
