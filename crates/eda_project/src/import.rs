//! Makes an `ide.toml` for a folder of existing sources. No other file is changed.

use crate::edit::directory;
use crate::syntax::{FileSyntax, Unit, UnitKind};
use eda_core::{CanonPath, Severity};
use eda_manifest::{Filelist, MANIFEST_NAME};
use rayon::prelude::*;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{} already is a project", .0.display())]
    AlreadyAProject(PathBuf),
    #[error("there are no Verilog or SystemVerilog files in {}", .0.display())]
    NothingFound(PathBuf),
    #[error("cannot write {}: {error}", path.display())]
    Io { path: PathBuf, error: io::Error },
}

/// A project found in a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    pub root: PathBuf,
    /// The content of `ide.toml`.
    pub manifest: String,
    pub top: Option<String>,
    /// Number of files that are compiled.
    pub sources: usize,
    pub filelists: Vec<String>,
    /// What somebody should look at.
    pub notes: Vec<String>,
}

/// Directories that simulators and synthesis tools fill, and copies nobody compiles.
const SKIPPED: &[&str] = &[
    "obj_dir",
    "work",
    "xsim.dir",
    "csrc",
    "simv.daidir",
    "INCA_libs",
    "xcelium.d",
    "node_modules",
    "target",
    "__pycache__",
];

/// Generated netlists can have hundreds of megabytes. Reading their names is not worth it.
const LARGEST: u64 = 8 * 1024 * 1024;

struct Found {
    path: String,
    is_header: bool,
    syntax: FileSyntax,
}

impl Import {
    /// Looks through a folder. Files that Git ignores are left out.
    pub fn scan(root: &Path) -> Result<Self, ImportError> {
        if root.join(MANIFEST_NAME).exists() {
            return Err(ImportError::AlreadyAProject(root.to_path_buf()));
        }
        let failed = |error| ImportError::Io { path: root.to_path_buf(), error };
        let canon = CanonPath::new(root).map_err(failed)?;
        let (paths, lists) = files_in(&canon);
        let files: Vec<Found> =
            paths.into_par_iter().filter_map(|path| read(&canon, path)).collect();
        if files.is_empty() {
            return Err(ImportError::NothingFound(root.to_path_buf()));
        }
        let mut scan = Scan { notes: Vec::new(), files };
        scan.leave_out_uvm();
        let chosen = scan.usable_filelists(&canon, &lists);
        let mut import = scan.describe(&canon, chosen);
        import.root = root.to_path_buf();
        Ok(import)
    }

    /// Writes `ide.toml`, unless one has appeared in the meantime.
    pub fn write(&self) -> Result<PathBuf, ImportError> {
        let path = self.root.join(MANIFEST_NAME);
        let write = || -> io::Result<()> {
            let mut file = tempfile::NamedTempFile::new_in(&self.root)?;
            file.write_all(self.manifest.as_bytes())?;
            file.persist_noclobber(&path)?;
            Ok(())
        };
        match write() {
            Ok(()) => Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                Err(ImportError::AlreadyAProject(self.root.clone()))
            }
            Err(error) => Err(ImportError::Io { path, error }),
        }
    }
}

/// Verilog files and filelists, relative to the root.
fn files_in(root: &CanonPath) -> (Vec<String>, Vec<String>) {
    let is_skipped = |entry: &ignore::DirEntry| {
        entry.depth() > 0
            && entry.file_type().is_some_and(|kind| kind.is_dir())
            && SKIPPED.iter().any(|name| entry.file_name() == *name)
    };
    let walk = ignore::WalkBuilder::new(root.as_path())
        .require_git(false)
        .filter_entry(move |entry| !is_skipped(entry))
        .build();
    let (mut sources, mut lists) = (Vec::new(), Vec::new());
    for entry in walk.flatten().filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
    {
        let Ok(path) = entry.path().strip_prefix(root.as_path()) else {
            continue;
        };
        let path = eda_core::to_tool_string(path);
        match path.rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase()).as_deref()
        {
            Some("sv" | "v" | "svh" | "vh") => sources.push(path),
            Some("f") => lists.push(path),
            _ => {}
        }
    }
    sources.sort();
    lists.sort();
    (sources, lists)
}

