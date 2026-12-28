//! Zed's Restricted Mode: no tool runs in a folder before the user trusts it.

use gpui::{App, Context, Entity, Window};
use project::trusted_worktrees::{PathTrust, TrustedWorktrees, TrustedWorktreesEvent};
use project::{Project, WorktreeId};
use std::path::Path;
use workspace::Workspace;

pub fn is_trusted(project: &Entity<Project>, worktree: WorktreeId, cx: &mut App) -> bool {
    let Some(trusted) = TrustedWorktrees::try_get_global(cx) else {
        return true;
    };
    let worktrees = project.read(cx).worktree_store();
    trusted.update(cx, |trusted, cx| trusted.can_trust(&worktrees, worktree, cx))
}

/// Trusts a folder whose whole content the IDE has just written itself.
pub fn trust_own_folder(project: &Entity<Project>, folder: &Path, cx: &mut App) {
    if let Some(trusted) = TrustedWorktrees::try_get_global(cx) {
        let worktrees = project.read(cx).worktree_store();
        let folder = PathTrust::AbsPath(folder.to_path_buf());
        trusted.update(cx, |trusted, cx| {
            trusted.trust(&worktrees, [folder].into_iter().collect(), cx)
        });
    }
}

/// Calls `then` whenever a folder of this workspace becomes trusted.
pub fn on_trusted(
    window: &mut Window,
    cx: &mut Context<Workspace>,
    then: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
) {
    let Some(trusted) = TrustedWorktrees::try_get_global(cx) else {
        return;
    };
    cx.subscribe_in(&trusted, window, move |workspace, _, event, window, cx| {
        if let TrustedWorktreesEvent::Trusted(worktrees, _) = event {
            let own = workspace.project().read(cx).worktree_store().downgrade();
            if *worktrees == own {
                then(workspace, window, cx);
            }
        }
    })
    .detach();
}
