//! Follows files that are created, renamed, moved or deleted, in the project panel or anywhere
//! else, and keeps `ide.toml` in step.

use crate::edit::rewrite;
use crate::situation::state_for;
use crate::{files, notice};
use anyhow::Result;
use collections::HashMap;
use eda_manifest::{BuildGraph, CACHE_DIR, MANIFEST_NAME};
use eda_project::{Changes, FilelistChange, Sync, is_verilog, synchronize};
use gpui::{AsyncWindowContext, Context, Entity, Task, WeakEntity, Window};
use project::{PathChange, ProjectEntryId, UpdatedEntriesSet, Worktree, WorktreeId};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use util::rel_path::RelPath;
use workspace::Workspace;

/// A rename arrives as a removal and an addition, and a directory as many of them.
const SETTLE: Duration = Duration::from_millis(400);

/// More new files at once were not written by hand. Whoever unpacks an archive is asked.
const MANY: usize = 12;

/// Watches the folder of one project.
pub struct Follower {
    workspace: WeakEntity<Workspace>,
    root: PathBuf,
    worktree: WorktreeId,
    /// What each file was called before the changes, and what it is called now.
    pending: HashMap<ProjectEntryId, Pending>,
    /// A source was saved.
    has_edits: bool,
    /// The project when its files were last complete.
    graph: Option<Arc<BuildGraph>>,
    settling: Option<Task<()>>,
    /// Changes are applied one after the other.
    applying: Option<Task<()>>,
}

#[derive(Default)]
struct Pending {
    before: Option<String>,
    after: Option<String>,
}

impl Follower {
    pub fn new(workspace: WeakEntity<Workspace>, root: PathBuf, worktree: WorktreeId) -> Self {
        Self {
            workspace,
            root,
            worktree,
            pending: HashMap::default(),
            has_edits: false,
            graph: None,
            settling: None,
            applying: None,
        }
    }

    pub fn remember(&mut self, graph: Option<&Arc<BuildGraph>>) {
        if let Some(graph) = graph {
            self.graph = Some(graph.clone());
        }
    }

    /// Notes what happened and acts on it once things have settled.
    pub fn on_change(
        &mut self,
        worktree: &Entity<Worktree>,
        entries: &UpdatedEntriesSet,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let worktree = worktree.read(cx);
        if worktree.id() != self.worktree {
            return;
        }
        // A project can be in a folder that Git ignores as a whole.
        let manifest = RelPath::from_unix_str(MANIFEST_NAME).ok();
        let manifest = manifest.and_then(|path| worktree.entry_for_path(path));
        let is_all_ignored = manifest.is_some_and(|entry| entry.is_ignored);
        let mut is_relevant = false;
        for (path, id, change) in entries.iter() {
            let path = path.as_unix_str();
            if path.split('/').any(|part| part == CACHE_DIR || part == ".git") {
                continue;
            }
            match change {
                PathChange::Removed => {
                    let pending = self.pending.entry(*id).or_default();
                    // Created and deleted again before anybody looked.
                    if pending.after.as_deref() == Some(path) {
                        pending.after = None;
                    } else {
                        pending.before.get_or_insert_with(|| path.to_owned());
                    }
                }
                PathChange::Added | PathChange::AddedOrUpdated => {
                    // What Git ignores was made by a program and is no source of the project.
                    let is_left_out = |entry: &project::Entry| {
                        entry.is_external || (entry.is_ignored && !is_all_ignored)
                    };
                    if worktree.entry_for_id(*id).is_some_and(is_left_out) {
                        continue;
                    }
                    self.pending.entry(*id).or_default().after = Some(path.to_owned());
                }
                // The hierarchy and the language servers follow the content.
                PathChange::Updated if is_verilog(path) => self.has_edits = true,
                PathChange::Updated | PathChange::Loaded => continue,
            }
            is_relevant = true;
        }
        if is_relevant {
            self.settling = Some(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(SETTLE).await;
                this.update_in(cx, |this, window, cx| this.start(window, cx)).ok();
            }));
        }
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_edits = std::mem::take(&mut self.has_edits);
        let changes = self.take_changes();
        if changes.is_empty() {
            if has_edits {
                files::reload(&self.root, cx);
            }
            return;
        }
        let previous = self.applying.take();
        self.applying = Some(cx.spawn_in(window, async move |this, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            let project = this.read_with(cx, |this, cx| {
                let state = state_for(&this.root, cx);
                let present = state.and_then(|state| state.read(cx).graph().cloned());
                let graph = present.or_else(|| this.graph.clone());
                (this.workspace.clone(), this.root.clone(), graph)
            });
            let Ok((workspace, root, Some(graph))) = project else {
                return;
            };
            if let Err(error) = apply(&workspace, &root, graph, changes, cx).await {
                log::error!("ide.toml was not updated: {error:#}");
            }
        }));
    }

    /// The changes as they turned out. Only what is on disk counts.
    fn take_changes(&mut self) -> Changes {
        let mut changes = Changes::default();
        let is_there = |path: &String| self.root.join(path).exists();
        for Pending { before, after } in std::mem::take(&mut self.pending).into_values() {
            let after = after.filter(is_there);
            match (before, after) {
                (Some(before), Some(after)) if before != after => {
                    // A copy that was made and then renamed leaves the first file in place.
                    if is_there(&before) {
                        changes.added.push(after);
                    } else {
                        changes.renamed.push((before, after));
                    }
                }
                (None, Some(after)) => changes.added.push(after),
                (Some(before), None) if !is_there(&before) => changes.removed.push(before),
                _ => {}
            }
        }
        changes.added.sort();
        changes.removed.sort();
        changes.renamed.sort();
        changes
    }
}

