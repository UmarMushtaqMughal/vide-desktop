//! Keeps `ide.toml` up to date with the files on disk.

use crate::edit::{
    EditError, ManifestEditor, add_to_filelist, change_in_filelist, directory, file_name,
    filelist_entry, relative_path,
};
use eda_core::CanonPath;
use eda_manifest::{BuildGraph, Listing};
use std::collections::BTreeMap;
use std::path::Path;

/// Files and directories that came, went or moved. Paths are relative to the workspace and have
/// forward slashes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub renamed: Vec<(String, String)>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.renamed.is_empty()
    }
}

/// What has to be written for the project to have the files that are on disk.
#[derive(Debug, Default)]
pub struct Sync {
    /// New content of `ide.toml`, if it changes.
    pub manifest: Option<String>,
    /// Filelists may belong to other tools as well, so somebody has to be asked first.
    pub filelists: Vec<FilelistChange>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilelistChange {
    pub path: CanonPath,
    /// New content.
    pub text: String,
    /// What changes, for the question: `add rtl/new.sv`.
    pub summary: Vec<String>,
}

enum FileKind {
    Source,
    Header,
}

fn kind_of(path: &str) -> Option<FileKind> {
    let (_, extension) = file_name(path).rsplit_once('.')?;
    match extension.to_ascii_lowercase().as_str() {
        "sv" | "v" => Some(FileKind::Source),
        "svh" | "vh" => Some(FileKind::Header),
        _ => None,
    }
}

/// Whether a file matters for the project by its name.
pub fn is_verilog(path: &str) -> bool {
    kind_of(path).is_some()
}

/// Works out the changes. `manifest` is the present text of `ide.toml`, `graph` the project before
/// the changes, and `read` gives the content of filelists.
pub fn synchronize(
    manifest: &str,
    graph: &BuildGraph,
    changes: &Changes,
    read: &dyn Fn(&Path) -> Option<String>,
) -> Result<Sync, EditError> {
    let mut work = Work {
        editor: ManifestEditor::parse(manifest)?,
        graph,
        read,
        listed: graph
            .listings
            .iter()
            .map(|(path, listing)| (path.key_name(&graph.root), (path, listing)))
            .collect(),
        edits: BTreeMap::new(),
    };
    for path in &changes.removed {
        work.remove(path);
    }
    for (old, new) in &changes.renamed {
        work.rename(old, new);
    }
    for path in &changes.added {
        work.add(path);
    }

    let filelists = work.filelists();
    let text = work.editor.finish();
    Ok(Sync { manifest: (text != manifest).then_some(text), filelists })
}

enum Edit {
    /// Replaces the text of an entry, or removes it.
    Change { old: String, new: Option<String> },
    /// Adds an entry below the line.
    Add { entry: String },
}

struct Work<'a> {
    editor: ManifestEditor,
    graph: &'a BuildGraph,
    read: &'a dyn Fn(&Path) -> Option<String>,
    /// The sources by their path in the workspace.
    listed: BTreeMap<String, (&'a CanonPath, &'a Listing)>,
    /// By filelist: the line, the edit and what it does.
    edits: BTreeMap<CanonPath, Vec<(u32, Edit, String)>>,
}

