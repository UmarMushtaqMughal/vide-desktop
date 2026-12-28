//! Commands for the services of Zed Industries. This program has no access to them, so they do not
//! appear in the command palette either.

use client::zed_urls::has_server;
use command_palette_hooks::CommandPaletteFilter;
use gpui::App;
use settings::SettingsStore;
use std::any::TypeId;
use zed_actions::feedback::EmailZed;
use zed_actions::{GetMerch, OpenAccountSettings, OpenStatusPage, OpenTelemetryLog};

pub fn init(cx: &mut App) {
    hide(cx);
    cx.observe_global::<SettingsStore>(hide).detach();
}

fn hide(cx: &mut App) {
    // The user can name a server of their own in the settings.
    if has_server(cx) {
        return;
    }
    CommandPaletteFilter::update_global(cx, |filter, _| {
        for namespace in ["client", "collab", "collab_panel", "channel_modal"] {
            filter.hide_namespace(namespace);
        }
        filter.hide_action_types(&[
            TypeId::of::<EmailZed>(),
            TypeId::of::<GetMerch>(),
            TypeId::of::<OpenAccountSettings>(),
            TypeId::of::<OpenStatusPage>(),
            TypeId::of::<OpenTelemetryLog>(),
        ]);
    });
}