fn read(root: &CanonPath, path: String) -> Option<Found> {
    let file = root.as_path().join(&path);
    let syntax = if std::fs::metadata(&file).ok()?.len() > LARGEST {
        FileSyntax::default()
    } else {
        FileSyntax::parse(&String::from_utf8_lossy(&std::fs::read(&file).ok()?))
    };
    let is_header = path.to_ascii_lowercase().ends_with('h');
    Some(Found { path, is_header, syntax })
}

/// Smaller is more likely to belong to the design.
fn directory_rank(path: &str) -> u8 {
    let rank = |name: &str| match name.to_ascii_lowercase().as_str() {
        "rtl" | "src" | "hdl" | "design" => 0,
        "tb" | "test" | "tests" | "testbench" | "bench" | "sim" | "verif" | "dv" | "uvm" => 2,
        "old" | "backup" | "bak" | "attic" | "deprecated" | "obsolete" | "docs" | "doc"
        | "examples" | "example" | "syn" | "synth" | "netlist" | "gates" | "gls" | "formal"
        | "scripts" => 3,
        _ => 1,
    };
    directory(path).split('/').map(rank).filter(|rank| *rank != 1).max().unwrap_or(1)
}

fn is_testbench(file: &Found) -> bool {
    let drives_itself = |unit: &Unit| match unit.kind {
        UnitKind::Module => unit.ports.is_empty() && !unit.instances.is_empty(),
        UnitKind::Program | UnitKind::Class => true,
        _ => false,
    };
    directory_rank(&file.path) == 2 || file.syntax.units.iter().any(drives_itself)
}

/// Libraries often have a small filelist for each module. The filelist of a project names at least
/// half of the sources in the directories it refers to.
fn covers_its_directories(list: &Filelist, root: &CanonPath, files: &[Found]) -> bool {
    let named: Vec<String> = list.sources.iter().map(|source| source.key_name(root)).collect();
    let directories: HashSet<&str> = named.iter().map(|path| directory(path)).collect();
    let is_there = |file: &&Found| !file.is_header && directories.contains(directory(&file.path));
    2 * named.len() >= files.iter().filter(is_there).count()
}

struct Scan {
    files: Vec<Found>,
    notes: Vec<String>,
}

impl Scan {
    /// The toolchain brings UVM. A second copy would define everything twice.
    fn leave_out_uvm(&mut self) {
        let is_uvm = |file: &&Found| {
            file.syntax
                .units
                .iter()
                .any(|unit| unit.kind == UnitKind::Package && unit.name == "uvm_pkg")
        };
        let homes: BTreeSet<String> =
            self.files.iter().filter(is_uvm).map(|file| directory(&file.path).to_owned()).collect();
        for home in homes {
            let prefix = if home.is_empty() { String::new() } else { format!("{home}/") };
            self.files.retain(|file| !file.path.starts_with(&prefix));
            self.notes.push(format!("the copy of UVM in {home} is not used, the bundled one is"));
        }
    }

