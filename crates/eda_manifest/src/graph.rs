use crate::facts::{FactsCache, FileFacts, Include, timescale_precision_fs};
use crate::filelist::{Expanded, Expander, Listing};
use crate::manifest::{DefineValue, Manifest};
use crate::roles::Hierarchy;
use blake3::Hash;
use eda_core::{
    BuildKey, CanonPath, Diagnostic, FramedHasher, Location, Severity, SimEngine, ToolKind,
};
use rayon::prelude::*;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

/// In order of importance: a header has the first role of those that include it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Rtl,
    Tb,
    /// In `sources.files`, but the simulation top does not need it. The language servers know it,
    /// the compilers do not see it.
    Unused,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SourceFile {
    pub path: CanonPath,
    pub role: Role,
    #[serde(serialize_with = "as_hex")]
    pub hash: Hash,
}

/// A file reached through `` `include ``.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IncludedFile {
    pub path: CanonPath,
    /// `Rtl` when at least one RTL source reaches it, `Unused` when only unused ones do.
    pub role: Role,
    #[serde(serialize_with = "as_hex")]
    pub hash: Hash,
}

fn as_hex<S: serde::Serializer>(hash: &Hash, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&hash.to_hex())
}

/// One resolved configuration. Immutable: a changed manifest or source gives a new graph.
#[derive(Clone, Debug, Serialize)]
pub struct BuildGraph {
    pub root: CanonPath,
    pub manifest_path: CanonPath,
    pub manifest: Manifest,
    /// In compile order: `sources.files`, then `rtl`, then `tb`.
    pub sources: Vec<SourceFile>,
    pub includes: Vec<IncludedFile>,
    /// First-seen order, without repeats.
    pub incdirs: Vec<CanonPath>,
    /// One value per name, sorted by name.
    pub defines: BTreeMap<String, Option<String>>,
    pub parameters: BTreeMap<String, String>,
    pub c_sources: Vec<SourceFile>,
    pub verilator_configs: Vec<SourceFile>,
    pub verilator_flags: Vec<String>,
    pub lib_dirs: Vec<CanonPath>,
    pub lib_files: Vec<SourceFile>,
    pub lib_exts: Vec<String>,
    /// Read by the running simulation only.
    pub plusargs: Vec<String>,
    /// Path relative to the workspace root, and the file.
    pub runtime_files: Vec<(String, CanonPath)>,
    pub timescale: String,
    /// The unit in which `%0t` and UVM print time.
    pub precision_fs: u64,
    /// A source calls `$dumpvars`, so no dump module is injected.
    pub dumps_waves: bool,
    /// Filelists that were read. A change to any of them invalidates this graph.
    pub filelists: Vec<CanonPath>,
    /// What makes each source a part of the design.
    #[serde(skip)]
    pub listings: HashMap<CanonPath, Listing>,
    /// The simulation top drives itself, or there are testbench sources.
    pub has_testbench: bool,
    #[serde(skip)]
    hierarchy: Hierarchy,
    /// Names in `` `include `` directives that no file has. Some are behind an inactive condition.
    #[serde(skip)]
    pub missing_includes: Vec<String>,
    /// Problems that do not prevent a build.
    pub warnings: Vec<Diagnostic>,
}

/// What a result depends on, to tell later whether it is out of date.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    /// Of defines, include directories and the like.
    configuration: BuildKey,
    files: Vec<(CanonPath, Hash)>,
}

/// The parts of a [`BuildKey`] that do not come from the workspace.
pub struct KeyInputs<'a> {
    pub toolchain: &'a [u8],
    pub engine: SimEngine,
    /// Options that change the compiled result. Thread counts and output paths are left out.
    pub flags: &'a [String],
    /// Generated dump module, C++ harness and waivers.
    pub harness: &'a [u8],
}

#[derive(Debug, thiserror::Error)]
#[error("{}", describe(.0))]
pub struct ResolveError(pub Vec<Diagnostic>);

fn describe(diagnostics: &[Diagnostic]) -> String {
    let lines: Vec<_> = diagnostics.iter().map(ToString::to_string).collect();
    lines.join("\n")
}

