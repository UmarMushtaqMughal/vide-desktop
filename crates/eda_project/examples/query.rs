//! Shows what a query finds: `cargo run -p eda_project --example query -- outline.scm file.sv`.

use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator as _};

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [query, file] = &arguments[..] else {
        panic!("usage: query <query.scm> <file.sv>");
    };
    let language = tree_sitter_systemverilog::LANGUAGE.into();
    let query = std::fs::read_to_string(query).expect("cannot read the query");
    let query = match Query::new(&language, &query) {
        Ok(query) => query,
        Err(error) => {
            println!("line {}, column {}: {error}", error.row + 1, error.column + 1);
            std::process::exit(1);
        }
    };
    let text = std::fs::read_to_string(file).expect("cannot read the file");
    let mut parser = Parser::new();
    parser.set_language(&language).expect("the grammar loads");
    let tree = parser.parse(&text, None).expect("parsing is not cancelled");
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&query, tree.root_node(), text.as_bytes());
    while let Some(found) = matches.next() {
        for capture in found.captures() {
            let node = capture.node;
            let first_line = text[node.byte_range()].lines().next().unwrap_or_default();
            println!(
                "{}:{} pattern {} @{} {first_line}",
                node.start_position().row + 1,
                node.start_position().column + 1,
                found.pattern_index,
                query.capture_names()[capture.index as usize],
            );
        }
    }
}