    /// Filelists that work, largest first, each with files the others do not have.
    fn usable_filelists(&mut self, root: &CanonPath, lists: &[String]) -> Vec<(String, Filelist)> {
        let mut usable: Vec<(String, Filelist)> = Vec::new();
        let mut partial: Vec<&str> = Vec::new();
        for list in lists {
            let Ok(path) = CanonPath::new(root.as_path().join(list)) else {
                continue;
            };
            let errors = |content: &Filelist| {
                content.diagnostics.iter().filter(|d| d.severity == Severity::Error).count()
            };
            let from_root = Filelist::read(root, &path, false);
            let from_itself = Filelist::read(root, &path, true);
            let is_relative = errors(&from_itself) < errors(&from_root);
            let content = if is_relative { from_itself } else { from_root };
            let is_verilog = |source: &CanonPath| crate::is_verilog(&source.to_tool());
            let is_partial = !covers_its_directories(&content, root, &self.files);
            if errors(&content) > 0 {
                let problem = content.diagnostics.iter().find(|d| d.severity == Severity::Error);
                let problem = problem.map_or("", |problem| problem.message.as_str());
                self.notes.push(format!("{list} was left out: {problem}"));
            } else if content.sources.is_empty() || !content.sources.iter().all(is_verilog) {
                // Fortran, or a list of options.
            } else if is_partial {
                partial.push(list.as_str());
            } else {
                let option = if is_relative { "-F" } else { "-f" };
                usable.push((format!("{option} {list}"), content));
            }
        }
        if let [first, others @ ..] = &partial[..] {
            let (more, verb) = match others.len() {
                0 => (String::new(), "names"),
                1 => (" and another filelist".into(), "name"),
                count => (format!(" and {count} other filelists"), "name"),
            };
            let note = format!("{first}{more} {verb} only parts of the design and are not used");
            self.notes.push(if others.is_empty() { note.replace(" are ", " is ") } else { note });
        }
        usable.sort_by_key(|(_, content)| Reverse(content.sources.len()));

        let nested: HashSet<CanonPath> = usable
            .iter()
            .flat_map(|(_, content)| content.filelists.iter().skip(1).cloned())
            .collect();
        let mut covered: HashSet<CanonPath> = HashSet::new();
        let mut defined: HashMap<&str, &str> = HashMap::new();
        let mut chosen = Vec::new();
        for (entry, content) in usable {
            let adds = |source: &CanonPath| !covered.contains(source);
            if nested.contains(&content.filelists[0]) || !content.sources.iter().any(adds) {
                continue;
            }
            let names: Vec<String> =
                content.sources.iter().filter(|s| adds(s)).map(|s| s.key_name(root)).collect();
            let new = self.files.iter().filter(|file| names.contains(&file.path));
            let units: Vec<(&str, &str)> = new
                .flat_map(|file| file.syntax.units.iter().map(|unit| (unit, file.path.as_str())))
                .filter(|(unit, _)| unit.kind != UnitKind::Class)
                .map(|(unit, path)| (unit.name.as_str(), path))
                .collect();
            if let Some((unit, path)) = units.iter().find(|(unit, _)| defined.contains_key(unit)) {
                self.notes.push(format!(
                    "{} was left out: {path} defines `{unit}`, like {}",
                    &entry[3..],
                    defined[unit]
                ));
                continue;
            }
            defined.extend(units);
            covered.extend(content.sources.iter().cloned());
            chosen.push((entry, content));
        }
        chosen
    }