impl BuildGraph {
    /// `uvm_home` marks files that the toolchain hash already covers.
    pub fn resolve(
        manifest_path: &Path,
        uvm_home: Option<&CanonPath>,
        facts: &FactsCache,
    ) -> Result<Self, ResolveError> {
        Self::resolve_for(manifest_path, None, uvm_home, facts)
    }

    /// The same project with another simulation top than the one in the manifest.
    pub fn resolve_for(
        manifest_path: &Path,
        top: Option<&str>,
        uvm_home: Option<&CanonPath>,
        facts: &FactsCache,
    ) -> Result<Self, ResolveError> {
        let (manifest_path, mut manifest) = load(manifest_path)?;
        if let Some(top) = top.filter(|top| *top != manifest.project.top) {
            manifest.project.top = top.to_owned();
            // It was chosen for the other testbench.
            manifest.schematic.top = None;
        }
        let root = CanonPath::new(manifest_path.as_path().parent().unwrap_or(Path::new(".")))
            .map_err(|error| fail(&manifest_path, format!("cannot open the workspace: {error}")))?;

        let mut expander = Expander::new(&root, &manifest.env);
        for dir in &manifest.sources.include_dirs {
            expander.entry(&format!("+incdir+\"{dir}\""), &manifest_path);
        }
        // Number of sources up to the end of each list.
        let mut ends = [0; 2];
        let lists = [&manifest.sources.files, &manifest.sources.rtl, &manifest.sources.tb];
        for (at, list) in lists.into_iter().enumerate() {
            for entry in list {
                expander.entry(entry, &manifest_path);
            }
            if let Some(end) = ends.get_mut(at) {
                *end = expander.out.sources.len();
            }
        }
        let [files_end, rtl_end] = ends;
        let mut expanded = std::mem::take(&mut expander.out);
        if expanded.sources.is_empty() {
            // The state of every new project, and nothing to complain about.
            expanded.diagnostics.push(problem(
                Severity::Info,
                &manifest_path,
                "no source files yet: create one, or list them in `sources.files`",
            ));
        }

        let mut warnings = std::mem::take(&mut expanded.diagnostics);
        let defines = resolve_defines(&expanded, &manifest, &manifest_path, &mut warnings);
        let runtime_files = runtime_files(&root, &manifest, &manifest_path, &mut warnings);
        if warnings.iter().any(|diagnostic| diagnostic.severity == Severity::Error) {
            return Err(ResolveError(warnings));
        }

        let read = |path: &CanonPath| {
            facts.get(path).map_err(|error| fail(path, format!("cannot read {path}: {error}")))
        };
        let source_facts: Vec<Arc<FileFacts>> =
            expanded.sources.par_iter().map(read).collect::<Result<_, _>>()?;
        let mut missing_includes = Vec::new();
        let headers = IncludeWalk {
            missing: &mut missing_includes,
            incdirs: &expanded.incdirs,
            defines: &defines,
            uvm_home,
            facts,
            warnings: &mut warnings,
        }
        .run(&expanded.sources, &source_facts);

        // A package needs what the classes it includes need.
        let with_headers: Vec<Vec<&FileFacts>> = source_facts
            .iter()
            .zip(&headers.of_source)
            .map(|(own, reached)| {
                let reached = reached.iter().map(|header| &*headers.files[*header].1);
                std::iter::once(&**own).chain(reached).collect()
            })
            .collect();
        let mut hierarchy = Hierarchy::new(&with_headers, manifest.uvm.enabled);
        // A directed testbench in a UVM project prints no UVM summary, and must not be expected to.
        if manifest.uvm.enabled {
            let without_uvm = Hierarchy::new(&with_headers, false);
            let needed = without_uvm.roles(&manifest.project.top, None);
            let uses_uvm = needed.iter().zip(&with_headers).any(|(role, files)| {
                *role != Role::Unused && files.iter().any(|facts| facts.uses_uvm())
            });
            if !uses_uvm && hierarchy.file_of(&manifest.project.top).is_some() {
                manifest.uvm.enabled = false;
                hierarchy = without_uvm;
            }
        }
        let top = manifest.project.top.as_str();
        let guessed = hierarchy.roles(top, manifest.schematic.top.as_deref());
        let sources: Vec<SourceFile> = expanded
            .sources
            .iter()
            .zip(&source_facts)
            .enumerate()
            .map(|(at, (path, facts))| SourceFile {
                path: path.clone(),
                role: match at {
                    at if at < files_end => guessed[at],
                    at if at < rtl_end => Role::Rtl,
                    _ => Role::Tb,
                },
                hash: facts.hash,
            })
            .collect();
        let has_testbench =
            hierarchy.drives_itself(top) || sources.iter().any(|source| source.role == Role::Tb);
        let plain = |paths: &[CanonPath], role| {
            let file = |path: &CanonPath| {
                read(path).map(|facts| SourceFile { path: path.clone(), role, hash: facts.hash })
            };
            paths.iter().map(file).collect::<Result<Vec<_>, _>>()
        };

        let mut lib_files = expanded.lib_files.clone();
        if expanded.lib_exts.is_empty() {
            expanded.lib_exts = vec![".v".into(), ".sv".into()];
        }
        lib_files.extend(library_members(&expanded));

        if hierarchy.file_of(top).is_none() && !sources.is_empty() && lib_files.is_empty() {
            let message = format!("no source file defines the top module `{top}`");
            warnings.push(problem(Severity::Warning, &manifest_path, message));
        }

        let mut roles = vec![Role::Unused; headers.files.len()];
        for (source, reached) in sources.iter().zip(&headers.of_source) {
            for header in reached {
                roles[*header] = roles[*header].min(source.role);
            }
        }
        let includes: Vec<IncludedFile> = headers
            .files
            .iter()
            .zip(roles)
            .map(|((path, facts), role)| IncludedFile {
                path: path.clone(),
                role,
                hash: facts.hash,
            })
            .collect();

        let used_sources =
            sources.iter().zip(&source_facts).map(|(source, facts)| (source.role, facts));
        let used_headers = includes.iter().zip(&headers.files);
        let used_facts: Vec<&Arc<FileFacts>> = used_sources
            .chain(used_headers.map(|(include, (_, facts))| (include.role, facts)))
            .filter(|(role, _)| *role != Role::Unused)
            .map(|(_, facts)| facts)
            .collect();
        let every_fact = || used_facts.iter();
        if !manifest.uvm.enabled && every_fact().any(|facts| facts.imports_uvm) {
            warnings.push(problem(
                Severity::Warning,
                &manifest_path,
                "a source imports uvm_pkg, but `uvm.enabled` is not set",
            ));
        }
        let timescale =
            expanded.timescale.clone().unwrap_or_else(|| manifest.sim.timescale.clone());
        let Some(default_precision) = timescale_precision_fs(&timescale) else {
            let message = format!("`{timescale}` is not a timescale such as `1ns/1ps`");
            return Err(fail(&manifest_path, message));
        };
        let precision_fs =
            every_fact().filter_map(|facts| facts.precision_fs).fold(default_precision, u64::min);

        Ok(Self {
            c_sources: plain(&expanded.c_sources, Role::Tb)?,
            verilator_configs: plain(&expanded.verilator_configs, Role::Tb)?,
            lib_files: plain(&lib_files, Role::Rtl)?,
            dumps_waves: every_fact().any(|facts| facts.dumps_waves),
            includes,
            sources,
            incdirs: expanded.incdirs,
            defines,
            parameters: expanded.parameters.into_iter().collect(),
            verilator_flags: expanded.verilator_flags,
            lib_dirs: expanded.lib_dirs,
            lib_exts: expanded.lib_exts,
            plusargs: expanded.plusargs,
            runtime_files,
            timescale,
            precision_fs,
            filelists: expanded.filelists,
            listings: expanded.listings,
            has_testbench,
            hierarchy,
            missing_includes,
            warnings,
            root,
            manifest_path,
            manifest,
        })
    }

