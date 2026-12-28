//! `.sv-cache/builds/<key>`: finished executables, limited in size, oldest use first out.

use crate::SimError;
use eda_core::{BuildKey, Diagnostic, SimEngine, space_free_alias, to_tool_string};
use eda_manifest::BuildGraph;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const ENTRY: &str = "entry.json";
const LAST_USED: &str = "last_used";
/// Verilator adds file names of up to about 130 characters, and MinGW programs stop at 260.
const LONGEST_WORK_DIR: usize = 100;

pub struct BuildCache {
    /// Free of whitespace, because GNU make cannot build anywhere else.
    dir: PathBuf,
    max_bytes: u64,
    keep_intermediates: bool,
}

/// One finished build.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub key: BuildKey,
    pub engine: SimEngine,
    pub profile: String,
    program: String,
    program_blake3: String,
    pub bytes: u64,
    pub build_seconds: f64,
    /// Repeated on a cache hit, so the Problems panel does not lose them.
    pub diagnostics: Vec<Diagnostic>,
    #[serde(skip)]
    dir: PathBuf,
}

impl Entry {
    pub fn program(&self) -> PathBuf {
        self.dir.join(&self.program)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

/// What is known about a build once it has succeeded.
pub(crate) struct FinishedBuild<'a> {
    pub key: BuildKey,
    pub engine: SimEngine,
    pub profile: String,
    /// Relative to the build directory.
    pub program: &'a str,
    pub build_time: Duration,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheUsage {
    pub builds: usize,
    pub build_bytes: u64,
    pub object_bytes: u64,
    pub run_bytes: u64,
    pub limit_bytes: u64,
}

/// A build in progress. Dropping it without committing removes it.
///
/// Builds always happen in the same few directories and are renamed afterwards. A precompiled
/// header records the absolute path of its source, so an object cache filled in one directory is
/// only valid for builds in that directory. With a fresh name per build, the second build of a
/// project fails with "could not find file referenced by AST file".
pub(crate) struct Stage {
    dir: PathBuf,
    committed: bool,
    /// Held until the slot is free again, also when this process dies.
    _lock: std::fs::File,
}

impl Stage {
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn tool_path(&self, name: &str) -> String {
        to_tool_string(self.dir.join(name))
    }

    pub fn write(&self, name: &str, text: &str) -> io::Result<()> {
        std::fs::write(self.dir.join(name), text)
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if !self.committed {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

impl BuildCache {
    pub fn open(graph: &BuildGraph) -> Result<Self, SimError> {
        let wanted = graph.cache_dir();
        std::fs::create_dir_all(&wanted)?;
        let dir = work_dir(&wanted).ok_or_else(|| SimError::NoWorkDir(wanted.clone()))?;
        std::fs::create_dir_all(dir.join("builds"))?;
        let config = &graph.manifest.cache;
        let cache = Self {
            dir,
            max_bytes: (config.max_size_gb.max(0.0) * 1e9) as u64,
            keep_intermediates: config.keep_intermediates,
        };
        cache.remove_trash();
        Ok(cache)
    }

    /// Where builds are kept. Inside the workspace unless its path is unusable for make.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Builds get three quarters of the limit and compiler objects the rest.
    fn build_limit(&self) -> u64 {
        self.max_bytes / 4 * 3
    }

    pub(crate) fn object_limit(&self) -> u64 {
        (self.max_bytes / 4).max(1)
    }

    pub(crate) fn object_dir(&self) -> PathBuf {
        self.dir.join("objects")
    }

    /// Stands in for the user's home, which some tools insist on.
    pub(crate) fn home(&self) -> io::Result<PathBuf> {
        let home = self.dir.join("home");
        std::fs::create_dir_all(&home)?;
        Ok(home)
    }

    fn builds(&self) -> PathBuf {
        self.dir.join("builds")
    }

    /// `None` when there is no such build or its executable is damaged.
    pub fn lookup(&self, key: &BuildKey) -> Option<Entry> {
        let dir = self.builds().join(key.dir_name());
        let mut entry: Entry =
            serde_json::from_slice(&std::fs::read(dir.join(ENTRY)).ok()?).ok()?;
        entry.dir = dir;
        let program = std::fs::read(entry.program()).ok()?;
        if entry.key != *key || blake3::hash(&program).to_hex().as_str() != entry.program_blake3 {
            return None;
        }
        touch(&entry.dir);
        Some(entry)
    }

    /// Claims the first free slot. One build at a time is the normal case and always gets the same
    /// one, which is what makes the object cache effective.
    pub(crate) fn stage(&self) -> io::Result<Stage> {
        for slot in 0.. {
            let lock = std::fs::File::create(self.builds().join(format!(".slot-{slot}.lock")))?;
            match lock.try_lock() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) => continue,
                Err(std::fs::TryLockError::Error(error)) => return Err(error),
            }
            let dir = self.builds().join(format!(".slot-{slot}"));
            // Left behind by a build that was killed.
            if dir.exists() {
                std::fs::remove_dir_all(&dir)?;
            }
            std::fs::create_dir(&dir)?;
            return Ok(Stage { dir, committed: false, _lock: lock });
        }
        unreachable!("there is always a further slot")
    }

    /// Publishes a finished build with one rename, so an interrupted build is never mistaken for a
    /// finished one, and then makes room.
    pub(crate) fn commit(&self, mut stage: Stage, build: FinishedBuild<'_>) -> io::Result<Entry> {
        let FinishedBuild { key, engine, profile, program, build_time, diagnostics } = build;
        if !self.keep_intermediates {
            remove_intermediates(&stage.dir, program)?;
        }
        let content = std::fs::read(stage.dir.join(program))?;
        let entry = Entry {
            key,
            engine,
            profile,
            program: program.to_owned(),
            program_blake3: blake3::hash(&content).to_hex().to_string(),
            bytes: directory_size(&stage.dir),
            build_seconds: build_time.as_secs_f64(),
            diagnostics,
            dir: self.builds().join(key.dir_name()),
        };
        std::fs::write(stage.dir.join(ENTRY), serde_json::to_vec_pretty(&entry)?)?;
        touch(&stage.dir);
        if entry.dir.exists() && self.lookup(&key).is_none() {
            std::fs::remove_dir_all(&entry.dir)?;
        }
        match std::fs::rename(&stage.dir, &entry.dir) {
            Ok(()) => stage.committed = true,
            // Another process finished the same build first. Its result is as good.
            Err(_) if self.lookup(&key).is_some() => {}
            Err(error) => return Err(error),
        }
        self.evict(&key);
        Ok(entry)
    }

    /// Removes the least recently used builds until the rest fits. `keep` stays even if it alone is
    /// too large.
    fn evict(&self, keep: &BuildKey) {
        let mut builds: Vec<(SystemTime, u64, PathBuf)> = self
            .entries()
            .into_iter()
            .filter(|entry| entry.key != *keep)
            .map(|entry| (last_used(&entry.dir), entry.bytes, entry.dir))
            .collect();
        builds.sort();
        let kept = directory_size(&self.builds().join(keep.dir_name()));
        let mut total: u64 = kept + builds.iter().map(|(_, bytes, _)| bytes).sum::<u64>();
        for (_, bytes, dir) in builds {
            if total <= self.build_limit() {
                break;
            }
            // Renaming fails while the executable runs, so a build in use is left alone.
            let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let trash = dir.with_file_name(format!(".trash-{name}"));
            if std::fs::rename(&dir, &trash).is_ok() {
                let _ = std::fs::remove_dir_all(&trash);
                total -= bytes;
            }
        }
    }

    pub fn entries(&self) -> Vec<Entry> {
        let dirs = std::fs::read_dir(self.builds()).into_iter().flatten().flatten();
        dirs.filter_map(|dir| {
            let dir = dir.path();
            let text = std::fs::read(dir.join(ENTRY)).ok()?;
            let entry: Entry = serde_json::from_slice(&text).ok()?;
            (dir.file_name()?.to_str()? == entry.key.dir_name()).then_some(Entry { dir, ..entry })
        })
        .collect()
    }

    pub fn usage(&self, graph: &BuildGraph) -> CacheUsage {
        let entries = self.entries();
        CacheUsage {
            builds: entries.len(),
            build_bytes: entries.iter().map(|entry| entry.bytes).sum(),
            object_bytes: directory_size(&self.object_dir()),
            run_bytes: directory_size(&graph.cache_dir().join("runs")),
            limit_bytes: self.max_bytes,
        }
    }

    /// Evicted builds whose removal was interrupted.
    fn remove_trash(&self) {
        for dir in std::fs::read_dir(self.builds()).into_iter().flatten().flatten() {
            if dir.file_name().to_string_lossy().starts_with(".trash-") {
                let _ = std::fs::remove_dir_all(dir.path());
            }
        }
    }
}

/// Names the workspace a directory below `%ProgramData%` belongs to.
const OWNER: &str = "workspace.txt";

fn work_dir(wanted: &Path) -> Option<PathBuf> {
    let fits = |dir: &PathBuf| dir.as_os_str().len() <= LONGEST_WORK_DIR;
    if let Some(dir) = space_free_alias(wanted).filter(fits) {
        return Some(dir);
    }
    // One directory per workspace on the system drive, writable without elevation.
    let shared = PathBuf::from(std::env::var_os("ProgramData")?).join(eda_product::ID);
    remove_orphans(&shared);
    let owner = wanted.to_string_lossy();
    let dir = shared.join(&blake3::hash(owner.as_bytes()).to_hex().as_str()[..16]);
    std::fs::create_dir_all(&dir).ok()?;
    std::fs::write(dir.join(OWNER), owner.as_bytes()).ok()?;
    space_free_alias(&dir)
}

/// Caches of workspaces that no longer exist.
fn remove_orphans(shared: &Path) {
    for dir in std::fs::read_dir(shared).into_iter().flatten().flatten() {
        let dir = dir.path();
        if let Ok(owner) = std::fs::read_to_string(dir.join(OWNER))
            && !Path::new(&owner).exists()
        {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// What is worth keeping besides the executable. For a UVM testbench the generated C++ and the
/// objects are about 450 MB, the executable 30 MB; `ccache` already holds the objects.
fn remove_intermediates(dir: &Path, program: &str) -> io::Result<()> {
    const KEPT: &[&str] = &["f", "sv", "vlt", "log"];
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let extension = path.extension().unwrap_or_default().to_string_lossy().into_owned();
        if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(&path)?;
        } else if entry.file_name() != program && !KEPT.contains(&extension.as_str()) {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}

fn touch(dir: &Path) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let _ = std::fs::write(dir.join(LAST_USED), now.to_string());
}

fn last_used(dir: &Path) -> SystemTime {
    let nanos = std::fs::read_to_string(dir.join(LAST_USED)).ok().and_then(|t| t.parse().ok());
    UNIX_EPOCH + Duration::from_nanos(nanos.unwrap_or(0))
}

fn directory_size(dir: &Path) -> u64 {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .flatten()
        .filter(|entry| entry.file_type().is_file())
        .filter_map(|entry| Some(entry.metadata().ok()?.len()))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use eda_core::FramedHasher;

    fn cache(max_bytes: u64) -> (tempfile::TempDir, BuildCache) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("builds")).unwrap();
        let cache =
            BuildCache { dir: dir.path().to_path_buf(), max_bytes, keep_intermediates: false };
        (dir, cache)
    }

    fn key(name: &str) -> BuildKey {
        FramedHasher::new(name).finish()
    }

    fn build(cache: &BuildCache, name: &str, bytes: usize) -> Entry {
        let stage = cache.stage().unwrap();
        std::fs::write(stage.dir().join("Vtop.exe"), vec![b'x'; bytes]).unwrap();
        stage.write("Vtop.cpp", "generated").unwrap();
        stage.write("resolved.f", "a.sv").unwrap();
        let build = FinishedBuild {
            key: key(name),
            engine: SimEngine::Verilator,
            profile: "fast".into(),
            program: "Vtop.exe",
            build_time: Duration::from_secs(1),
            diagnostics: Vec::new(),
        };
        cache.commit(stage, build).unwrap()
    }

    #[test]
    fn a_committed_build_is_found_and_trimmed() {
        let (_dir, cache) = cache(1 << 30);
        assert!(cache.lookup(&key("a")).is_none());
        let entry = build(&cache, "a", 100);
        assert!(entry.program().exists());
        assert!(entry.dir().join("resolved.f").exists());
        assert!(!entry.dir().join("Vtop.cpp").exists());
        assert_eq!(cache.lookup(&key("a")).unwrap().program(), entry.program());
    }

    #[test]
    fn an_abandoned_stage_leaves_nothing_behind() {
        let (_dir, cache) = cache(1 << 30);
        let dir = cache.stage().unwrap().dir().to_path_buf();
        assert!(!dir.exists());
        assert!(cache.lookup(&key("a")).is_none());
        assert_eq!(cache.entries().len(), 0);
    }

    #[test]
    fn builds_reuse_one_directory_unless_they_overlap() {
        let (_dir, cache) = cache(1 << 30);
        let first = cache.stage().unwrap();
        let second = cache.stage().unwrap();
        assert_ne!(first.dir(), second.dir());
        let name = first.dir().to_path_buf();
        drop(first);
        assert_eq!(cache.stage().unwrap().dir(), name);
        drop(second);
        // A killed build leaves files behind; the next one must not see them.
        std::fs::create_dir(&name).unwrap();
        std::fs::write(name.join("stale.o"), "").unwrap();
        let stage = cache.stage().unwrap();
        assert_eq!(stage.dir(), name);
        assert_eq!(std::fs::read_dir(stage.dir()).unwrap().count(), 0);
    }

    #[test]
    fn a_damaged_executable_is_a_miss_and_can_be_rebuilt() {
        let (_dir, cache) = cache(1 << 30);
        let entry = build(&cache, "a", 100);
        std::fs::write(entry.program(), "truncated").unwrap();
        assert!(cache.lookup(&key("a")).is_none());
        build(&cache, "a", 100);
        assert!(cache.lookup(&key("a")).is_some());
    }

    #[test]
    fn the_least_recently_used_build_goes_first() {
        // Three quarters of 48 000 bytes hold three builds of 10 000 bytes, but not four.
        let (_dir, cache) = cache(48_000);
        let pause = || std::thread::sleep(Duration::from_millis(5));
        for name in ["a", "b", "c"] {
            build(&cache, name, 10_000);
            pause();
        }
        assert!(cache.lookup(&key("a")).is_some(), "using `a` makes `b` the oldest");
        pause();
        build(&cache, "d", 10_000);
        let present: Vec<_> =
            ["a", "b", "c", "d"].iter().filter(|name| cache.lookup(&key(name)).is_some()).collect();
        assert_eq!(present, [&"a", &"c", &"d"]);
        build(&cache, "huge", 60_000);
        assert!(cache.lookup(&key("huge")).is_some(), "the newest build always stays");
        assert_eq!(cache.entries().len(), 1);
    }
}