    fn describe(mut self, root: &CanonPath, chosen: Vec<(String, Filelist)>) -> Import {
        let filelists: Vec<String> = chosen.iter().map(|(entry, _)| entry.clone()).collect();
        let mut comments = Vec::new();
        let candidates = self.candidates(&mut comments);
        let path_of = |at: &usize| self.files[*at].path.clone();
        let (used, entries, known_dirs) = if chosen.is_empty() {
            let used = self.ordered(&candidates, &HashSet::new());
            let entries = used.iter().map(path_of).collect();
            (used, entries, HashSet::new())
        } else {
            let names = |paths: &[CanonPath]| -> Vec<String> {
                paths.iter().map(|path| path.key_name(root)).collect()
            };
            let listed: HashSet<String> =
                chosen.iter().flat_map(|(_, content)| names(&content.sources)).collect();
            let known_dirs =
                chosen.iter().flat_map(|(_, content)| names(&content.incdirs)).collect();
            let listed: HashSet<usize> =
                (0..self.files.len()).filter(|at| listed.contains(&self.files[*at].path)).collect();
            // A filelist may leave packages and modules of other directories to its user.
            let missing = self.missing(&listed, &candidates);
            if let Some(first) = missing.first() {
                let verb = if missing.len() == 1 { "is" } else { "are" };
                let others = match missing.len() {
                    1 => String::new(),
                    count => format!(" and {} more", count - 1),
                };
                self.notes.push(format!(
                    "{}{others} {verb} not in the filelists but needed, so {verb} listed as well",
                    path_of(first)
                ));
            }
            // What the filelists need comes before them, unless it needs them itself.
            let listed_first: Vec<usize> = listed.iter().copied().collect();
            let mut in_filelists = self.providers(&listed_first);
            in_filelists.retain(|_, (_, kind)| *kind == UnitKind::Package);
            let is_first = |at: &&usize| {
                let defines_types = |unit: &Unit| {
                    matches!(unit.kind, UnitKind::Package | UnitKind::Interface | UnitKind::Class)
                };
                self.files[**at].syntax.units.iter().any(defines_types)
                    && self.needs(**at, &in_filelists).is_empty()
            };
            let (before, after): (Vec<&usize>, Vec<&usize>) = missing.iter().partition(is_first);
            let mut entries: Vec<String> = before.into_iter().map(path_of).collect();
            entries.extend(filelists.iter().cloned());
            entries.extend(after.into_iter().map(path_of));
            comments.clear();
            let mut used: Vec<usize> = listed.iter().copied().collect();
            used.extend(missing);
            let unused = candidates.iter().filter(|at| !used.contains(at)).count();
            if unused > 0 {
                self.notes.push(format!("{unused} source files are in no filelist and not needed"));
            }
            used.sort_unstable();
            (used, entries, known_dirs)
        };
        let mut include_dirs = self.include_dirs(&used);
        include_dirs.retain(|dir| !known_dirs.contains(dir));

        let mut tops = self.tops(&used).into_iter();
        let top = tops.next();
        let other_tops: Vec<String> = tops.collect();
        if top.is_none() {
            self.notes.push("no top module was found: set `project.top`".into());
        }
        let name = root.as_path().file_name().unwrap_or_default().to_string_lossy().into_owned();
        // An import alone is not enough: libraries have optional parts for UVM.
        let tests = self.uvm_tests(&used);
        let runs_a_test = used.iter().any(|at| self.files[*at].syntax.names.contains("run_test"));
        let uses_uvm = runs_a_test || !tests.is_empty();

        let text = |text: &str| toml_edit::Value::from(text).to_string();
        let also = |others: &[String]| match others {
            [] => String::new(),
            others => format!("  # or {}", others[..others.len().min(4)].join(", ")),
        };
        let mut manifest = String::from(
            "# Written when this folder was imported. No other file was changed.\n\n[project]\n",
        );
        let _ = writeln!(manifest, "name = {}", text(&name));
        let shown_top = top.as_deref().unwrap_or("top");
        let _ = writeln!(manifest, "top = {}{}\n", text(shown_top), also(&other_tops));
        manifest.push_str("[sources]\n");
        if filelists.is_empty() {
            manifest.push_str(
                "# In compile order. The IDE keeps this list up to date when files are created, \
                 renamed or deleted.\n",
            );
        }
        manifest.push_str("files = [\n");
        for entry in &entries {
            let _ = writeln!(manifest, "  {},", text(entry));
        }
        for comment in comments {
            let _ = writeln!(manifest, "  # {comment}");
        }
        manifest.push_str("]\n");
        if !include_dirs.is_empty() {
            let dirs: Vec<String> = include_dirs.iter().map(|dir| text(dir)).collect();
            let _ = writeln!(manifest, "include_dirs = [{}]", dirs.join(", "));
        }
        if uses_uvm {
            let mut tests = tests.into_iter();
            manifest.push_str("\n[uvm]\nenabled = true\n");
            if let Some(test) = tests.next() {
                let others: Vec<String> = tests.collect();
                let _ = writeln!(manifest, "test = {}{}", text(&test), also(&others));
            }
        }
        Import {
            root: PathBuf::new(),
            manifest,
            top,
            sources: used.len(),
            filelists,
            notes: self.notes,
        }
    }

