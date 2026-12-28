//! Turns `ide.toml` plus any number of `.f` filelists into one [`BuildGraph`].
//!
//! Every tool is configured from that graph, so the linter, both simulators, Yosys and the
//! language servers cannot disagree about sources, include paths or defines.

mod facts;
mod filelist;
mod graph;
mod index;
mod lsp;
mod manifest;
mod roles;

pub use facts::FactsCache;
pub use filelist::{Filelist, Listing};
pub use graph::{BuildGraph, IncludedFile, KeyInputs, ResolveError, Role, Snapshot, SourceFile};
pub use index::{Instance, SourceIndex, UvmTest};
pub use lsp::{LspSync, ServerAction, standalone_language_servers, sync_language_servers};
pub use manifest::{
    CacheConfig, DefineValue, Harness, Manifest, Profile, Project, Regression, Schematic, Seeds,
    Sim, Sources, Uvm, Waves,
};

pub const MANIFEST_NAME: &str = "ide.toml";
pub const CACHE_DIR: &str = ".sv-cache";
