//! SystemVerilog as a language Zed is born with: grammar, highlighting, outline, indentation,
//! snippets and formatting. Nothing is downloaded. The same goes for the project file `ide.toml`.
//!
//! Zed refuses an extension's language, grammar and servers when built-in ones have the same name,
//! so the *Verilog* extension cannot replace any of this.

use crate::lsp;
use eda_manifest::CACHE_DIR;
use futures::FutureExt as _;
use gpui::{App, UpdateGlobal as _};
use language::{LanguageConfig, LanguageQueries, LanguageRegistry, LoadedLanguage};
use language::{QueryFile, QueryFileContents};
use settings::{
    FormatOnSave, Formatter, FormatterList, LanguageServerFormatterSpecifier, SettingsStore,
};
use snippet_provider::SnippetRegistry;
use std::path::Path;
use std::sync::Arc;
use util::ResultExt as _;

pub const NAME: &str = "SystemVerilog";

const SNIPPETS: &str = include_str!("../languages/systemverilog/snippets.json");

macro_rules! bundled {
    ($directory:literal, $($kind:ident: $file:literal),* $(,)?) => {
        Bundled {
            config: include_str!(concat!("../languages/", $directory, "/config.toml")),
            queries: &[$(
                (QueryFile::$kind, include_str!(concat!("../languages/", $directory, "/", $file)))
            ),*],
        }
    };
}

/// The content of a directory in `languages`.
#[derive(Clone, Copy)]
struct Bundled {
    config: &'static str,
    queries: &'static [(QueryFile, &'static str)],
}

const SYSTEMVERILOG: Bundled = bundled![
    "systemverilog",
    Highlights: "highlights.scm",
    Brackets: "brackets.scm",
    Outline: "outline.scm",
    Indents: "indents.scm",
    Injections: "injections.scm",
    Overrides: "overrides.scm",
    TextObjects: "textobjects.scm",
];

const MANIFEST: Bundled = bundled![
    "manifest",
    Highlights: "highlights.scm",
    Brackets: "brackets.scm",
    Outline: "outline.scm",
    Indents: "indents.scm",
    Overrides: "overrides.scm",
];

impl Bundled {
    fn config(self) -> LanguageConfig {
        LanguageConfig::from_toml(self.config).expect("the bundled configuration is valid")
    }

    fn queries(self) -> LanguageQueries {
        let files = self.queries.iter();
        LanguageQueries::from_files(
            files.map(|(kind, text)| QueryFileContents::new(*kind, (*text).into())),
        )
    }
}

pub fn init(languages: &Arc<LanguageRegistry>, cx: &mut App) {
    languages.register_native_grammars([
        ("systemverilog", tree_sitter_systemverilog::LANGUAGE),
        // Not `toml`, which is the name an extension uses for its own.
        ("ide_toml", tree_sitter_toml_ng::LANGUAGE),
    ]);
    register(languages, SYSTEMVERILOG);
    register(languages, MANIFEST);
    lsp::init(languages, cx);
    set_defaults(cx);
    if let Some(snippets) = SnippetRegistry::try_global(cx) {
        snippets.register_snippets(Path::new("systemverilog.json"), SNIPPETS).log_err();
    }
}

fn register(languages: &Arc<LanguageRegistry>, bundled: Bundled) {
    let config = bundled.config();
    languages.register_language(
        config.name.clone(),
        config.grammar.clone(),
        config.matcher.clone(),
        config.hidden,
        None,
        Arc::new(move || {
            let config = config.clone();
            async move {
                Ok(LoadedLanguage {
                    config,
                    queries: bundled.queries(),
                    context_provider: None,
                    toolchain_provider: None,
                    manifest_name: None,
                })
            }
            .boxed()
        }),
    );
}