    /// The file an `` `include `` in another one means: of several, the closest.
    fn included(&self, from: &Found, name: &str) -> Option<usize> {
        let name = name.trim_start_matches("./");
        let shared = |path: &str| {
            let pairs = directory(path).split('/').zip(directory(&from.path).split('/'));
            pairs.take_while(|(a, b)| a == b).count()
        };
        let is_meant = |other: &Found| {
            let start = other.path.strip_suffix(name);
            other.path != from.path && start.is_some_and(|dir| dir.is_empty() || dir.ends_with('/'))
        };
        let meant = self.files.iter().enumerate().filter(|(_, other)| is_meant(other));
        let best = meant.max_by_key(|(_, other)| (shared(&other.path), Reverse(&other.path)));
        best.map(|(at, _)| at)
    }

    /// A file and everything it includes.
    fn with_headers(&self, at: usize) -> Vec<usize> {
        let mut files = vec![at];
        let mut next = 0;
        while let Some(from) = files.get(next).map(|at| &self.files[*at]) {
            for name in &from.syntax.includes {
                if let Some(header) = self.included(from, name).filter(|at| !files.contains(at)) {
                    files.push(header);
                }
            }
            next += 1;
        }
        files
    }

    /// The files that are compiled on their own, the most likely ones first. What defines a module
    /// again is left out with a comment.
    fn candidates(&self, comments: &mut Vec<String>) -> Vec<usize> {
        let included: HashSet<usize> = self
            .files
            .iter()
            .flat_map(|file| {
                file.syntax.includes.iter().filter_map(|name| self.included(file, name))
            })
            .collect();
        let mut candidates: Vec<usize> = (0..self.files.len())
            .filter(|at| !self.files[*at].is_header && !included.contains(at))
            .collect();
        candidates.sort_by_key(|at| {
            let file = &self.files[*at];
            // Files with nothing but macros and types come first: others need them.
            let has_units = !file.syntax.units.is_empty();
            let depth = file.path.matches('/').count();
            let is_aside = directory_rank(&file.path) == 3;
            (is_aside, is_testbench(file), has_units, depth, file.path.clone())
        });

        let mut defined: BTreeMap<&str, usize> = BTreeMap::new();
        let mut kept = Vec::new();
        for at in candidates {
            let units = || self.files[at].syntax.units.iter().filter(|u| u.kind != UnitKind::Class);
            let again = units().find_map(|unit| Some((unit, *defined.get(unit.name.as_str())?)));
            if let Some((unit, first)) = again {
                let (path, first) = (&self.files[at].path, &self.files[first].path);
                comments.push(format!("{path} defines `{}` again, like {first}", unit.name));
                continue;
            }
            defined.extend(units().map(|unit| (unit.name.as_str(), at)));
            kept.push(at);
        }
        kept
    }

    /// The files another one refers to.
    fn needs(&self, at: usize, providers: &HashMap<&str, (usize, UnitKind)>) -> Vec<usize> {
        let parts = self.with_headers(at);
        let mut needed: Vec<usize> = providers
            .iter()
            .filter(|(name, (file, kind))| {
                *file != at
                    && parts.iter().any(|part| {
                        let syntax = &self.files[*part].syntax;
                        // A signal can have the name of a module.
                        match kind {
                            UnitKind::Module | UnitKind::Program => {
                                let mut instances = syntax.units.iter().flat_map(|u| &u.instances);
                                instances.any(|instance| instance.module == **name)
                            }
                            _ => syntax.names.contains(**name),
                        }
                    })
            })
            .map(|(_, (file, _))| *file)
            .collect();
        needed.sort_unstable();
        needed.dedup();
        needed
    }

    fn providers(&self, files: &[usize]) -> HashMap<&str, (usize, UnitKind)> {
        let mut providers = HashMap::new();
        for at in files {
            for part in self.with_headers(*at) {
                for unit in &self.files[part].syntax.units {
                    providers.entry(unit.name.as_str()).or_insert((*at, unit.kind));
                }
            }
        }
        providers
    }

