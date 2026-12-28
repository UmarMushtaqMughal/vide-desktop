//! Short messages in the corner of the window.

use anyhow::Result;
use gpui::{App, Context, Task, Window};
use std::borrow::Cow;
use workspace::notifications::NotificationId;
use workspace::{Toast, Workspace};

struct EdaNotice;

/// Something that happened. Goes away by itself.
pub fn show(
    workspace: &mut Workspace,
    message: impl Into<Cow<'static, str>>,
    cx: &mut Context<Workspace>,
) {
    let id = NotificationId::unique::<EdaNotice>();
    workspace.show_toast(Toast::new(id, message).autohide(), cx);
}

/// A question that does not stop anybody from working. It stays until it is answered or closed.
pub fn ask(
    workspace: &mut Workspace,
    message: impl Into<Cow<'static, str>>,
    answer: impl Into<Cow<'static, str>>,
    cx: &mut Context<Workspace>,
    on_answer: impl Fn(&mut Window, &mut App) + 'static,
) {
    let id = NotificationId::unique::<EdaNotice>();
    workspace.show_toast(Toast::new(id, message).on_click(answer, on_answer), cx);
}

/// Shows why something the user asked for did not happen.
pub fn on_error(task: Task<Result<()>>, window: &mut Window, cx: &mut Context<Workspace>) {
    cx.spawn_in(window, async move |workspace, cx| {
        if let Err(error) = task.await {
            log::error!("{error:#}");
            let id = NotificationId::unique::<EdaNotice>();
            let toast = Toast::new(id, format!("{error:#}"));
            workspace.update(cx, |workspace, cx| workspace.show_toast(toast, cx)).ok();
        }
    })
    .detach();
}
