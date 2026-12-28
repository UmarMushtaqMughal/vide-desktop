//! Finds the newest release on GitHub and the package of it that fits this installation.
//!
//! Every release has a file `latest.json`, written by `tools/package.ps1`. It names two packages:
//! the setup program, and a small one without the EDA tools for installations that already have the
//! same tools. The editor's own updater does the rest: it downloads the package, runs it and starts
//! the new version.

use semver::Version;
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

/// Version of this program. Zed's own version is another one.
pub const VERSION: &str = include_str!("../../../VERSION").trim_ascii();

const PLATFORM: &str = "windows-x86_64";

/// Where the releases are described. The variable is for mirrors and tests.
pub fn latest_url() -> String {
    std::env::var("EDA_UPDATE_URL").unwrap_or_else(|_| {
        format!("{}/releases/latest/download/latest.json", eda_product::REPOSITORY_URL)
    })
}

/// What changed in a version.
pub fn notes_url(version: &str) -> String {
    format!("{}/releases/tag/v{version}", eda_product::REPOSITORY_URL)
}

/// The folder of this program, if the setup program put it there. Any other copy, such as one built
/// from source, has nothing that could replace it.
pub fn installation() -> Option<PathBuf> {
    let folder = std::env::current_exe().ok()?.parent()?.to_owned();
    folder.join(HELPER).is_file().then_some(folder)
}

/// Exchanges the files of the program after it has ended, relative to [`installation`].
pub const HELPER: &str = r"tools\auto_update_helper.exe";

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("latest.json: {0}")]
    Description(#[from] serde_json::Error),
    #[error("version {0} has no package for {PLATFORM}")]
    NoPackage(Version),
    #[error("cannot read the download: {0}")]
    Unreadable(#[from] io::Error),
    #[error("the download is damaged: it has {found}, not {expected}")]
    Damaged { found: String, expected: String },
}

/// A release as `latest.json` describes it.
#[derive(Debug, Deserialize)]
pub struct Release {
    pub version: Version,
    /// SHA-256 of `toolchains/manifest.lock`, which in turn has one for every file of the tools.
    toolchains: String,
    platforms: HashMap<String, Packages>,
}

#[derive(Debug, Deserialize)]
struct Packages {
    /// Everything.
    setup: Package,
    /// Everything but the tools.
    update: Package,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Package {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

impl Release {
    pub fn parse(description: &[u8]) -> Result<Self, UpdateError> {
        Ok(serde_json::from_slice(description)?)
    }

    /// The smallest package that brings the program in this folder to the version.
    pub fn package(&self, installation: &Path) -> Result<&Package, UpdateError> {
        let packages = self.platforms.get(PLATFORM);
        let packages = packages.ok_or_else(|| UpdateError::NoPackage(self.version.clone()))?;
        let lock = File::open(installation.join("toolchains/manifest.lock"));
        let installed = lock.and_then(sha256);
        let has_same_tools =
            installed.is_ok_and(|hash| hash.eq_ignore_ascii_case(&self.toolchains));
        Ok(if has_same_tools { &packages.update } else { &packages.setup })
    }
}

impl Package {
    /// Compares a download with what the release says about it.
    pub fn check(&self, download: &Path) -> Result<(), UpdateError> {
        let file = File::open(download)?;
        let size = file.metadata()?.len();
        if size != self.size {
            let (found, expected) = (format!("{size} bytes"), self.size.to_string());
            return Err(UpdateError::Damaged { found, expected });
        }
        let hash = sha256(file)?;
        if !hash.eq_ignore_ascii_case(&self.sha256) {
            let found = format!("the SHA-256 {hash}");
            return Err(UpdateError::Damaged { found, expected: self.sha256.clone() });
        }
        Ok(())
    }
}

fn sha256(mut file: File) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect());
        }
        hasher.update(&buffer[..count]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SHA-256 of `tools`.
    const TOOLS: &str = "e6fcb9b9b22ba7f6e3b1d5e2a3e2c1b2b3a9b1b5f1a5f3c9a1e1a1d1c1b1a191";

    fn release(toolchains: &str) -> Release {
        let description = format!(
            r#"{{
                "version": "1.2.0",
                "toolchains": "{toolchains}",
                "platforms": {{
                    "windows-x86_64": {{
                        "setup": {{ "url": "https://a/setup.exe", "sha256": "00", "size": 9 }},
                        "update": {{ "url": "https://a/update.exe", "sha256": "11", "size": 3 }}
                    }}
                }}
            }}"#
        );
        Release::parse(description.as_bytes()).unwrap()
    }

    fn installation(lock: &str) -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("toolchains")).unwrap();
        std::fs::write(folder.path().join("toolchains/manifest.lock"), lock).unwrap();
        folder
    }

    #[test]
    fn the_version_is_one() {
        assert!(VERSION.parse::<Version>().is_ok(), "{VERSION}");
        assert!(Version::new(1, 10, 0) > Version::new(1, 9, 0));
    }

    #[test]
    fn the_small_package_is_for_the_same_tools_only() {
        let folder = installation("tools");
        let lock = File::open(folder.path().join("toolchains/manifest.lock")).unwrap();
        let same = release(&sha256(lock).unwrap().to_uppercase());
        assert_eq!(same.package(folder.path()).unwrap().url, "https://a/update.exe");
        assert_eq!(release(TOOLS).package(folder.path()).unwrap().url, "https://a/setup.exe");
        let without_tools = tempfile::tempdir().unwrap();
        assert_eq!(same.package(without_tools.path()).unwrap().url, "https://a/setup.exe");
    }

    #[test]
    fn a_release_may_lack_this_platform() {
        let description = br#"{ "version": "2.0.0", "toolchains": "", "platforms": {} }"#;
        let release = Release::parse(description).unwrap();
        let error = release.package(Path::new("")).unwrap_err();
        assert_eq!(error.to_string(), "version 2.0.0 has no package for windows-x86_64");
        assert!(Release::parse(b"<html>").is_err());
    }

    #[test]
    fn a_damaged_download_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let download = folder.path().join("setup.exe");
        std::fs::write(&download, "abc").unwrap();
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let package =
            |sha256: &str, size| Package { url: String::new(), sha256: sha256.to_owned(), size };
        assert!(package(abc, 3).check(&download).is_ok());
        let error = package(abc, 4).check(&download).unwrap_err().to_string();
        assert_eq!(error, "the download is damaged: it has 3 bytes, not 4");
        let error = package(TOOLS, 3).check(&download).unwrap_err().to_string();
        assert!(error.contains(abc) && error.contains(TOOLS), "{error}");
        assert!(package(abc, 3).check(&folder.path().join("missing")).is_err());
    }
}