    /// Puts packages, interfaces and classes before the files that use them.
    fn ordered(&self, files: &[usize], known: &HashSet<usize>) -> Vec<usize> {
        let mut providers = self.providers(files);
        providers.retain(|_, (_, kind)| !matches!(kind, UnitKind::Module | UnitKind::Program));
        let mut order = Vec::new();
        let mut visited: HashSet<usize> = known.clone();
        for at in files {
            self.visit(*at, &providers, &mut visited, &mut order);
        }
        order
    }

    fn visit(
        &self,
        at: usize,
        providers: &HashMap<&str, (usize, UnitKind)>,
        visited: &mut HashSet<usize>,
        order: &mut Vec<usize>,
    ) {
        if visited.insert(at) {
            for other in self.needs(at, providers) {
                self.visit(other, providers, visited, order);
            }
            order.push(at);
        }
    }

    /// What the listed files need and none of them defines, in compile order.
    fn missing(&self, listed: &HashSet<usize>, candidates: &[usize]) -> Vec<usize> {
        let listed_first: Vec<usize> = listed.iter().chain(candidates).copied().collect();
        let providers = self.providers(&listed_first);
        let mut seen = listed.clone();
        let mut queue: Vec<usize> = listed.iter().copied().collect();
        while let Some(at) = queue.pop() {
            queue.extend(self.needs(at, &providers).into_iter().filter(|file| seen.insert(*file)));
        }
        let missing: Vec<usize> = candidates
            .iter()
            .copied()
            .filter(|at| seen.contains(at) && !listed.contains(at))
            .collect();
        self.ordered(&missing, listed)
    }

    /// Directories in which the names in `` `include `` directives are found.
    fn include_dirs(&mut self, used: &[usize]) -> Vec<String> {
        let mut dirs: BTreeSet<String> = BTreeSet::new();
        let mut missing: BTreeMap<String, String> = BTreeMap::new();
        let parts: BTreeSet<usize> = used.iter().flat_map(|at| self.with_headers(*at)).collect();
        for at in parts {
            let file = &self.files[at];
            for name in &file.syntax.includes {
                let name = name.trim_start_matches("./");
                match self.included(file, name) {
                    Some(header) => {
                        let path = &self.files[header].path;
                        let dir = path[..path.len() - name.len()].trim_end_matches('/');
                        dirs.insert(if dir.is_empty() { "." } else { dir }.to_owned());
                    }
                    None if name.starts_with("uvm_") => {}
                    None => _ = missing.entry(name.to_owned()).or_insert_with(|| file.path.clone()),
                }
            }
        }
        for (name, by) in missing {
            self.notes.push(format!("{by} includes {name}, which is not in this folder"));
        }
        dirs.into_iter().collect()
    }

    /// Modules nothing contains, the most likely simulation top first.
    fn tops(&self, used: &[usize]) -> Vec<String> {
        let modules: BTreeMap<&str, (&Unit, &Found)> = used
            .iter()
            .flat_map(|at| {
                let file = &self.files[*at];
                file.syntax.units.iter().map(move |unit| (unit.name.as_str(), (unit, file)))
            })
            .filter(|(_, (unit, _))| unit.kind == UnitKind::Module)
            .collect();
        let contained: HashSet<&str> = modules
            .values()
            .flat_map(|(unit, _)| unit.instances.iter().filter(|i| i.module != unit.name))
            .map(|instance| instance.module.as_str())
            .collect();
        let size = |top: &str| {
            let mut seen = HashSet::from([top.to_owned()]);
            let mut waiting = vec![top.to_owned()];
            while let Some(name) = waiting.pop() {
                let instances = modules.get(name.as_str()).map(|(unit, _)| &unit.instances);
                for instance in instances.into_iter().flatten() {
                    if modules.contains_key(instance.module.as_str())
                        && seen.insert(instance.module.clone())
                    {
                        waiting.push(instance.module.clone());
                    }
                }
            }
            seen.len()
        };
        let mut tops: Vec<_> = modules
            .iter()
            .filter(|(name, _)| !contained.contains(*name))
            .map(|(name, (unit, file))| {
                let (lower, names) = (name.to_lowercase(), &file.syntax.names);
                let score = [
                    (unit.ports.is_empty(), 100),
                    (names.contains("run_test"), 50),
                    (["tb", "test", "bench"].iter().any(|word| lower.contains(word)), 20),
                    (lower.contains("top"), 10),
                ];
                let score = score.iter().filter(|(holds, _)| *holds).map(|(_, points)| points);
                // What stands nearer to the root of the folder is more likely the main one.
                let depth = file.path.matches('/').count();
                let is_aside = directory_rank(&file.path) == 3;
                (is_aside, Reverse(score.sum::<u32>()), depth, Reverse(size(name)), *name)
            })
            .collect();
        tops.sort_unstable();
        tops.into_iter().map(|(.., name)| name.to_owned()).collect()
    }

