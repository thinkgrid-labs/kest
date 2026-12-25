//! The command line.

use std::path::PathBuf;
use std::time::Duration;

use kest_core::Date;
use kest_core::exceptions::Terms;
use lexopt::prelude::*;

use crate::supervisor::Limits;

/// How to print the report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Format {
    /// For people.
    #[default]
    Human,
    /// For programs.
    Json,
}

/// What to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    /// Verify only.
    Check,
    /// Verify, then write output.
    Build,
    /// Write a first configuration.
    Init,
    /// Record existing violations.
    Baseline(Baseline),
    /// Describe a rule.
    Explain(String),
    /// Print the version.
    Version,
    /// Print usage.
    Help,
}

/// What to do with the migration baseline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Baseline {
    /// Write a first one.
    Create(Terms),
    /// Remove what is no longer needed.
    Shrink,
}

/// A parsed command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Args {
    pub(crate) command: Command,
    pub(crate) format: Format,
    pub(crate) limits: Limits,
    pub(crate) options: Options,
}

/// How to verify.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Options {
    pub(crate) project: Option<PathBuf>,
    /// Apply the migration baseline.
    pub(crate) migration: bool,
    /// Fail when source is found that no project includes.
    pub(crate) require_coverage: bool,
    /// Directory with approved copies of the policy files.
    pub(crate) trusted: Option<PathBuf>,
    /// Fingerprint the built-in policy must have.
    pub(crate) expected_policy: Option<String>,
}

const COMMANDS: [&str; 5] = ["check", "build", "init", "baseline", "explain"];
const DEFAULT_LIMITS: Limits = Limits { timeout: Duration::from_secs(600), memory: 4096 };
/// Below this the compiler cannot even load its standard library.
const MIN_MEMORY: usize = 64;

/// Parses `raw`. The format is returned even on failure, so that the error can be printed in it.
pub(crate) fn parse(raw: impl IntoIterator<Item = std::ffi::OsString>) -> (Format, Result<Args, String>) {
    let mut format = Format::default();
    let args = parse_into(lexopt::Parser::from_args(raw), &mut format);
    (format, args.map_err(|error| format!("{error}; see `kest --help`")))
}

/// Options that only `baseline` takes.
#[derive(Default)]
struct BaselineOptions {
    owner: Option<String>,
    reason: Option<String>,
    expires: Option<String>,
    shrink: bool,
}

impl BaselineOptions {
    fn is_empty(&self) -> bool {
        self.owner.is_none() && self.reason.is_none() && self.expires.is_none() && !self.shrink
    }

    fn command(self) -> Result<Baseline, String> {
        match self {
            Self { owner: None, reason: None, expires: None, shrink: true } => Ok(Baseline::Shrink),
            Self { owner: Some(owner), reason: Some(reason), expires: Some(expires), shrink: false } => {
                Ok(Baseline::Create(Terms { reason, owner, expires: Date::try_from(expires)? }))
            }
            _ => Err("`baseline` needs `--owner`, `--reason` and `--expires`, or only `--shrink`".to_owned()),
        }
    }
}