    pub fn rtl(&self) -> impl Iterator<Item = &SourceFile> {
        self.sources.iter().filter(|source| source.role == Role::Rtl)
    }

    /// The source that defines a module, interface, package or program.
    pub fn defined_in(&self, unit: &str) -> Option<&CanonPath> {
        self.hierarchy.file_of(unit).map(|file| &self.sources[file].path)
    }

    /// Names of all modules, interfaces, packages and programs.
    pub fn units(&self) -> impl Iterator<Item = &str> {
        self.hierarchy.units().map(|(name, _)| name)
    }

    /// The same project with a module of `file` as its top. Something nobody uses yet can be
    /// checked this way. `None` when the present top already needs the file.
    pub fn focused_on(&self, file: &CanonPath) -> Option<Self> {
        let is_unused = |source: &SourceFile| source.path == *file && source.role == Role::Unused;
        let at = self.sources.iter().position(is_unused)?;
        let top = self.hierarchy.top_of(at)?.to_owned();
        let mut graph = self.clone();
        // Files of the lists `rtl` and `tb` are never unused and keep their role.
        let roles = self.hierarchy.roles(&top, None);
        let guessed = self.manifest.sources.rtl.is_empty() && self.manifest.sources.tb.is_empty();
        for (source, role) in graph.sources.iter_mut().zip(roles) {
            if guessed || source.role == Role::Unused {
                source.role = role;
            }
        }
        graph.has_testbench = self.hierarchy.drives_itself(&top);
        graph.manifest.project.top = top;
        graph.manifest.schematic.top = None;
        Some(graph)
    }