async fn apply(
    workspace: &WeakEntity<Workspace>,
    root: &Path,
    graph: Arc<BuildGraph>,
    mut changes: Changes,
    cx: &mut AsyncWindowContext,
) -> Result<()> {
    changes.added.retain(|path| is_verilog(path));
    if was_git(root) {
        // The manifest of the other branch is right as it is.
        cx.update(|_, cx| files::reload(root, cx)).ok();
        return Ok(());
    }
    if changes.added.len() > MANY {
        let added = std::mem::take(&mut changes.added);
        let message = format!("{} new Verilog files are not in ide.toml yet.", added.len());
        let later = Changes { added, ..Changes::default() };
        let (root, graph) = (root.to_path_buf(), graph.clone());
        workspace.update(cx, |workspace, cx| {
            let handle = workspace.weak_handle();
            notice::ask(workspace, message, "Add them", cx, move |window, cx| {
                let (handle, root) = (handle.clone(), root.clone());
                let (graph, later) = (graph.clone(), later.clone());
                window
                    .spawn(cx, async move |cx| {
                        if let Err(error) = write(&handle, &root, graph, later, cx).await {
                            log::error!("ide.toml was not updated: {error:#}");
                        }
                    })
                    .detach();
            });
        })?;
    }
    if !changes.is_empty() {
        write(workspace, root, graph, changes, cx).await?;
    }
    Ok(())
}

/// Updates `ide.toml` right away and proposes changes to filelists.
async fn write(
    workspace: &WeakEntity<Workspace>,
    root: &Path,
    graph: Arc<BuildGraph>,
    changes: Changes,
    cx: &mut AsyncWindowContext,
) -> Result<()> {
    let project = workspace.read_with(cx, |workspace, _| workspace.project().clone())?;
    let read = |path: &Path| std::fs::read_to_string(path).ok();
    let mut filelists = Vec::new();
    let has_changed = rewrite(
        &project,
        root.join(MANIFEST_NAME),
        |text| {
            let sync: Sync = synchronize(text, &graph, &changes, &read)?;
            filelists = sync.filelists;
            Ok(sync.manifest)
        },
        cx,
    )
    .await?;
    // Also when nothing was written: a pattern may cover the new file.
    cx.update(|_, cx| files::reload(root, cx)).ok();
    if has_changed {
        let message = format!("ide.toml follows: {}.", summary(&changes));
        workspace.update(cx, |workspace, cx| notice::show(workspace, message, cx))?;
    }
    if !filelists.is_empty() {
        propose(workspace, root, graph, changes, &filelists, cx)?;
    }
    Ok(())
}

