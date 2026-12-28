//! Icons that Zed does not have: a chip for Verilog and a square wave for waveforms.

use gpui::App;
use serde_json::json;
use std::path::Path;
use theme::ThemeRegistry;
use ui::Icon;
use util::ResultExt as _;

/// The icon theme. Files it has no icon for look like in Zed's own.
pub const THEME: &str = eda_product::NAME;

const VERILOG: &str = "icons/file_icons/verilog.svg";
const WAVEFORM: &str = "icons/file_icons/waveform.svg";
const FILELIST: &str = "icons/list_tree.svg";

pub fn waveform() -> Icon {
    Icon::from_path(WAVEFORM)
}

pub fn init(cx: &App) {
    let family = json!({
        "name": THEME,
        "author": eda_product::PUBLISHER,
        "themes": [{
            "name": THEME,
            "appearance": "dark",
            "file_suffixes": {
                "sv": "verilog",
                "v": "verilog",
                "svh": "verilog",
                "vh": "verilog",
                "f": "filelist",
                "fst": "waveform",
                "vcd": "waveform",
                "ghw": "waveform",
            },
            "file_icons": {
                "verilog": { "path": VERILOG },
                "filelist": { "path": FILELIST },
                "waveform": { "path": WAVEFORM },
            },
        }],
    });
    // The icons are part of the program, not of a folder.
    let folder = Path::new("");
    ThemeRegistry::global(cx)
        .load_icon_theme(Path::new(THEME), folder, family.to_string().into_bytes())
        .log_err();
}
