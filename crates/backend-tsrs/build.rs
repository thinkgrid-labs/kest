//! Tells the crate which version of tsrs it is built with, so that the version is written down only where it is chosen.

use std::collections::BTreeSet;
use std::error::Error;
use std::fs;

const LOCKFILE: &str = "../../Cargo.lock";

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed={LOCKFILE}");
    let versions = tsrs_versions(&fs::read_to_string(LOCKFILE)?);
    let mut versions = versions.iter();
    // Its crates only work together in one version.
    let (Some(version), None) = (versions.next(), versions.next()) else {
        return Err(format!("{LOCKFILE} must have every tsrs crate in the same version").into());
    };
    println!("cargo::rustc-env=KEST_BACKEND_VERSION={version}");
    Ok(())
}

/// The versions of all packages in the lockfile whose name begins with `tsrs_`.
fn tsrs_versions(lockfile: &str) -> BTreeSet<String> {
    let mut versions = BTreeSet::new();
    let mut is_tsrs = false;
    for line in lockfile.lines() {
        if let Some(name) = line.strip_prefix("name = ") {
            is_tsrs = name.starts_with("\"tsrs_");
        } else if let Some(version) = line.strip_prefix("version = ").filter(|_| is_tsrs) {
            versions.insert(version.trim_matches('"').to_owned());
        }
    }
    versions
}