fn summary(changes: &Changes) -> String {
    let name = |path: &String| path.rsplit('/').next().unwrap_or(path).to_owned();
    // A directory says more than the files in it.
    let is_moved_along = |(old, new): &(String, String)| {
        changes.renamed.iter().any(|(directory, target)| {
            let below = |path: &str, directory: &str| {
                path.strip_prefix(directory).filter(|rest| rest.starts_with('/')).map(str::to_owned)
            };
            below(old, directory).is_some_and(|rest| below(new, target) == Some(rest))
        })
    };
    let mut parts = Vec::new();
    let mut part = |what: &str, names: Vec<String>| match &names[..] {
        [] => {}
        [only] => parts.push(format!("{what} {only}")),
        many => parts.push(format!("{what} {} files", many.len())),
    };
    part("added", changes.added.iter().map(name).collect());
    let renamed = changes.renamed.iter().filter(|renamed| !is_moved_along(renamed));
    part("renamed", renamed.map(|(old, new)| format!("{} to {}", name(old), name(new))).collect());
    part("removed", changes.removed.iter().map(name).collect());
    parts.join(", ")
}

/// Filelists are shared with other tools and people, so nothing in them changes unasked.
fn propose(
    workspace: &WeakEntity<Workspace>,
    root: &Path,
    graph: Arc<BuildGraph>,
    changes: Changes,
    filelists: &[FilelistChange],
    cx: &mut AsyncWindowContext,
) -> Result<()> {
    let names: Vec<String> = filelists.iter().map(|list| list.path.key_name(&graph.root)).collect();
    let what: Vec<&str> =
        filelists.iter().flat_map(|list| &list.summary).map(String::as_str).take(4).collect();
    let message = format!("{} is out of date: {}.", names.join(", "), what.join(", "));
    let answer = format!("Update {}", names.join(", "));
    let root = root.to_path_buf();
    workspace.update(cx, |workspace, cx| {
        let handle = workspace.weak_handle();
        notice::ask(workspace, message, answer, cx, move |window, cx| {
            let (handle, root) = (handle.clone(), root.clone());
            let (graph, changes) = (graph.clone(), changes.clone());
            window
                .spawn(cx, async move |cx| {
                    if let Err(error) = update_filelists(&handle, &root, graph, changes, cx).await {
                        log::error!("the filelist was not updated: {error:#}");
                    }
                })
                .detach();
        });
    })?;
    Ok(())
}

async fn update_filelists(
    workspace: &WeakEntity<Workspace>,
    root: &Path,
    graph: Arc<BuildGraph>,
    changes: Changes,
    cx: &mut AsyncWindowContext,
) -> Result<()> {
    let project = workspace.read_with(cx, |workspace, _| workspace.project().clone())?;
    let manifest = std::fs::read_to_string(root.join(MANIFEST_NAME))?;
    let read = |path: &Path| std::fs::read_to_string(path).ok();
    // Worked out again, because the filelist may have changed since the question.
    for list in synchronize(&manifest, &graph, &changes, &read)?.filelists {
        let path = list.path.as_path().to_path_buf();
        rewrite(&project, path, |_| Ok(Some(list.text)), cx).await?;
    }
    cx.update(|_, cx| files::reload(root, cx)).ok();
    Ok(())
}

/// Whether Git has just switched branches, merged or pulled. All of these write to the log of HEAD.
fn was_git(root: &Path) -> bool {
    let mut repositories = root.ancestors().map(|dir| dir.join(".git"));
    let Some(repository) = repositories.find(|path| path.exists()) else {
        return false;
    };
    let is_recent = |path: PathBuf| {
        let modified = std::fs::metadata(path).and_then(|metadata| metadata.modified());
        modified.is_ok_and(|time| {
            SystemTime::now().duration_since(time).is_ok_and(|age| age < Duration::from_secs(3))
        })
    };
    is_recent(repository.join("logs/HEAD")) || is_recent(repository.join("HEAD"))
}