impl<'a> Work<'a> {
    /// The sources that are `path` or in it.
    fn sources_in(&self, path: &str) -> Vec<String> {
        let is_in = |source: &&String| {
            source.strip_prefix(path).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        self.listed.keys().filter(is_in).cloned().collect()
    }

    fn remove(&mut self, path: &str) {
        for source in self.sources_in(path) {
            let (_, listing) = self.listed[&source];
            match listing.line {
                Some(line) => {
                    let edit = Edit::Change { old: listing.text.clone(), new: None };
                    let edits = self.edits.entry(listing.file.clone()).or_default();
                    edits.push((line, edit, format!("remove {source}")));
                }
                None => _ = self.editor.remove_file(&source),
            }
        }
        // A header leaves its directory behind, a directory takes its headers along.
        self.editor.remove_include_dir(path);
    }

    fn rename(&mut self, old: &str, new: &str) {
        let sources = self.sources_in(old);
        let was_a_file = sources.iter().any(|source| source == old);
        if was_a_file && !matches!(kind_of(new), Some(FileKind::Source)) {
            // `alu.sv` became `alu.sv.old`.
            self.remove(old);
            return self.add(new);
        }
        if sources.is_empty() && kind_of(new).is_some() {
            // `notes.txt` became a source, or this is a header.
            self.editor.rename(old, new);
            return self.add(new);
        }
        for source in &sources {
            let (path, listing) = self.listed[source];
            let Some(line) = listing.line else {
                continue;
            };
            let moved = format!("{new}{}", &source[old.len()..]);
            let target = self.graph.root.as_path().join(&moved);
            let entry = filelist_entry((&listing.text, path.as_path()), &listing.base, &target);
            let edit = Edit::Change { old: listing.text.clone(), new: Some(entry) };
            let summary = format!("rename {source} to {moved}");
            self.edits.entry(listing.file.clone()).or_default().push((line, edit, summary));
        }
        self.editor.rename(old, new);
        // It may have left the directory a pattern stands for.
        for source in &sources {
            let (_, listing) = self.listed[source];
            let moved = format!("{new}{}", &source[old.len()..]);
            if listing.line.is_none() {
                self.editor.add_file(&moved);
            }
        }
    }

    fn add(&mut self, path: &str) {
        let Some(kind) = kind_of(path) else {
            return;
        };
        let name = file_name(path);
        let is_awaited =
            self.graph.missing_includes.iter().any(|missing| file_name(missing) == name);
        if matches!(kind, FileKind::Header) || is_awaited {
            return self.add_header(path);
        }
        if self.listed.contains_key(path) || self.editor.names(path) || self.editor.covers(path) {
            return;
        }
        match self.nearest_in_filelist(path) {
            Some((neighbour, listing)) => {
                let target = self.graph.root.as_path().join(path);
                let entry =
                    filelist_entry((&listing.text, neighbour.as_path()), &listing.base, &target);
                self.add_to(listing, entry, path);
            }
            None => self.editor.add_file(path),
        }
    }

    /// Makes sure that the directory of a header is searched.
    fn add_header(&mut self, path: &str) {
        let directory = match directory(path) {
            "" => ".",
            directory => directory,
        };
        let absolute = self.graph.root.as_path().join(directory);
        let is_searched = CanonPath::new(&absolute)
            .is_ok_and(|directory| self.graph.incdirs.contains(&directory));
        if is_searched {
            return;
        }
        match self.nearest_in_filelist(path) {
            Some((_, listing)) => {
                let entry = format!("+incdir+{}", relative_path(&listing.base, &absolute));
                self.add_to(listing, entry, directory);
            }
            None => _ = self.editor.add_include_dir(directory),
        }
    }

    fn add_to(&mut self, listing: &Listing, entry: String, what: &str) {
        let summary = format!("add {what}");
        let edits = self.edits.entry(listing.file.clone()).or_default();
        if !edits.iter().any(|(_, _, present)| *present == summary) {
            edits.push((listing.line.unwrap_or(0), Edit::Add { entry }, summary));
        }
    }

    /// The source closest to a new file, if that one comes from a filelist rather than from
    /// `ide.toml`.
    fn nearest_in_filelist(&self, path: &str) -> Option<(&'a CanonPath, &'a Listing)> {
        let closeness = |source: &str| {
            let pairs = directory(source).split('/').zip(directory(path).split('/'));
            pairs.take_while(|(a, b)| a == b && !a.is_empty()).count()
        };
        // `ide.toml` wins a tie, since it may be changed without asking.
        let nearest = self.listed.iter().max_by_key(|(source, (_, listing))| {
            (closeness(source), listing.line.is_none(), listing.line)
        });
        let (_, (path, listing)) = nearest?;
        listing.line.is_some().then_some((*path, *listing))
    }

    fn filelists(&mut self) -> Vec<FilelistChange> {
        let mut changes = Vec::new();
        for (path, mut edits) in std::mem::take(&mut self.edits) {
            let Some(mut text) = (self.read)(path.as_path()) else {
                continue;
            };
            // From the end, so that line numbers stay valid.
            edits.sort_by_key(|(line, ..)| std::cmp::Reverse(*line));
            let mut summary = Vec::new();
            for (line, edit, what) in edits {
                let changed = match edit {
                    Edit::Change { old, new } => {
                        change_in_filelist(&text, line, &old, new.as_deref())
                    }
                    Edit::Add { entry } => Some(add_to_filelist(&text, Some(line), &entry)),
                };
                if let Some(changed) = changed {
                    text = changed;
                    summary.push(what);
                }
            }
            summary.reverse();
            if !summary.is_empty() {
                changes.push(FilelistChange { path, text, summary });
            }
        }
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eda_manifest::FactsCache;

    struct Project {
        directory: tempfile::TempDir,
        graph: BuildGraph,
        manifest: String,
    }

    impl Project {
        fn new(files: &[(&str, &str)]) -> Self {
            let directory = tempfile::tempdir().unwrap();
            for (path, text) in files {
                let path = directory.path().join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            let path = directory.path().join("ide.toml");
            let manifest = std::fs::read_to_string(&path).unwrap();
            let graph = BuildGraph::resolve(&path, None, &FactsCache::default()).unwrap();
            Self { directory, graph, manifest }
        }

        fn create(&self, path: &str, text: &str) {
            let path = self.directory.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn sync(&self, changes: &Changes) -> Sync {
            let read = |path: &Path| std::fs::read_to_string(path).ok();
            synchronize(&self.manifest, &self.graph, changes, &read).unwrap()
        }
    }

    fn added(paths: &[&str]) -> Changes {
        Changes { added: paths.iter().map(ToString::to_string).collect(), ..Changes::default() }
    }

    fn renamed(old: &str, new: &str) -> Changes {
        Changes { renamed: vec![(old.into(), new.into())], ..Changes::default() }
    }

    fn removed(path: &str) -> Changes {
        Changes { removed: vec![path.into()], ..Changes::default() }
    }

    const DIRECT: &[(&str, &str)] = &[
        (
            "ide.toml",
            "[project]\nname = \"x\"\ntop = \"tb\"\n\n[sources]\nfiles = [\n  \"rtl/a.sv\",  # first\n  \
             \"tb/tb.sv\",\n]\ninclude_dirs = [\"tb\"]\n",
        ),
        ("rtl/a.sv", "module a; endmodule"),
        ("tb/tb.sv", "`include \"tb.svh\"\n`include \"late.sv\"\nmodule tb; a u(); endmodule"),
        ("tb/tb.svh", ""),
    ];

    #[test]
    fn a_project_with_its_own_list_follows_the_files() {
        let project = Project::new(DIRECT);
        let text = |changes: &Changes| project.sync(changes).manifest;
        project.create("rtl/b.sv", "module b; endmodule");
        assert_eq!(
            text(&added(&["rtl/b.sv"])).unwrap(),
            project.manifest.replace("# first\n", "# first\n  \"rtl/b.sv\",\n")
        );
        assert_eq!(
            text(&renamed("rtl/a.sv", "rtl/z.sv")).unwrap(),
            project.manifest.replace("rtl/a.sv", "rtl/z.sv")
        );
        assert_eq!(
            text(&renamed("rtl", "src")).unwrap(),
            project.manifest.replace("rtl/a.sv", "src/a.sv")
        );
        assert_eq!(
            text(&removed("rtl")).unwrap(),
            project.manifest.replace("  \"rtl/a.sv\",  # first\n", "")
        );
        let without_tb = text(&removed("tb")).unwrap();
        assert!(!without_tb.contains("tb/tb.sv") && without_tb.contains("include_dirs = []"));
        assert_eq!(
            text(&renamed("rtl/a.sv", "rtl/a.sv.old")).unwrap(),
            project.manifest.replace("  \"rtl/a.sv\",  # first\n", "")
        );
    }

    #[test]
    fn headers_and_awaited_includes_add_a_directory_and_no_source() {
        let project = Project::new(DIRECT);
        project.create("inc/defs.svh", "");
        let text = project.sync(&added(&["inc/defs.svh"])).manifest.unwrap();
        assert_eq!(text, project.manifest.replace("[\"tb\"]", "[\"tb\", \"inc\"]"));
        project.create("tb/more.svh", "");
        assert_eq!(project.sync(&added(&["tb/more.svh", "notes.txt"])).manifest, None);
        // tb.sv already includes it.
        project.create("tb/late.sv", "");
        assert_eq!(project.sync(&added(&["tb/late.sv"])).manifest, None);
    }

    #[test]
    fn filelists_are_only_proposed() {
        let project = Project::new(&[
            (
                "ide.toml",
                "[project]\nname = \"x\"\ntop = \"tb\"\n[sources]\nfiles = [\"-F sim/all.f\"]\n",
            ),
            ("sim/all.f", "// all\n+incdir+../inc\n../rtl/a.sv\n../rtl/b.sv // two\n../tb/tb.sv\n"),
            ("inc/x.svh", ""),
            ("rtl/a.sv", "module a; endmodule"),
            ("rtl/b.sv", "module b; endmodule"),
            ("tb/tb.sv", "module tb; endmodule"),
        ]);
        project.create("rtl/c.sv", "module c; endmodule");
        let sync = project.sync(&Changes {
            added: vec!["rtl/c.sv".into(), "tb/if/bus.svh".into()],
            removed: vec!["rtl/a.sv".into()],
            renamed: vec![("rtl/b.sv".into(), "rtl/deep/b2.sv".into())],
        });
        assert_eq!(sync.manifest, None);
        let [change] = &sync.filelists[..] else {
            panic!("{sync:?}");
        };
        assert_eq!(
            change.text,
            "// all\n+incdir+../inc\n../rtl/deep/b2.sv // two\n../rtl/c.sv\n../tb/tb.sv\n+incdir+../tb/if\n"
        );
        assert_eq!(
            change.summary,
            ["remove rtl/a.sv", "add rtl/c.sv", "rename rtl/b.sv to rtl/deep/b2.sv", "add tb/if",]
        );
    }
}