/// Changes Zed's defaults for the language. The user's settings still win.
fn set_defaults(cx: &mut App) {
    SettingsStore::update_global(cx, |store, cx| {
        store.update_default_settings(cx, |content| {
            // Thousands of generated files that nobody wants to find in a search.
            let hidden = format!("**/{CACHE_DIR}");
            let excluded =
                &mut content.project.worktree.file_scan_exclusions.get_or_insert_default().0;
            if !excluded.contains(&hidden) {
                excluded.push(hidden);
            }

            let languages = &mut content.project.all_languages.languages.0;
            let defaults = languages.entry(NAME.into()).or_default();
            // Words of the file are offered from the fourth letter on. With three, Enter after `end`
            // would insert `endmodule`.
            defaults.completions.get_or_insert_default().words_min_length = Some(4);
            // No "...": servers of an extension would look for programs on the PATH or download
            // them.
            defaults.language_servers = Some(vec![lsp::VERIBLE.name.into(), lsp::SVLS.name.into()]);
            // Like Zed does for C: a formatter with strong opinions should not touch a repository
            // unasked.
            defaults.format_on_save = Some(FormatOnSave::Off);
            // Not `verible-verilog-format`: Zed gives a program LF only, and the file would lose its
            // CRLF. The server formats in the same way, a selection as well, and not before the
            // folder is trusted.
            let server =
                LanguageServerFormatterSpecifier::Specific { name: lsp::VERIBLE.name.into() };
            defaults.formatter = Some(FormatterList::Vec(vec![Formatter::LanguageServer(server)]));
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, Entity, TestAppContext};
    use language::{AutoindentMode, Buffer, Language};
    use pretty_assertions::assert_eq;

    fn with_queries(bundled: Bundled, language: Language) -> Arc<Language> {
        Arc::new(language.with_queries(bundled.queries()).expect("the queries fit the grammar"))
    }

    fn systemverilog() -> Arc<Language> {
        let grammar = tree_sitter_systemverilog::LANGUAGE.into();
        with_queries(SYSTEMVERILOG, Language::new(SYSTEMVERILOG.config(), Some(grammar)))
    }

    fn manifest() -> Arc<Language> {
        let grammar = tree_sitter_toml_ng::LANGUAGE.into();
        with_queries(MANIFEST, Language::new(MANIFEST.config(), Some(grammar)))
    }

    fn init_settings(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut store = SettingsStore::test(cx);
            // Zed does this when it loads the language.
            store.update_default_settings(cx, |content| {
                let languages = &mut content.project.all_languages.languages.0;
                languages.entry(NAME.into()).or_default().tab_size =
                    SYSTEMVERILOG.config().tab_size;
            });
            cx.set_global(store);
        });
    }

    const FORMATTED: &str = r#"package shapes_pkg;
  typedef enum logic [1:0] {
    IDLE,
    BUSY
  } state_e;

  virtual class shape extends uvm_object;
    rand bit [7:0] width;
    constraint positive_c {
      width > 0;
    }
    function new(string name = "shape");
      super.new(name);
    endfunction
    task draw();
      foreach (points[i]) begin
        $display("%0d", points[i]);
      end
    endtask
  endclass
endpackage

module counter #(
  parameter int WIDTH = 8
) (
  input logic clk,
  output logic [WIDTH-1:0] count
);
  always_ff @(posedge clk or negedge rst_n) begin
    if (!rst_n) begin
      count <= '0;
    end else begin
      case (state)
        IDLE: begin
          count <= count + 1'b1;
        end
        default: count <= '0;
      endcase
    end
  end

  generate
    for (genvar i = 0; i < WIDTH; i++) begin : g_bits
      assign mirror[i] = count[i];
    end
  endgenerate

  initial begin
    fork
      drive();
      watch();
    join_none
  end

  sub u_sub (
    .clk(clk),
    .count(count)
  );
endmodule
"#;

    #[gpui::test]
    fn a_flat_file_gets_its_indentation_back(cx: &mut TestAppContext) {
        init_settings(cx);
        let flat: String =
            FORMATTED.lines().map(|line| format!("{}\n", line.trim_start())).collect();
        let buffer = cx.new(|cx| Buffer::local("", cx).with_language(systemverilog(), cx));
        buffer.update(cx, |buffer, cx| {
            buffer.edit([(0..0, flat)], Some(AutoindentMode::EachLine), cx);
        });
        cx.run_until_parked();
        assert_eq!(without_trailing_space(&buffer, cx), FORMATTED);
    }

    /// Types a text into an empty file as a person does, with Enter after each line and without the
    /// indentation, and gives back what is in the file then.
    fn typed(text: &str, cx: &mut TestAppContext) -> String {
        init_settings(cx);
        let buffer = cx.new(|cx| Buffer::local("", cx).with_language(systemverilog(), cx));
        let insert = |text: String, cx: &mut TestAppContext| {
            buffer.update(cx, |buffer, cx| {
                let end = buffer.len();
                buffer.edit([(end..end, text)], Some(AutoindentMode::EachLine), cx);
            });
            cx.run_until_parked();
        };
        for (at, line) in text.lines().enumerate() {
            if at > 0 {
                // The editor begins a line with the indentation of the one before.
                let all = buffer.read_with(cx, |buffer, _| buffer.text());
                let last = all.lines().last().unwrap_or_default();
                let indentation = &last[..last.len() - last.trim_start().len()];
                insert(format!("\n{indentation}"), cx);
            }
            for character in line.trim_start().chars() {
                insert(character.to_string(), cx);
            }
        }
        without_trailing_space(&buffer, cx)
    }

    /// Zed indents empty lines as well.
    fn without_trailing_space(buffer: &Entity<Buffer>, cx: &TestAppContext) -> String {
        let text = buffer.read_with(cx, |buffer, _| buffer.text());
        text.lines().map(|line| format!("{}\n", line.trim_end())).collect()
    }

    #[gpui::test]
    fn blocks_are_indented_while_they_are_typed(cx: &mut TestAppContext) {
        let text = r#"package types_pkg;
  typedef enum logic {
    IDLE,
    BUSY
  } state_e;
endpackage

module accumulator #(
  parameter int W = 8
) (
  input logic clk,
  output logic [W:0] total
);
  always_ff @(posedge clk or negedge rst_n) begin
    if (!rst_n) total <= '0;
    else begin
      total <= a + b;
      if (a) begin : inner
        count <= 0;
      end else begin
        count <= 1;
        last <= a;
      end
    end
  end

  always_comb begin
    case (state)
      IDLE: begin
        next = BUSY;
      end
      default: next = IDLE;
    endcase
    y = 1;
  end

  initial begin
    fork
      drive();
      watch();
    join_none
    for (int i = 0; i < 4; i++) begin
      @(posedge clk);
    end
  end

  fifo #(
    .W(W)
  ) u_fifo (
    .clk(clk)
  );