fn parse_into(mut parser: lexopt::Parser, format: &mut Format) -> Result<Args, lexopt::Error> {
    let mut name = None;
    let mut topic = None;
    let mut options = Options::default();
    let mut baseline = BaselineOptions::default();
    let mut limits = DEFAULT_LIMITS;
    while let Some(arg) = parser.next()? {
        match arg {
            Long("version") | Short('V') => name = Some("version".to_owned()),
            Long("help") | Short('h') => name = Some("help".to_owned()),
            Long("project") | Short('p') => options.project = Some(PathBuf::from(parser.value()?)),
            Long("format") => {
                *format = match parser.value()?.string()?.as_str() {
                    "human" => Format::Human,
                    "json" => Format::Json,
                    other => return Err(format!("unknown format `{other}`; use `human` or `json`").into()),
                }
            }
            Long("timeout") => {
                limits.timeout = Duration::from_secs(parser.value()?.parse()?);
                if limits.timeout.is_zero() {
                    return Err("`--timeout` must be at least 1 second".into());
                }
            }
            Long("memory") => {
                limits.memory = parser.value()?.parse()?;
                if limits.memory < MIN_MEMORY {
                    return Err(format!("`--memory` must be at least {MIN_MEMORY} MiB").into());
                }
            }
            Long("migration") => options.migration = true,
            Long("require-coverage") => options.require_coverage = true,
            Long("trusted") => options.trusted = Some(PathBuf::from(parser.value()?)),
            Long("expect-policy") => options.expected_policy = Some(parser.value()?.string()?),
            Long("owner") => baseline.owner = Some(parser.value()?.string()?),
            Long("reason") => baseline.reason = Some(parser.value()?.string()?),
            Long("expires") => baseline.expires = Some(parser.value()?.string()?),
            Long("shrink") => baseline.shrink = true,
            Value(value) if name.is_none() => {
                let value = value.string()?;
                if !COMMANDS.contains(&value.as_str()) {
                    return Err(format!("unknown command `{value}`").into());
                }
                name = Some(value);
            }
            Value(value) if name.as_deref() == Some("explain") && topic.is_none() => topic = Some(value.string()?),
            other => return Err(other.unexpected()),
        }
    }
    let name = name.ok_or("a command is required, such as `check` or `build`")?;
    if name != "baseline" && !baseline.is_empty() {
        return Err("`--owner`, `--reason`, `--expires` and `--shrink` belong to `baseline`".into());
    }
    let command = match name.as_str() {
        "check" => Command::Check,
        "build" => Command::Build,
        "init" => Command::Init,
        "baseline" => {
            // A baseline is always about migrating, and approval comes after it is written.
            if options.migration || options.trusted.is_some() {
                return Err("`baseline` does not take `--migration` or `--trusted`".into());
            }
            Command::Baseline(baseline.command()?)
        }
        "explain" => Command::Explain(topic.ok_or("`explain` needs a code, such as `ANY001`")?),
        "version" => Command::Version,
        _ => Command::Help,
    };
    Ok(Args { command, format: *format, limits, options })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(raw: &[&str]) -> (Format, Result<Args, String>) {
        parse(raw.iter().map(std::ffi::OsString::from))
    }

    #[test]
    fn accepts_commands_and_options() {
        let raw = ["build", "-p", "a/tsconfig.json", "--format=json", "--timeout", "5", "--memory=100", "--migration"];
        let options = Options { project: Some("a/tsconfig.json".into()), migration: true, ..Options::default() };
        let limits = Limits { timeout: Duration::from_secs(5), memory: 100 };
        assert_eq!(parsed(&raw).1, Ok(Args { command: Command::Build, format: Format::Json, limits, options }));
    }

    #[test]
    fn a_baseline_needs_all_of_its_terms() {
        let full = ["baseline", "--owner", "me", "--reason", "adopting", "--expires", "2027-01-01"];
        assert!(matches!(parsed(&full).1, Ok(Args { command: Command::Baseline(Baseline::Create(_)), .. })));
        assert!(matches!(
            parsed(&["baseline", "--shrink"]).1,
            Ok(Args { command: Command::Baseline(Baseline::Shrink), .. })
        ));
        for raw in [
            &["baseline"][..],
            &["baseline", "--owner", "me"],
            &["baseline", "--shrink", "--owner", "me"],
            &["baseline", "--owner", "me", "--reason", "r", "--expires", "soon"],
            &["baseline", "--shrink", "--migration"],
            &["check", "--shrink"],
        ] {
            assert!(parsed(raw).1.is_err(), "{raw:?}");
        }
    }

    #[test]
    fn rejects_what_it_does_not_know() {
        for raw in [
            &[][..],
            &["lint"],
            &["check", "--no-strict"],
            &["check", "build"],
            &["check", "--format", "xml"],
            &["check", "--timeout", "0"],
            &["check", "--memory", "1"],
            &["explain"],
            &["explain", "ANY001", "ANY002"],
        ] {
            assert!(parsed(raw).1.is_err(), "{raw:?}");
        }
    }

    #[test]
    fn an_error_keeps_the_requested_format() {
        assert_eq!(parsed(&["--format", "json", "check", "--nope"]).0, Format::Json);
    }
}