    /// Classes that extend `uvm_test` and are not the base of another one, the test that is
    /// started by name first.
    fn uvm_tests(&self, used: &[usize]) -> Vec<String> {
        let parts: BTreeSet<usize> = used.iter().flat_map(|at| self.with_headers(*at)).collect();
        let parts = || parts.iter().map(|at| &self.files[*at].syntax);
        let started = parts().find_map(|syntax| syntax.run_test.clone());
        let bases: BTreeMap<&str, &str> = parts()
            .flat_map(|syntax| &syntax.units)
            .filter_map(|unit| Some((unit.name.as_str(), unit.extends.as_deref()?)))
            .collect();
        let is_test = |name: &str| {
            let mut name = name;
            for _ in 0..bases.len() {
                match bases.get(name) {
                    Some(&"uvm_test") => return true,
                    Some(base) => name = base,
                    None => return false,
                }
            }
            false
        };
        let is_a_base = |name: &str| bases.values().any(|base| *base == name);
        let tests = bases.keys().filter(|name| is_test(name) && !is_a_base(name));
        let mut tests: Vec<String> = tests.map(ToString::to_string).collect();
        tests.sort_by_key(|name| (Some(name) != started.as_ref(), name.clone()));
        tests
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eda_manifest::{BuildGraph, FactsCache};

    fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let path = directory.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        directory
    }

    fn resolved(directory: &tempfile::TempDir) -> (Import, BuildGraph) {
        let import = Import::scan(directory.path()).unwrap();
        let path = import.write().unwrap();
        let graph = BuildGraph::resolve(&path, None, &FactsCache::default()).unwrap();
        (import, graph)
    }

    #[test]
    fn a_folder_without_filelists() {
        let directory = folder(&[
            (".gitignore", "generated/\n"),
            ("generated/alu.v", "module alu; endmodule"),
            ("obj_dir/x.v", "module x; endmodule"),
            ("defines.v", "`define WIDTH 8"),
            ("rtl/alu.v", "`include \"core/defs.vh\"\nmodule alu(input clk); parts p(); endmodule"),
            ("rtl/a_core.sv", "module a_core import z_pkg::*; (input clk); alu a(clk); endmodule"),
            ("rtl/z_pkg.sv", "package z_pkg; import base_pkg::*; endpackage"),
            ("rtl/base_pkg.sv", "package base_pkg; endpackage"),
            ("rtl/parts.v", "`include \"part.v\"\n`include \"gone.vh\""),
            ("rtl/part.v", "module parts; endmodule"),
            ("inc/core/defs.vh", ""),
            ("old/alu.v", "module alu(input clk); endmodule"),
            ("fpga/board.v", "module board(input clk); a_core c(clk); endmodule"),
            ("sim/core_tb.sv", "module core_tb; a_core dut(clk); endmodule"),
        ]);
        let (import, graph) = resolved(&directory);
        let files: Vec<_> = graph.sources.iter().map(|s| s.path.key_name(&graph.root)).collect();
        assert_eq!(
            files,
            [
                "defines.v",
                "rtl/parts.v",
                "fpga/board.v",
                "rtl/base_pkg.sv",
                "rtl/z_pkg.sv",
                "rtl/a_core.sv",
                "rtl/alu.v",
                "sim/core_tb.sv",
            ],
            "{}",
            import.manifest
        );
        assert_eq!(import.top.as_deref(), Some("core_tb"));
        assert!(import.manifest.contains("top = \"core_tb\"  # or board"), "{}", import.manifest);
        assert!(import.manifest.contains("# old/alu.v defines `alu` again, like rtl/alu.v"));
        assert!(
            import.manifest.contains("include_dirs = [\"inc\", \"rtl\"]"),
            "{}",
            import.manifest
        );
        assert_eq!(import.notes, ["rtl/parts.v includes gone.vh, which is not in this folder"]);
        assert!(graph.warnings.is_empty(), "{:?}", graph.warnings);
        let again = Import::scan(directory.path()).unwrap_err().to_string();
        assert!(again.contains("already"), "{again}");
    }

