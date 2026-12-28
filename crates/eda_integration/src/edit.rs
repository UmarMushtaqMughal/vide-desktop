//! Changes files of a project through Zed's buffers.
//!
//! An open editor follows, the change can be undone there, and text that has not been saved yet is
//! neither lost nor saved behind the user's back.

use anyhow::Result;
use collections::HashSet;
use gpui::{AsyncApp, Entity};
use project::Project;
use std::path::PathBuf;

/// Gives the text of a file to `edit` and writes what comes back. `None` changes nothing. Returns
/// whether something changed.
pub async fn rewrite(
    project: &Entity<Project>,
    path: PathBuf,
    edit: impl FnOnce(&str) -> Result<Option<String>>,
    cx: &mut AsyncApp,
) -> Result<bool> {
    let buffer = project.update(cx, |project, cx| project.open_local_buffer(path, cx)).await?;
    let has_unsaved_changes = buffer.read_with(cx, |buffer, _| buffer.is_dirty());
    if !has_unsaved_changes {
        // Another program may have written the file a moment ago.
        buffer.update(cx, |buffer, cx| buffer.reload(cx)).await.ok();
    }
    let text = buffer.read_with(cx, |buffer, _| buffer.text());
    let Some(changed) = edit(&text)?.filter(|changed| *changed != text) else {
        return Ok(false);
    };
    let diff = buffer.read_with(cx, |buffer, cx| buffer.diff(changed, cx)).await;
    buffer.update(cx, |buffer, cx| {
        buffer.finalize_last_transaction();
        buffer.apply_diff(diff, cx);
        buffer.finalize_last_transaction();
    });
    if !has_unsaved_changes {
        let buffers: HashSet<_> = [buffer].into_iter().collect();
        project.update(cx, |project, cx| project.save_buffers(buffers, cx)).await?;
    }
    Ok(true)
}