    pub fn cache_dir(&self) -> std::path::PathBuf {
        self.root.as_path().join(crate::CACHE_DIR)
    }

    /// Everything that can change the compiled simulation, and nothing that cannot: test name,
    /// verbosity, seed and plusargs are absent, so they reuse the executable.
    pub fn build_key(&self, inputs: &KeyInputs) -> BuildKey {
        let mut hasher = FramedHasher::new("eda/build/1");
        hasher
            .field("toolchain", inputs.toolchain)
            .field("engine", inputs.engine.to_string().as_bytes())
            .list("flag", inputs.flags)
            .field("harness", inputs.harness)
            // Messages from the executable carry absolute paths, which a moved workspace breaks.
            .field("root", self.root.to_tool().as_bytes())
            .field("top", self.manifest.project.top.as_bytes())
            .field("timescale", self.timescale.as_bytes());
        self.hash_configuration(&mut hasher);
        self.hash_files(&mut hasher, |role| role != Role::Unused);
        hasher.finish()
    }

    pub fn snapshot(&self) -> Snapshot {
        let used = self.files().filter(|(_, role, _)| *role != Role::Unused);
        let files = used.map(|(path, _, hash)| (path.clone(), hash)).collect();
        Snapshot { configuration: self.configuration(), files }
    }

    /// Whether nothing has changed that a result depends on.
    pub fn still_has(&self, snapshot: &Snapshot) -> bool {
        let files: HashMap<&CanonPath, Hash> =
            self.files().map(|(path, _, hash)| (path, hash)).collect();
        self.configuration() == snapshot.configuration
            && snapshot.files.iter().all(|(path, hash)| files.get(path) == Some(hash))
    }

    fn files(&self) -> impl Iterator<Item = (&CanonPath, Role, Hash)> {
        let groups = [&self.sources, &self.lib_files, &self.c_sources, &self.verilator_configs];
        let sources = groups.into_iter().flatten().map(|file| (&file.path, file.role, file.hash));
        sources.chain(self.includes.iter().map(|file| (&file.path, file.role, file.hash)))
    }

    fn configuration(&self) -> BuildKey {
        let mut hasher = FramedHasher::new("eda/configuration/1");
        hasher.field("timescale", self.timescale.as_bytes());
        self.hash_configuration(&mut hasher);
        hasher.finish()
    }

