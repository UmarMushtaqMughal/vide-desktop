//! Changes `ide.toml` and `.f` filelists and leaves everything else in them as it was: comments,
//! order, quotes and line breaks.

use std::path::{Component, Path};
use toml_edit::{Array, DocumentMut, Item, TableLike, Value};

/// The lists of `[sources]` that hold files, in the order they are compiled.
const LISTS: [&str; 3] = ["files", "rtl", "tb"];

#[derive(Debug, thiserror::Error)]
#[error("ide.toml cannot be read: {0}")]
pub struct EditError(#[from] toml_edit::TomlError);

pub struct ManifestEditor(DocumentMut);

impl ManifestEditor {
    pub fn parse(text: &str) -> Result<Self, EditError> {
        Ok(Self(text.parse()?))
    }

    pub fn finish(self) -> String {
        self.0.to_string()
    }

    fn sources(&self) -> Option<&dyn TableLike> {
        self.0.get("sources")?.as_table_like()
    }

    fn sources_mut(&mut self) -> &mut dyn TableLike {
        let sources = self.0.entry("sources").or_insert_with(toml_edit::table);
        if !sources.is_table_like() {
            *sources = toml_edit::table();
        }
        sources.as_table_like_mut().expect("it was just made a table")
    }

    fn list(&self, name: &str) -> impl Iterator<Item = &str> {
        let array = self.sources().and_then(|sources| sources.get(name)?.as_array());
        array.into_iter().flatten().filter_map(Value::as_str)
    }

    fn list_mut(&mut self, name: &str) -> &mut Array {
        let item = self.sources_mut().entry(name).or_insert(toml_edit::value(Array::new()));
        if !item.is_array() {
            *item = toml_edit::value(Array::new());
        }
        item.as_array_mut().expect("it was just made an array")
    }

    /// Whether a file is in the manifest by its own name rather than through a pattern.
    pub fn names(&self, file: &str) -> bool {
        LISTS.iter().any(|list| self.list(list).any(|entry| is_same(entry, file)))
    }

    /// Whether a pattern of the manifest covers a file.
    pub fn covers(&self, file: &str) -> bool {
        let options = glob::MatchOptions {
            case_sensitive: !cfg!(windows),
            require_literal_separator: true,
            require_literal_leading_dot: false,
        };
        let is_covered = |entry: &str| {
            entry.contains(['*', '?', '['])
                && glob::Pattern::new(&clean(entry))
                    .is_ok_and(|pattern| pattern.matches_with(file, options))
        };
        LISTS.iter().any(|list| self.list(list).any(is_covered))
    }

    /// Adds a source next to its neighbours. A package goes before what may import it.
    pub fn add_file(&mut self, file: &str) {
        if self.names(file) || self.covers(file) {
            return;
        }
        let list = self.list_for(file);
        let is_package = |path: &str| {
            let stem = file_name(path).split('.').next().unwrap_or_default().to_lowercase();
            stem.ends_with("pkg") || stem.ends_with("package")
        };
        let is_file = |entry: &str| !entry.starts_with(['+', '-']);
        let is_neighbour =
            |entry: &str| is_file(entry) && directory(&clean(entry)) == directory(file);
        let entries: Vec<&str> = self.list(list).collect();
        let at = if is_package(file) {
            let last_package = entries.iter().rposition(|entry| is_package(entry));
            let first_file = entries.iter().position(|entry| is_file(entry));
            last_package.map(|at| at + 1).or(first_file).unwrap_or(entries.len())
        } else {
            let last_neighbour = entries.iter().rposition(|entry| is_neighbour(entry));
            last_neighbour.map_or(entries.len(), |at| at + 1)
        };
        insert(self.list_mut(list), at, file);
    }

    /// The list whose entries are closest to a file. Without any list, `files`.
    fn list_for(&self, file: &str) -> &'static str {
        let closeness = |list: &&'static str| {
            let shared = |entry: &str| {
                let entry = clean(entry);
                let pairs = directory(&entry).split('/').zip(directory(file).split('/'));
                pairs.take_while(|(a, b)| a == b && !a.is_empty()).count()
            };
            self.list(list).map(shared).max()
        };
        let present: Vec<&'static str> = LISTS
            .into_iter()
            .filter(|list| self.sources().is_some_and(|s| s.contains_key(list)))
            .collect();
        let best = present.iter().copied().max_by_key(|list| {
            let position = LISTS.iter().position(|name| name == list);
            (closeness(list), std::cmp::Reverse(position))
        });
        best.unwrap_or("files")
    }

    /// Takes a file out of all lists. Returns whether it was in one.
    pub fn remove_file(&mut self, file: &str) -> bool {
        self.edit_entries(&LISTS, |entry| is_same(entry, file).then_some(None))
    }

    /// Adjusts files, patterns and include directories after a file or directory has moved.
    pub fn rename(&mut self, old: &str, new: &str) -> bool {
        let move_path = |path: &str| {
            let path = clean(path);
            if is_same(&path, old) {
                return Some(new.to_owned());
            }
            let inside = path.get(..old.len()).filter(|start| is_same(start, old))?;
            path[inside.len()..].starts_with('/').then(|| format!("{new}{}", &path[old.len()..]))
        };
        let in_lists = self.edit_entries(&LISTS, |entry| {
            let (option, path) = split_option(entry);
            move_path(path).map(|path| Some(format!("{option}{path}")))
        });
        self.edit_entries(&["include_dirs"], |entry| move_path(entry).map(Some)) || in_lists
    }

    /// Changes each entry the function returns something for; `Some(None)` removes it.
    fn edit_entries(
        &mut self,
        lists: &[&str],
        edit: impl Fn(&str) -> Option<Option<String>>,
    ) -> bool {
        let mut is_changed = false;
        for list in lists {
            let edits: Vec<_> = self.list(list).map(&edit).enumerate().collect();
            // From the end, so that positions stay valid.
            for (at, edit) in edits.into_iter().rev() {
                let Some(edit) = edit else {
                    continue;
                };
                let array = self.list_mut(list);
                match edit {
                    Some(text) => replace(array, at, &text),
                    None => remove(array, at),
                }
                is_changed = true;
            }
        }
        is_changed
    }

    /// Returns whether it was missing.
    pub fn add_include_dir(&mut self, dir: &str) -> bool {
        if self.list("include_dirs").any(|entry| is_same(entry, dir)) {
            return false;
        }
        let end = self.list("include_dirs").count();
        insert(self.list_mut("include_dirs"), end, dir);
        true
    }

    pub fn remove_include_dir(&mut self, dir: &str) -> bool {
        self.edit_entries(&["include_dirs"], |entry| is_same(entry, dir).then_some(None))
    }

    pub fn top(&self) -> Option<&str> {
        self.0.get("project")?.get("top")?.as_str()
    }

    pub fn set_top(&mut self, top: &str) {
        self.set("project", "top", top);
    }

    /// Switches UVM on and makes `test` the test if there is none yet.
    pub fn enable_uvm(&mut self, test: Option<&str>) {
        self.set("uvm", "enabled", true);
        let has_test = self.0.get("uvm").and_then(|uvm| uvm.get("test")).is_some();
        if let Some(test) = test.filter(|_| !has_test) {
            self.set("uvm", "test", test);
        }
    }

    /// Sets an option such as `sim.engine`.
    pub fn set(&mut self, table: &str, key: &str, value: impl Into<Value>) {
        let table = self.0.entry(table).or_insert_with(toml_edit::table);
        let Some(table) = table.as_table_like_mut() else {
            return;
        };
        let mut value: Value = value.into();
        // The comment behind the old value stays.
        if let Some(old) = table.get(key).and_then(Item::as_value) {
            *value.decor_mut() = old.decor().clone();
        }
        table.insert(key, Item::Value(value));
    }
}

