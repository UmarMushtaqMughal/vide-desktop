//! What the program is called and where it is published: `product.toml` as constants.
//!
//! Without the version, because nearly every crate of the editor depends on this one and would be
//! built again for each release.

/// As people read it.
pub const NAME: &str = env!("PRODUCT_NAME");

/// For folders, commands and identifiers.
pub const ID: &str = env!("PRODUCT_ID");

/// File name of the editor.
pub const EXECUTABLE: &str = concat!(env!("PRODUCT_EXECUTABLE"), ".exe");

/// Command that opens files in the editor, relative to the folder of the editor. Its folder is on
/// the `PATH`.
pub const LAUNCHER: &str = concat!("bin/", env!("PRODUCT_ID"), ".exe");

/// Command for simulations without the editor, in the same folder.
pub const COMMAND_LINE: &str = concat!("bin/", env!("PRODUCT_EXECUTABLE"), "-cli.exe");

pub const PUBLISHER: &str = env!("PRODUCT_PUBLISHER");

/// The editor this program is made from. `tools/prepare-zed.ps1` replaces the name wherever it
/// stands in a string of the editor itself.
pub const UPSTREAM: &str = "Zed";

/// Windows keeps the windows and the jump list of a program together by this.
pub const APP_USER_MODEL_ID: &str = concat!(env!("PRODUCT_PUBLISHER"), ".", env!("PRODUCT_NAME"));

pub const REPOSITORY_URL: &str = concat!("https://github.com/", env!("PRODUCT_REPOSITORY"));