    /// Key for the Yosys netlist. It covers RTL only: a testbench edit must not cost a synthesis
    /// run.
    pub fn netlist_key(&self, toolchain: &[u8], flags: &[String]) -> BuildKey {
        let mut hasher = FramedHasher::new("eda/netlist/1");
        hasher
            .field("toolchain", toolchain)
            .list("flag", flags)
            .field("root", self.root.to_tool().as_bytes())
            .field("top", self.manifest.schematic.top.as_deref().unwrap_or("").as_bytes());
        self.hash_configuration(&mut hasher);
        self.hash_files(&mut hasher, |role| role == Role::Rtl);
        hasher.finish()
    }

    fn hash_configuration(&self, hasher: &mut FramedHasher) {
        let define = |(name, value): (&String, &Option<String>)| match value {
            Some(value) => format!("{name}={value}"),
            None => name.clone(),
        };
        hasher
            .list("define", self.defines.iter().map(define))
            .list(
                "parameter",
                self.parameters.iter().map(|(name, value)| format!("{name}={value}")),
            )
            .list("incdir", self.incdirs.iter().map(|dir| dir.key_name(&self.root)))
            .list("libext", &self.lib_exts);
    }

    fn hash_files(&self, hasher: &mut FramedHasher, wanted: impl Fn(Role) -> bool) {
        let mut file = |tag: &str, path: &CanonPath, hash: &Hash| {
            hasher
                .field(tag, path.key_name(&self.root).as_bytes())
                .field("blake3", hash.as_bytes());
        };
        let groups = [
            ("source", &self.sources),
            ("library", &self.lib_files),
            ("c", &self.c_sources),
            ("vlt", &self.verilator_configs),
        ];
        for (tag, files) in groups {
            for source in files.iter().filter(|source| wanted(source.role)) {
                file(tag, &source.path, &source.hash);
            }
        }
        for include in self.includes.iter().filter(|include| wanted(include.role)) {
            file("include", &include.path, &include.hash);
        }
    }

    /// Workspace-relative path to content hash, for remote synchronisation. Files outside the
    /// workspace keep their absolute path.
    pub fn file_hashes(&self) -> std::io::Result<BTreeMap<String, Hash>> {
        let mut hashes = BTreeMap::new();
        let groups = [&self.sources, &self.lib_files, &self.c_sources, &self.verilator_configs];
        let is_used = |role| role != Role::Unused;
        for source in groups.into_iter().flatten().filter(|source| is_used(source.role)) {
            hashes.insert(source.path.key_name(&self.root), source.hash);
        }
        for include in self.includes.iter().filter(|include| is_used(include.role)) {
            hashes.insert(include.path.key_name(&self.root), include.hash);
        }
        let configuration = self.filelists.iter().chain([&self.manifest_path]);
        for path in configuration.chain(self.runtime_files.iter().map(|(_, path)| path)) {
            hashes.insert(path.key_name(&self.root), blake3::hash(&std::fs::read(path)?));
        }
        Ok(hashes)
    }
}

fn load(path: &Path) -> Result<(CanonPath, Manifest), ResolveError> {
    let unreadable = |error: std::io::Error| {
        let message = format!("cannot read {}: {error}", path.display());
        ResolveError(vec![Diagnostic::new(Severity::Error, ToolKind::Manifest, message)])
    };
    let canon = CanonPath::new(path).map_err(unreadable)?;
    let text = std::fs::read_to_string(&canon).map_err(unreadable)?;
    match toml::from_str(&text) {
        Ok(manifest) => Ok((canon, manifest)),
        Err(error) => {
            let start = error.span().map_or(0, |span| span.start).min(text.len());
            let before = &text.as_bytes()[..start];
            let line = before.iter().filter(|&&byte| byte == b'\n').count() as u32 + 1;
            let column = before.iter().rev().take_while(|&&byte| byte != b'\n').count() as u32 + 1;
            let location = Location::new(canon.to_tool(), line, Some(column));
            let message = error.message().to_owned();
            Err(ResolveError(vec![
                Diagnostic::new(Severity::Error, ToolKind::Manifest, message).at(location),
            ]))
        }
    }
}

fn problem(severity: Severity, file: &CanonPath, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(severity, ToolKind::Manifest, message).at(Location::new(
        file.to_tool(),
        1,
        None,
    ))
}

