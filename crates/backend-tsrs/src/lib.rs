//! Compiler backend built on [tsrs](https://github.com/oxc-project/tsrs), the Rust port of the TypeScript 7 compiler.
//!
//! The compiler runs in this process: no Node.js, no child process, and nothing taken from the project's
//! `node_modules` decides what is checked. The tsrs library API carries no stability promise, so every use of it is
//! in this crate, pinned to one exact version.

mod behavior;
mod facts;
mod files;
mod gaps;
mod options;
mod promises;
mod security;
mod session;

use kest_core::policy::LockedFlag;
use kest_core::{BackendError, BackendIdentity, CompilerBackend, Description, ProjectRequest, Session, sha256_list};

/// The tsrs backend.
#[derive(Clone, Copy, Debug, Default)]
pub struct TsrsBackend;

impl CompilerBackend for TsrsBackend {
    fn identity(&self) -> BackendIdentity {
        let rules = sha256_list([facts::TYPE_AWARE_RULES]);
        // Both from tsrs itself: the version in Cargo.lock, see build.rs, and the TypeScript that it says it is.
        BackendIdentity {
            name: "tsrs",
            version: env!("KEST_BACKEND_VERSION"),
            typescript_version: tsrs_core::version(),
            rules,
        }
    }

    fn describe(&self, request: &ProjectRequest) -> Result<Description, BackendError> {
        refuse_tuning_variables(std::env::vars_os().map(|(name, _)| name.to_string_lossy().into_owned()))?;
        session::describe(request)
    }

    fn open(&self, request: &ProjectRequest, locked: &[LockedFlag]) -> Result<Box<dyn Session>, BackendError> {
        refuse_tuning_variables(std::env::vars_os().map(|(name, _)| name.to_string_lossy().into_owned()))?;
        Ok(Box::new(session::TsrsSession::open(request, locked)?))
    }
}

/// Memory in use by this process, in bytes, as the operating system counts it. Absent when it cannot be read.
#[must_use]
pub fn process_memory() -> Option<usize> {
    #[cfg(unix)]
    let used = tsrs_core::memsplit::process_memory();
    // tsrs measures nothing on Windows. Committed memory, because the working set shrinks under pressure.
    #[cfg(windows)]
    let used = memory_stats::memory_stats().map_or(0, |stats| stats.virtual_mem);
    (used > 0).then_some(used)
}

/// tsrs reads dozens of undocumented `TSRS_*` variables, and some change what it reports (`TSRS_FAST`,
/// `TSRS_RELATION_CACHE_LIMIT`). A verdict must not depend on them, so their presence is an error.
fn refuse_tuning_variables(names: impl Iterator<Item = String>) -> Result<(), BackendError> {
    let mut found: Vec<String> = names.filter(|name| name.to_ascii_uppercase().starts_with("TSRS_")).collect();
    if found.is_empty() {
        return Ok(());
    }
    found.sort();
    Err(BackendError::Unavailable(format!(
        "environment variables that change the compiler are set: {}. Unset them and run again",
        found.join(", ")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_can_be_measured() {
        assert!(process_memory().is_some_and(|used| used > 100_000));
    }

    #[test]
    fn tuning_variables_are_refused() {
        let check = |names: &[&str]| refuse_tuning_variables(names.iter().map(|&name| name.to_owned()));
        assert!(check(&["PATH", "HOME", "NOT_TSRS_"]).is_ok());
        assert!(check(&["PATH", "TSRS_FAST"]).is_err());
    }
}