    #[test]
    fn filelists_are_used_as_they_are() {
        let directory = folder(&[
            ("rtl/a.sv", "module a(input clk); endmodule"),
            ("rtl/b.sv", "module b(input clk); a u(clk); endmodule"),
            ("rtl/forgotten.sv", "module forgotten; endmodule"),
            ("rtl/rtl.f", "a.sv\nb.sv\n"),
            ("gates/b.v", "module b(input clk); endmodule"),
            ("gates/gates.f", "b.v\n"),
            ("sim/all.f", "-F ../rtl/rtl.f\ntb.sv\n"),
            ("sim/tb.sv", "module tb; b dut(clk); endmodule"),
            ("sim/broken.f", "nothing.sv\n"),
            ("legacy.f", "      PROGRAM FORTRAN\n      END\n"),
        ]);
        let (import, graph) = resolved(&directory);
        assert_eq!(import.filelists, ["-F sim/all.f"], "{}", import.manifest);
        assert_eq!(import.top.as_deref(), Some("tb"));
        assert_eq!(graph.sources.len(), 3);
        let notes = import.notes.join("\n");
        for expected in
            ["sim/broken.f was left out", "gates/gates.f was left out: gates/b.v defines `b`"]
        {
            assert!(notes.contains(expected), "{notes}");
        }
        assert!(notes.contains("are in no filelist"), "{notes}");
    }

    #[test]
    fn a_uvm_bench_with_its_own_copy_of_uvm() {
        let directory = folder(&[
            ("lib/uvm/uvm_pkg.sv", "package uvm_pkg; endpackage"),
            ("lib/uvm/base/uvm_test.svh", "class uvm_test; endclass"),
            (
                "tb/tb_pkg.sv",
                "package tb_pkg; import uvm_pkg::*; `include \"uvm_macros.svh\"\n`include \"tests.svh\"\nendpackage",
            ),
            (
                "tb/tests.svh",
                "class base_test extends uvm_test; endclass\nclass smoke extends base_test; endclass\nclass long_run extends base_test; endclass",
            ),
            (
                "tb/top.sv",
                "module top; import tb_pkg::*; initial run_test(\"smoke\"); dut d(); endmodule",
            ),
            ("rtl/dut.sv", "module dut; endmodule"),
        ]);
        let import = Import::scan(directory.path()).unwrap();
        assert!(import.manifest.contains("test = \"smoke\"  # or long_run"), "{}", import.manifest);
        assert!(!import.manifest.contains("lib/uvm"), "{}", import.manifest);
        assert_eq!(import.top.as_deref(), Some("top"));
        assert!(import.notes[0].contains("copy of UVM in lib/uvm"), "{:?}", import.notes);
    }

    #[test]
    fn a_folder_without_sources() {
        let directory = folder(&[("readme.txt", "")]);
        let error = Import::scan(directory.path()).unwrap_err().to_string();
        assert!(error.contains("no Verilog"), "{error}");
    }
}