fn fail(file: &CanonPath, message: impl Into<String>) -> ResolveError {
    ResolveError(vec![problem(Severity::Error, file, message)])
}

/// Later definitions win, as on a simulator's command line. Sorting before resolving duplicates
/// would give `A=1 A=2` and `A=2 A=1` the same key although they build different designs.
fn resolve_defines(
    expanded: &Expanded,
    manifest: &Manifest,
    manifest_path: &CanonPath,
    warnings: &mut Vec<Diagnostic>,
) -> BTreeMap<String, Option<String>> {
    let mut defines: BTreeMap<String, Option<String>> = BTreeMap::new();
    for (name, value) in &expanded.defines {
        if let Some(previous) = defines.insert(name.clone(), value.clone())
            && previous != *value
        {
            let show = |value: &Option<String>| value.clone().unwrap_or_else(|| "(empty)".into());
            let message = format!(
                "`{name}` is defined twice in the filelists; {} replaces {}",
                show(value),
                show(&previous)
            );
            warnings.push(problem(Severity::Warning, manifest_path, message));
        }
    }
    for (name, value) in &manifest.sources.defines {
        match value {
            DefineValue::Flag(false) => defines.remove(name),
            DefineValue::Flag(true) => defines.insert(name.clone(), None),
            DefineValue::Integer(value) => defines.insert(name.clone(), Some(value.to_string())),
            DefineValue::Text(value) => defines.insert(name.clone(), Some(value.clone())),
        };
    }
    defines
}

fn runtime_files(
    root: &CanonPath,
    manifest: &Manifest,
    manifest_path: &CanonPath,
    warnings: &mut Vec<Diagnostic>,
) -> Vec<(String, CanonPath)> {
    let mut files = BTreeMap::new();
    for pattern in &manifest.sim.runtime_files {
        let absolute = root.as_path().join(pattern).to_string_lossy().into_owned();
        let found = glob::glob(&absolute).into_iter().flatten().flatten();
        let before = files.len();
        for path in found.filter(|path| path.is_file()) {
            if let Ok(canon) = CanonPath::new(&path)
                && let Some(relative) = canon.relative_to(root)
            {
                files.insert(relative, canon);
            }
        }
        if files.len() == before {
            let message =
                format!("`sim.runtime_files`: `{pattern}` matches no file in the workspace");
            warnings.push(problem(Severity::Warning, manifest_path, message));
        }
    }
    files.into_iter().collect()
}

/// Which modules `-y` pulls in is only known to the simulator, so every candidate counts.
fn library_members(expanded: &Expanded) -> Vec<CanonPath> {
    let mut members = Vec::new();
    for dir in &expanded.lib_dirs {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        let mut files: Vec<_> = entries
            .map(|entry| entry.path())
            .filter(|path| {
                let name = path.to_string_lossy();
                path.is_file() && expanded.lib_exts.iter().any(|ext| name.ends_with(ext.as_str()))
            })
            .filter_map(|path| CanonPath::new(path).ok())
            .collect();
        files.sort();
        members.extend(files);
    }
    members
}

struct IncludeWalk<'a> {
    incdirs: &'a [CanonPath],
    defines: &'a BTreeMap<String, Option<String>>,
    uvm_home: Option<&'a CanonPath>,
    facts: &'a FactsCache,
    warnings: &'a mut Vec<Diagnostic>,
    missing: &'a mut Vec<String>,
}

/// The headers of a set of sources.
struct Headers {
    files: Vec<(CanonPath, Arc<FileFacts>)>,
    /// For each source, the headers it reaches, directly or through other headers.
    of_source: Vec<Vec<usize>>,
}

