//! The status bar item. A click on it opens the log.

use crate::dock::ToggleLog;
use eda_panels::StatusItem;
use gpui::{
    Action as _, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Window, div,
};
use workspace::{HideStatusItem, ItemHandle, StatusItemView};

pub struct EdaStatus {
    item: Entity<StatusItem>,
}

impl EdaStatus {
    pub fn new(item: Entity<StatusItem>) -> Self {
        Self { item }
    }
}

impl Render for EdaStatus {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("eda-status-button")
            .cursor_pointer()
            .child(self.item.clone())
            .on_click(|_, window, cx| window.dispatch_action(ToggleLog.boxed_clone(), cx))
    }
}

impl StatusItemView for EdaStatus {
    fn set_active_pane_item(
        &mut self,
        _: Option<&dyn ItemHandle>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
    }

    /// It is only there in projects with an `ide.toml`.
    fn hide_setting(&self, _: &App) -> Option<HideStatusItem> {
        None
    }
}
