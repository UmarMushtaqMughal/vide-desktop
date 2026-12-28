//! Prints the syntax tree of a file: `cargo run -p eda_project --example tree -- file.sv`.

use tree_sitter::{Node, Parser};

fn main() {
    let path = std::env::args().nth(1).expect("usage: tree <file>");
    let text = std::fs::read_to_string(path).expect("cannot read the file");
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_systemverilog::LANGUAGE.into()).expect("the grammar loads");
    let tree = parser.parse(&text, None).expect("parsing is not cancelled");
    print(tree.root_node(), None, 0, &text);
}

fn print(node: Node, field: Option<&str>, depth: usize, text: &str) {
    let field = field.map(|name| format!("{name}: ")).unwrap_or_default();
    let content = if node.child_count() == 0 { &text[node.byte_range()] } else { "" };
    let kind = if node.is_named() { node.kind().to_owned() } else { format!("{:?}", node.kind()) };
    let error = if node.is_error() || node.is_missing() { "  <-- error" } else { "" };
    println!("{:indent$}{field}{kind} {content}{error}", "", indent = depth * 2);
    let mut cursor = node.walk();
    if cursor.goto_first_child() {
        loop {
            print(cursor.node(), cursor.field_name(), depth + 1, text);
            if !cursor.goto_next_sibling() {
                break;
            }
        }
    }
}