/// `+incdir+tb` gives `+incdir+` and `tb`.
fn split_option(entry: &str) -> (&str, &str) {
    let options = ["+incdir+", "-f ", "-F "];
    let option = options.into_iter().find(|option| entry.starts_with(option)).unwrap_or_default();
    entry.split_at(option.len())
}

/// Forward slashes, and nothing in front that means "here".
fn clean(path: &str) -> String {
    let path = path.replace('\\', "/");
    path.strip_prefix("./").unwrap_or(&path).trim_end_matches('/').to_owned()
}

fn is_same(a: &str, b: &str) -> bool {
    let (a, b) = (clean(a), clean(b));
    if cfg!(windows) { a.eq_ignore_ascii_case(&b) } else { a == b }
}

/// Everything before the last slash.
pub(crate) fn directory(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

pub(crate) fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// What stands before entry `at`, or before the closing bracket. TOML keeps a comment behind an
/// entry in front of the next one.
fn space_before(array: &Array, at: usize) -> String {
    let raw = match array.get(at) {
        Some(value) => value.decor().prefix(),
        None => Some(array.trailing()),
    };
    raw.and_then(|raw| raw.as_str()).unwrap_or_default().to_owned()
}

fn set_space_before(array: &mut Array, at: usize, space: String) {
    match array.get_mut(at) {
        Some(value) => value.decor_mut().set_prefix(space),
        None => array.set_trailing(space),
    }
}

/// Splits at the first line break: a comment on the line of the previous entry, and the rest.
fn split_line(space: &str) -> (&str, &str) {
    space.split_at(space.find('\n').unwrap_or(space.len()))
}

/// Without the indentation of the entry that follows.
fn without_indentation(space: &str) -> &str {
    space.rfind('\n').map_or("", |at| &space[..at])
}

fn insert(array: &mut Array, at: usize, text: &str) {
    let spaces: Vec<String> = (0..=array.len()).map(|at| space_before(array, at)).collect();
    let line_break = |space: &String| {
        let start = space.rfind('\n')?;
        Some(space[start..].to_owned())
    };
    let is_empty = array.is_empty();
    let indentation = match spaces[..array.len()].iter().find_map(line_break) {
        Some(indentation) => Some(indentation),
        // An empty list becomes one with a line for each file.
        None => is_empty.then(|| "\n  ".to_owned()),
    };
    let before = &spaces[at];
    let Some(indentation) = indentation else {
        // All on one line.
        array.insert_formatted(at, Value::from(text).decorated(if at == 0 { "" } else { " " }, ""));
        if at == 0 && array.len() > 1 {
            set_space_before(array, 1, " ".to_owned());
        }
        return;
    };
    let is_last = at == array.len();
    let (mine, next) = if is_last {
        // Comments at the end, such as an entry switched off, stay above the new one.
        let (kept, bracket) = before.split_at(before.rfind('\n').unwrap_or(before.len()));
        let bracket = if bracket.is_empty() { "\n" } else { bracket };
        (format!("{kept}{indentation}"), bracket.to_owned())
    } else {
        let (comment, rest) = split_line(before);
        (format!("{comment}{indentation}"), rest.to_owned())
    };
    array.insert_formatted(at, Value::from(text).decorated(mine, ""));
    set_space_before(array, at + 1, next);
    array.set_trailing_comma(true);
}

fn remove(array: &mut Array, at: usize) {
    let mine = space_before(array, at);
    let next = space_before(array, at + 1);
    array.remove(at);
    if !mine.contains(['\n', '#']) && !next.contains(['\n', '#']) {
        if at == 0 && !array.is_empty() {
            set_space_before(array, 0, mine);
        }
        return;
    }
    // The comment behind the entry goes with it. Those above it and behind the previous one stay.
    let (_, next_line) = split_line(&next);
    set_space_before(array, at, format!("{}{next_line}", without_indentation(&mine)));
}

fn replace(array: &mut Array, at: usize, text: &str) {
    if let Some(value) = array.get_mut(at) {
        let decor = value.decor().clone();
        *value = Value::from(text);
        *value.decor_mut() = decor;
    }
}

/// How a filelist refers to `file`, in the way it refers to a neighbour: with the same variables and
/// relative to the same place. `neighbour` is its text and the file it means.
pub(crate) fn filelist_entry(neighbour: (&str, &Path), base: &Path, file: &Path) -> String {
    let (written, meant) = neighbour;
    if meant.parent() == file.parent()
        && let (Some((directory, _)), Some(name)) =
            (written.rsplit_once(['/', '\\']), file.file_name())
    {
        let separator = written.as_bytes()[directory.len()] as char;
        return format!("{directory}{separator}{}", name.to_string_lossy());
    }
    relative_path(base, file)
}

/// `file` as seen from `base`, with forward slashes. Absolute when they share nothing.
pub(crate) fn relative_path(base: &Path, file: &Path) -> String {
    let same = |a: &Component, b: &Component| {
        if cfg!(windows) { a.as_os_str().eq_ignore_ascii_case(b.as_os_str()) } else { a == b }
    };
    let shared = base.components().zip(file.components()).take_while(|(a, b)| same(a, b)).count();
    if shared == 0 {
        return eda_core::to_tool_string(file);
    }
    let up = base.components().skip(shared).map(|_| "..".to_owned());
    let down =
        file.components().skip(shared).map(|part| part.as_os_str().to_string_lossy().into_owned());
    up.chain(down).collect::<Vec<_>>().join("/")
}

/// Puts an entry on a line of its own, below `after` (from 1) or at the end.
pub(crate) fn add_to_filelist(text: &str, after: Option<u32>, entry: &str) -> String {
    let line_break = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let entry =
        if entry.contains(char::is_whitespace) { format!("\"{entry}\"") } else { entry.to_owned() };
    let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
    let at = after.map_or(lines.len(), |line| line as usize).min(lines.len());
    let neighbour = after.and_then(|line| lines.get(line as usize - 1)).copied().unwrap_or("");
    let indentation = &neighbour[..neighbour.len() - neighbour.trim_start().len()];
    let continues = if neighbour.trim_end().ends_with('\\') { " \\" } else { "" };
    let mut added =
        format!("{}{entry}{continues}{line_break}", indentation.trim_end_matches(['\r', '\n']));
    if at > 0 && !lines[at - 1].ends_with('\n') {
        added = format!("{line_break}{}", added.trim_end_matches(['\r', '\n']));
    }
    lines.insert(at, &added);
    lines.concat()
}

/// Replaces an entry, or removes it with `None`. Returns `None` when the line does not have it.
pub(crate) fn change_in_filelist(
    text: &str,
    line: u32,
    old: &str,
    new: Option<&str>,
) -> Option<String> {
    let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
    let at = line as usize - 1;
    let present = *lines.get(at)?;
    let start = present.find(old)?;
    let (mut before, mut after) = (&present[..start], &present[start + old.len()..]);
    let changed = match new {
        Some(new) => {
            let is_quoted = before.ends_with('"');
            let needs_quotes = new.contains(char::is_whitespace) && !is_quoted;
            let quote = if needs_quotes { "\"" } else { "" };
            format!("{before}{quote}{new}{quote}{after}")
        }
        None => {
            if before.ends_with('"') && after.starts_with('"') {
                before = &before[..before.len() - 1];
                after = &after[1..];
            }
            let rest = format!("{}{}", before.trim(), after.trim());
            let is_nothing_left = ["", "\\"].contains(&rest.as_str())
                || rest.starts_with("//")
                || rest.starts_with('#');
            if is_nothing_left {
                String::new()
            } else {
                format!("{before}{}", after.trim_start_matches(' '))
            }
        }
    };
    lines[at] = &changed;
    Some(lines.concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"# My chip
[project]
name = "chip"
top = "tb_top"  # the testbench

[sources]
files = [
  "rtl/chip_pkg.sv",  # types first
  # The arithmetic:
  "rtl/alu.sv",       # carries the bug
  "rtl/fifo.sv",
  "tb/tb_top.sv",     # last
  # "tb/old.sv",
]
include_dirs = ["tb", "rtl/include"]
defines = { WIDTH = 8 }
"#;

    fn edited(edit: impl FnOnce(&mut ManifestEditor)) -> String {
        let mut editor = ManifestEditor::parse(MANIFEST).unwrap();
        edit(&mut editor);
        editor.finish()
    }

    /// The lines that are only in one of the two texts.
    fn difference(new: &str) -> Vec<String> {
        let gone = MANIFEST.lines().filter(|line| !new.lines().any(|other| other == *line));
        let come = new.lines().filter(|line| !MANIFEST.lines().any(|other| other == *line));
        gone.map(|line| format!("-{line}")).chain(come.map(|line| format!("+{line}"))).collect()
    }

    #[test]
    fn an_untouched_manifest_is_written_as_it_was() {
        assert_eq!(edited(|_| {}), MANIFEST);
        assert_eq!(edited(|editor| editor.add_file("rtl/alu.sv")), MANIFEST, "already there");
        assert_eq!(edited(|editor| editor.add_file("rtl\\ALU.sv")), MANIFEST);
    }

    #[test]
    fn a_new_file_goes_next_to_its_neighbours() {
        let text = edited(|editor| editor.add_file("rtl/mul.sv"));
        assert_eq!(difference(&text), ["+  \"rtl/mul.sv\","]);
        assert!(
            text.contains("\"rtl/fifo.sv\",\n  \"rtl/mul.sv\",\n  \"tb/tb_top.sv\",     # last")
        );
        let text = edited(|editor| editor.add_file("rtl/bus_pkg.sv"));
        assert_eq!(difference(&text), ["+  \"rtl/bus_pkg.sv\","]);
        assert!(text.contains("# types first\n  \"rtl/bus_pkg.sv\",\n  # The arithmetic:"));
        let text = edited(|editor| editor.add_file("sim/other.sv"));
        assert_eq!(difference(&text), ["+  \"sim/other.sv\","]);
        assert!(text.contains("# \"tb/old.sv\",\n  \"sim/other.sv\",\n]"));
    }

    #[test]
    fn a_removed_file_takes_only_its_own_comment_along() {
        let text = edited(|editor| assert!(editor.remove_file("rtl/alu.sv")));
        assert_eq!(difference(&text), ["-  \"rtl/alu.sv\",       # carries the bug"]);
        let text = edited(|editor| assert!(editor.remove_file("tb/tb_top.sv")));
        assert_eq!(difference(&text), ["-  \"tb/tb_top.sv\",     # last"]);
        let text = edited(|editor| assert!(editor.remove_file("rtl/chip_pkg.sv")));
        assert_eq!(difference(&text), ["-  \"rtl/chip_pkg.sv\",  # types first"]);
        assert_eq!(edited(|editor| assert!(!editor.remove_file("rtl/none.sv"))), MANIFEST);
    }

    #[test]
    fn a_renamed_directory_moves_everything_in_it() {
        let text = edited(|editor| assert!(editor.rename("tb", "bench")));
        assert_eq!(
            difference(&text),
            [
                "-  \"tb/tb_top.sv\",     # last",
                "-include_dirs = [\"tb\", \"rtl/include\"]",
                "+  \"bench/tb_top.sv\",     # last",
                "+include_dirs = [\"bench\", \"rtl/include\"]",
            ]
        );
        let text = edited(|editor| assert!(editor.rename("rtl/fifo.sv", "rtl/queue.sv")));
        assert_eq!(difference(&text), ["-  \"rtl/fifo.sv\",", "+  \"rtl/queue.sv\","]);
    }

    #[test]
    fn settings_keep_their_comments() {
        let text = edited(|editor| {
            editor.set_top("alu_tb");
            editor.enable_uvm(Some("smoke"));
            assert!(editor.add_include_dir("verif"));
            assert!(!editor.add_include_dir("tb"));
        });
        assert_eq!(
            difference(&text),
            [
                "-top = \"tb_top\"  # the testbench",
                "-include_dirs = [\"tb\", \"rtl/include\"]",
                "+top = \"alu_tb\"  # the testbench",
                "+include_dirs = [\"tb\", \"rtl/include\", \"verif\"]",
                "+[uvm]",
                "+enabled = true",
                "+test = \"smoke\"",
            ]
        );
    }

    #[test]
    fn separate_lists_patterns_and_new_lists() {
        let mut editor = ManifestEditor::parse(
            "[sources]\nrtl = [\"rtl/pkg.sv\", \"rtl/**/*.sv\"]\ntb = [\"+incdir+tb\", \"tb/top.sv\"]\n",
        )
        .unwrap();
        assert!(editor.covers("rtl/deep/x.sv") && !editor.covers("tb/x.sv"));
        editor.add_file("rtl/deep/x.sv");
        editor.add_file("tb/agent.sv");
        assert!(editor.rename("tb", "bench"));
        assert_eq!(
            editor.finish(),
            "[sources]\nrtl = [\"rtl/pkg.sv\", \"rtl/**/*.sv\"]\n\
             tb = [\"+incdir+bench\", \"bench/top.sv\", \"bench/agent.sv\"]\n"
        );

        let mut editor =
            ManifestEditor::parse("[project]\ntop = \"a\"\n\n[sources]\nfiles = []\n").unwrap();
        editor.add_file("rtl/a.sv");
        editor.add_file("rtl/b.sv");
        assert_eq!(
            editor.finish(),
            "[project]\ntop = \"a\"\n\n[sources]\nfiles = [\n  \"rtl/a.sv\",\n  \"rtl/b.sv\",\n]\n"
        );
        let mut editor =
            ManifestEditor::parse("[sources]\nfiles = [\"a.sv\", \"b.sv\"]\n").unwrap();
        assert!(editor.remove_file("a.sv"));
        assert_eq!(editor.finish(), "[sources]\nfiles = [\"b.sv\"]\n");
    }

    #[test]
    fn filelists_keep_their_style() {
        let list = "// sources\r\n+incdir+inc\r\n  $RTL/a.sv  // first\r\n  \"my dir/b.sv\"\r\n";
        assert_eq!(
            add_to_filelist(list, Some(3), "$RTL/c.sv"),
            "// sources\r\n+incdir+inc\r\n  $RTL/a.sv  // first\r\n  $RTL/c.sv\r\n  \"my dir/b.sv\"\r\n"
        );
        assert_eq!(add_to_filelist("a.sv", None, "b c.sv"), "a.sv\n\"b c.sv\"");
        assert_eq!(add_to_filelist("a.sv \\\nb.sv\n", Some(1), "c.sv"), "a.sv \\\nc.sv \\\nb.sv\n");
        assert_eq!(
            change_in_filelist(list, 3, "$RTL/a.sv", Some("$RTL/z.sv")).unwrap(),
            list.replace("a.sv", "z.sv")
        );
        assert_eq!(
            change_in_filelist(list, 4, "my dir/b.sv", None).unwrap(),
            "// sources\r\n+incdir+inc\r\n  $RTL/a.sv  // first\r\n"
        );
        assert_eq!(
            change_in_filelist(list, 3, "$RTL/a.sv", None).unwrap(),
            list.replace("  $RTL/a.sv  // first\r\n", "")
        );
        assert_eq!(change_in_filelist("a.sv b.sv c.sv\n", 1, "b.sv", None).unwrap(), "a.sv c.sv\n");
        assert_eq!(change_in_filelist(list, 2, "a.sv", None), None);
    }

    #[test]
    fn filelist_entries_are_written_like_their_neighbours() {
        let (base, dir) = (Path::new("/w/sim"), Path::new("/w/rtl"));
        let entry =
            |written, file| filelist_entry((written, &dir.join("a.sv")), base, Path::new(file));
        assert_eq!(entry("$RTL/a.sv", "/w/rtl/b.sv"), "$RTL/b.sv");
        assert_eq!(entry("..\\rtl\\a.sv", "/w/rtl/b.sv"), "..\\rtl\\b.sv");
        assert_eq!(entry("../rtl/a.sv", "/w/tb/b.sv"), "../tb/b.sv");
        assert_eq!(entry("../rtl/a.sv", "/w/sim/b.sv"), "b.sv");
    }
}