impl IncludeWalk<'_> {
    /// Every header the sources can reach. Conditional compilation is ignored on purpose: a header
    /// behind an inactive `` `ifdef `` costs at most a needless rebuild, while missing an active one
    /// would serve a stale executable.
    fn run(mut self, sources: &[CanonPath], source_facts: &[Arc<FileFacts>]) -> Headers {
        let mut files: Vec<(CanonPath, Arc<FileFacts>)> = Vec::new();
        let mut position: HashMap<CanonPath, usize> = HashMap::new();
        let mut macros: HashMap<String, String> = HashMap::new();
        let mut unresolved: HashMap<String, Vec<CanonPath>> = HashMap::new();
        for facts in source_facts {
            macros.extend(facts.string_macros.iter().cloned());
        }
        // Headers included directly, first by each source and then by each header.
        let mut direct: Vec<Vec<usize>> = Vec::new();
        while direct.len() < sources.len() + files.len() {
            let (from, facts) = match direct.len().checked_sub(sources.len()) {
                None => (sources[direct.len()].clone(), source_facts[direct.len()].clone()),
                Some(header) => files[header].clone(),
            };
            let mut includes = Vec::new();
            for include in &facts.includes {
                let candidates = match include {
                    Include::Name(name) => self.candidates(name, &from),
                    Include::Macro(name) => {
                        let value = self.defines.get(name).cloned().flatten();
                        let value = value.map(|text| text.trim_matches(['"', '\\']).to_owned());
                        match value.or_else(|| macros.get(name).cloned()) {
                            Some(file) => self.candidates(&file, &from),
                            None => unresolved
                                .entry(name.clone())
                                .or_insert_with(|| self.everything(name, &from))
                                .clone(),
                        }
                    }
                };
                for path in candidates {
                    if self.uvm_home.is_some_and(|home| path.as_path().starts_with(home)) {
                        continue;
                    }
                    if let Some(header) = position.get(&path) {
                        includes.push(*header);
                    } else if let Ok(facts) = self.facts.get(&path) {
                        macros.extend(facts.string_macros.iter().cloned());
                        position.insert(path.clone(), files.len());
                        includes.push(files.len());
                        files.push((path, facts));
                    }
                }
            }
            direct.push(includes);
        }

        let (of_sources, of_headers) = direct.split_at(sources.len());
        let of_source = of_sources.iter().map(|direct| {
            let mut reached = BTreeSet::new();
            let mut queue = direct.clone();
            while let Some(header) = queue.pop() {
                if reached.insert(header) {
                    queue.extend(&of_headers[header]);
                }
            }
            reached.into_iter().collect()
        });
        Headers { of_source: of_source.collect(), files }
    }

    /// All files the name can refer to. Verilator prefers the include path, Icarus the directory
    /// of the including file, so when both exist both go into the key and the user is told.
    fn candidates(&mut self, name: &str, from: &CanonPath) -> Vec<CanonPath> {
        let beside = from.as_path().parent().map(|dir| dir.join(name));
        let listed = self.incdirs.iter().map(|dir| dir.as_path().join(name));
        let first_listed = listed.clone().find(|path| path.is_file());
        let mut candidates: Vec<CanonPath> = Vec::new();
        for path in beside.iter().cloned().chain(listed).filter(|path| path.is_file()) {
            if let Ok(canon) = CanonPath::new(path)
                && !candidates.contains(&canon)
            {
                candidates.push(canon);
            }
        }
        if let (Some(beside), Some(listed)) = (&beside, &first_listed)
            && let (Ok(beside), Ok(listed)) = (CanonPath::new(beside), CanonPath::new(listed))
            && beside != listed
        {
            let message = format!(
                "`{name}` exists beside this file and in {listed}; Verilator uses the second, \
                 Icarus the first"
            );
            self.warnings.push(problem(Severity::Warning, from, message));
        }
        if candidates.is_empty() && !self.missing.iter().any(|missing| missing == name) {
            self.missing.push(name.to_owned());
        }
        candidates
    }

    fn everything(&mut self, name: &str, from: &CanonPath) -> Vec<CanonPath> {
        let message = format!(
            "`include `{name} cannot be resolved ahead of the compiler, so every header on the \
             include path is part of the build key"
        );
        self.warnings.push(problem(Severity::Info, from, message));
        let mut files = Vec::new();
        for dir in self.incdirs {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                let extension =
                    path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
                if matches!(extension.as_str(), "v" | "vh" | "sv" | "svh" | "svi" | "inc" | "h") {
                    files.extend(CanonPath::new(path).ok());
                }
            }
        }
        files.sort();
        files
    }
}
