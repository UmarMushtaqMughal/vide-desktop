//! The list beside the lanes: scopes that open and close, and the signals in them.

use eda_wave::{Hierarchy, ScopeRef, ScopeType, SignalRef, Var, VarRef};
use gpui::SharedString;
use std::collections::{BTreeSet, VecDeque};

/// A filter that matches half the design helps nobody, and building the rows would take long.
const MOST_MATCHES: usize = 500;
/// How many rows to open by itself.
const FIRST_ROWS: usize = 30;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Row {
    Scope { path: String, name: SharedString, depth: usize, open: bool },
    Signal(SignalRow),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct SignalRow {
    /// Hierarchical name without a range.
    pub path: String,
    pub name: SharedString,
    /// `[7:0]` for a vector.
    pub range: SharedString,
    pub id: SignalRef,
    pub depth: usize,
    pub pinned: bool,
}

impl Row {
    pub(super) fn path(&self) -> &str {
        match self {
            Self::Scope { path, .. } => path,
            Self::Signal(signal) => &signal.path,
        }
    }

    pub(super) fn signal(&self) -> Option<&SignalRow> {
        match self {
            Self::Signal(signal) => Some(signal),
            Self::Scope { .. } => None,
        }
    }
}

/// What the user chose to see. Kept as names, so that it survives loading the next waveform.
#[derive(Clone, Debug, Default)]
pub(super) struct Selection {
    pub open: BTreeSet<String>,
    /// Scopes at the top of the waveforms so far. Of an unknown one, the first scopes are opened.
    pub known: BTreeSet<String>,
    pub pinned: Vec<String>,
    pub filter: String,
}

pub(super) fn rows(hierarchy: &Hierarchy, selection: &Selection) -> Vec<Row> {
    let mut rows = Vec::new();
    if !selection.filter.is_empty() {
        let wanted = selection.filter.to_lowercase();
        let matches = hierarchy.all_vars().filter_map(|var| {
            let path = hierarchy[var].full_name(hierarchy);
            let found = path.to_lowercase().contains(&wanted);
            found.then(|| signal(hierarchy, var, path.clone(), path, 0, selection))
        });
        rows.extend(matches.take(MOST_MATCHES));
        return rows;
    }
    for path in &selection.pinned {
        if let Some(var) = find(hierarchy, path) {
            rows.push(signal(hierarchy, var, path.clone(), path.clone(), 0, selection));
        }
    }
    for var in hierarchy.vars() {
        let name = hierarchy[var].name(hierarchy).to_owned();
        rows.push(signal(hierarchy, var, name.clone(), name, 0, selection));
    }
    for scope in hierarchy.scopes() {
        add_scope(hierarchy, scope, "", 0, selection, &mut rows);
    }
    rows
}

fn add_scope(
    hierarchy: &Hierarchy,
    id: ScopeRef,
    parent: &str,
    depth: usize,
    selection: &Selection,
    rows: &mut Vec<Row>,
) {
    let scope = &hierarchy[id];
    let name = scope.name(hierarchy).to_owned();
    let path = join(parent, &name);
    let open = selection.open.contains(&path);
    rows.push(Row::Scope { path: path.clone(), name: name.into(), depth, open });
    if !open {
        return;
    }
    for var in scope.vars(hierarchy) {
        let name = hierarchy[var].name(hierarchy).to_owned();
        rows.push(signal(hierarchy, var, join(&path, &name), name, depth + 1, selection));
    }
    for child in scope.scopes(hierarchy) {
        add_scope(hierarchy, child, &path, depth + 1, selection, rows);
    }
}

fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() { name.to_owned() } else { format!("{parent}.{name}") }
}

fn signal(
    hierarchy: &Hierarchy,
    id: VarRef,
    path: String,
    name: String,
    depth: usize,
    selection: &Selection,
) -> Row {
    let var = &hierarchy[id];
    Row::Signal(SignalRow {
        pinned: selection.pinned.contains(&path),
        path,
        name: name.into(),
        range: range(var, hierarchy).into(),
        id: var.signal_ref(),
        depth,
    })
}

fn range(var: &Var, hierarchy: &Hierarchy) -> String {
    match (var.index(), var.length(hierarchy)) {
        (Some(index), _) if index.width() > 1 => format!("[{}:{}]", index.msb(), index.lsb()),
        (Some(index), _) => format!("[{}]", index.lsb()),
        (None, Some(width)) if width > 1 => format!("[{}:0]", width - 1),
        _ => String::new(),
    }
}

fn find(hierarchy: &Hierarchy, path: &str) -> Option<VarRef> {
    let parts: Vec<&str> = path.split('.').collect();
    let (name, scopes) = parts.split_last()?;
    hierarchy.lookup_var(scopes, *name)
}

/// Scopes to open in a waveform nobody has looked at yet: from the top down, as long as everything
/// still fits on a screen.
pub(super) fn first_scopes(hierarchy: &Hierarchy) -> BTreeSet<String> {
    let mut open = BTreeSet::new();
    let mut rows = hierarchy.scopes().count() + hierarchy.vars().count();
    let mut queue: VecDeque<_> = hierarchy.scopes().map(|scope| (scope, String::new())).collect();
    while let Some((id, parent)) = queue.pop_front() {
        let scope = &hierarchy[id];
        let size = scope.vars(hierarchy).count() + scope.scopes(hierarchy).count();
        // Verilator calls everything a module, and the UVM library adds dozens of these.
        let name = scope.name(hierarchy);
        let is_library = matches!(scope.scope_type(), ScopeType::Package | ScopeType::Class)
            || name.contains("::")
            || name.ends_with("_pkg");
        if size == 0 || is_library || rows + size > FIRST_ROWS {
            continue;
        }
        rows += size;
        let path = join(&parent, name);
        queue.extend(scope.scopes(hierarchy).map(|child| (child, path.clone())));
        open.insert(path);
    }
    open
}
