//! Names for files that mean the same on both machines.

use eda_core::CanonPath;
use eda_manifest::BuildGraph;
use std::collections::BTreeMap;

/// `ws/...` for the workspace and `ext/<n>/...` for directories outside of it.
#[derive(Clone, Debug)]
pub struct VirtualPaths {
    workspace: String,
    external: Vec<String>,
}

impl VirtualPaths {
    pub fn new(graph: &BuildGraph) -> Self {
        let mut paths = Self { workspace: graph.root.to_tool(), external: Vec::new() };
        // Include directories first: they are the upper levels of what is found below them.
        let files = [&graph.sources, &graph.lib_files, &graph.c_sources, &graph.verilator_configs];
        let files = files.into_iter().flatten().map(|source| &source.path);
        let files = files.chain(graph.includes.iter().map(|include| &include.path));
        let parents =
            files.filter_map(|file| file.as_path().parent().map(eda_core::to_tool_string));
        for dir in graph.incdirs.iter().map(CanonPath::to_tool).chain(parents) {
            if paths.find(&dir).is_none() {
                paths.external.push(dir);
            }
        }
        paths
    }

    fn find(&self, path: &str) -> Option<String> {
        let below = |root: &str| {
            let rest = path.strip_prefix(root)?;
            (rest.is_empty() || rest.starts_with('/')).then(|| rest.to_owned())
        };
        if let Some(rest) = below(&self.workspace) {
            return Some(format!("ws{rest}"));
        }
        let mut external = self.external.iter().enumerate();
        external.find_map(|(at, root)| Some(format!("ext/{at}{}", below(root)?)))
    }

    /// Every file and directory of the graph this was made from has a virtual name.
    pub fn to_virtual(&self, path: &CanonPath) -> String {
        let path = path.to_tool();
        self.find(&path).unwrap_or(path)
    }

    /// Anything that is not a virtual path is returned as it is.
    pub fn to_local(&self, path: &str) -> String {
        if let Some(rest) = path.strip_prefix("ws/") {
            return format!("{}/{rest}", self.workspace);
        }
        let external = path.strip_prefix("ext/").and_then(|rest| {
            let (at, rest) = rest.split_once('/')?;
            Some(format!("{}/{rest}", self.external.get(at.parse::<usize>().ok()?)?))
        });
        external.unwrap_or_else(|| path.to_owned())
    }

    /// All files of a configuration by virtual path.
    pub fn files(&self, graph: &BuildGraph) -> BTreeMap<String, CanonPath> {
        let sources =
            [&graph.sources, &graph.lib_files, &graph.c_sources, &graph.verilator_configs];
        let sources = sources.into_iter().flatten().map(|source| &source.path);
        let includes = graph.includes.iter().map(|include| &include.path);
        let runtime = graph.runtime_files.iter().map(|(_, path)| path);
        let all = sources.chain(includes).chain(runtime);
        all.map(|path| (self.to_virtual(path), path.clone())).collect()
    }
}