endmodule
"#;
        assert_eq!(typed(text, cx), text);
    }

    #[gpui::test]
    fn single_statements_are_indented_while_they_are_typed(cx: &mut TestAppContext) {
        let text = r#"module m;
  always_ff @(posedge clk)
    q <= d;

  always_comb
    y = a;

  always_comb begin
    if (a)
      x = 1;
    else if (b)
      x = 2;
    else
      x = 3;
    for (int i = 0; i < 4; i++)
      y[i] = x;
    if (c) begin
      z = 1;
    end
    else begin
      z = 2;
    end
    w = 1;
  end

  initial
    clk = 0;
endmodule
"#;
        assert_eq!(typed(text, cx), text);
    }

    #[gpui::test]
    fn classes_are_indented_while_they_are_typed(cx: &mut TestAppContext) {
        let text = r#"class packet extends uvm_sequence_item;
  rand bit [7:0] data;
  extern function int size();
  constraint small_c {
    data < 8;
  }

  function new(string name = "packet");
    super.new(name);
    data = 0;
  endfunction

  virtual task run_phase(uvm_phase phase);
    forever begin
      get();
      put();
    end
  endtask
endclass
"#;
        assert_eq!(typed(text, cx), text);
    }

    #[gpui::test]
    fn the_outline_names_the_declarations(cx: &mut TestAppContext) {
        init_settings(cx);
        let buffer = cx.new(|cx| Buffer::local(FORMATTED, cx).with_language(systemverilog(), cx));
        let outline = buffer.read_with(cx, |buffer, _| buffer.snapshot().outline(None));
        let items: Vec<_> =
            outline.items.iter().map(|item| (item.depth, item.text.as_str())).collect();
        assert_eq!(
            items,
            [
                (0, "package shapes_pkg"),
                (1, "typedef state_e"),
                (1, "virtual class shape"),
                (2, "constraint positive_c"),
                (2, "function new"),
                (2, "task draw"),
                (0, "module counter"),
                (1, "begin g_bits"),
                (1, "sub u_sub"),
            ]
        );
    }

    #[gpui::test]
    fn the_outline_of_the_project_file_has_its_tables_and_keys(cx: &mut TestAppContext) {
        init_settings(cx);
        let text = "# A project\n[project]\nname = \"a\"\n\n[sim]\nengine = \"icarus\"\n";
        let buffer = cx.new(|cx| Buffer::local(text, cx).with_language(manifest(), cx));
        let outline = buffer.read_with(cx, |buffer, _| buffer.snapshot().outline(None));
        let items: Vec<_> =
            outline.items.iter().map(|item| (item.depth, item.text.as_str())).collect();
        assert_eq!(items, [(0, "[project]"), (1, "name"), (0, "[sim]"), (1, "engine")]);
    }

    #[gpui::test]
    fn begin_and_end_are_a_pair_of_brackets(cx: &mut TestAppContext) {
        init_settings(cx);
        let text = "module m;\n  initial begin\n    x = 1;\n  end\nendmodule\n";
        let buffer = cx.new(|cx| Buffer::local(text, cx).with_language(systemverilog(), cx));
        buffer.read_with(cx, |buffer, _| {
            let inside = text.find("x = 1").unwrap();
            let (open, close) =
                buffer.snapshot().innermost_enclosing_bracket_ranges(inside..inside, None).unwrap();
            assert_eq!((&text[open], &text[close]), ("begin", "end"));
            let outside = text.find("initial").unwrap();
            let (open, close) = buffer
                .snapshot()
                .innermost_enclosing_bracket_ranges(outside..outside, None)
                .unwrap();
            assert_eq!((&text[open], &text[close]), ("module", "endmodule"));
        });
    }

    #[test]
    fn the_snippets_are_valid() {
        let snippets: serde_json::Value = serde_json::from_str(SNIPPETS).unwrap();
        assert!(snippets.as_object().is_some_and(|snippets| snippets.len() > 10));
    }
}
