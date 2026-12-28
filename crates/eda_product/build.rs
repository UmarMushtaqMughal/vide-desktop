//! Hands every `key = "value"` of `product.toml` to the crate as `PRODUCT_KEY`.

fn main() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../product.toml");
    println!("cargo::rerun-if-changed={path}");
    let text = std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{path}: {error}"));
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        if let Some((key, value)) = line.split_once(" = ") {
            let value = value.trim_matches('"');
            println!("cargo::rustc-env=PRODUCT_{}={value}", key.to_uppercase());
        }
    }
}
