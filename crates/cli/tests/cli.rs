//! Runs the real binary on the projects in `fixtures/`.
//!
//! Each fixture has an `expected.txt` with one line per diagnostic. After an intended change, regenerate them with
//! `UPDATE_EXPECTED=1 cargo test` and review the difference.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::process::Command;

use common::{BIN, TSCONFIG, errors, files, fixtures, json, names, outline, project, report, run, scratch};
use serde_json::Value;

fn assert_expected(fixture: &str, report: &Value) {
    let path = fixtures().join(fixture).join("expected.txt");
    let actual = outline(report);
    if std::env::var_os("UPDATE_EXPECTED").is_some() {
        fs::write(&path, &actual).unwrap();
    }
    assert_eq!(actual, fs::read_to_string(&path).unwrap_or_default(), "{fixture}");
}

#[test]
fn valid_projects_build() {
    for fixture in names("valid") {
        let directory = project(&fixture, "valid");
        let output = run(&directory, &["build", "--format", "json"]);
        let report = json(&output);
        assert_eq!(output.status.code(), Some(0), "{fixture}: {report:#}");
        assert_eq!(report["status"], "passed");
        assert_expected(&fixture, &report);
        let artifacts = report["output"]["written"].as_array().unwrap();
        assert!(!artifacts.is_empty(), "{fixture}");
        for artifact in artifacts {
            assert!(directory.join(artifact.as_str().unwrap()).is_file(), "{fixture}: {artifact}");
        }
        assert!(!files(&directory).iter().any(|file| file.to_string_lossy().ends_with(".tmp")));
    }
}

/// Fixtures whose errors keep other checks from running. They have violations and no verdict.
const INCOMPLETE: [&str; 8] = [
    "invalid/content-mapper",
    "invalid/no-inputs",
    "invalid/no-lib",
    "invalid/reference-blocked",
    "invalid/reference-cycle",
    "invalid/reference-missing",
    "invalid/reference-not-composite",
    "invalid/syntax-error",
];

#[test]
fn invalid_projects_fail_and_write_nothing() {
    for fixture in names("invalid") {
        let directory = project(&fixture, "invalid");
        let before = files(&directory);
        let output = run(&directory, &["build", "--format=json"]);
        let report = json(&output);
        let (code, status) = if INCOMPLETE.contains(&fixture.as_str()) { (3, "error") } else { (1, "failed") };
        assert_eq!(output.status.code(), Some(code), "{fixture}: {report:#}");
        assert_eq!(report["status"], status);
        assert_eq!(report["incomplete"].as_array().unwrap().is_empty(), code == 1, "{fixture}: {report:#}");
        assert_eq!(report["output"]["written"].as_array().unwrap().len(), 0);
        assert!(report["summary"]["errors"].as_u64().unwrap() > 0);
        assert_expected(&fixture, &report);
        assert_eq!(files(&directory), before, "{fixture} changed the project");
    }
}

#[test]
fn check_never_writes() {
    let directory = project("valid/inference", "check");
    let before = files(&directory);
    assert_eq!(run(&directory, &["check"]).status.code(), Some(0));
    assert_eq!(files(&directory), before);
}

#[test]
fn reports_are_identical_across_runs() {
    for fixture in ["invalid/suppressions", "invalid/unsafe-any", "invalid/weak-config", "invalid/hidden-any"] {
        let directory = project(fixture, "deterministic");
        for format in ["json", "human"] {
            let first = run(&directory, &["check", "--format", format]).stdout;
            for _ in 0..4 {
                assert_eq!(run(&directory, &["check", "--format", format]).stdout, first, "{fixture}");
            }
        }
    }
}

#[test]
fn every_diagnostic_is_actionable() {
    for fixture in names("invalid") {
        let directory = project(&fixture, "actionable");
        let report = json(&run(&directory, &["check", "--format", "json"]));
        for diagnostic in report["diagnostics"].as_array().unwrap() {
            for field in ["code", "rule", "severity", "message", "explanation", "remediation"] {
                assert!(diagnostic[field].as_str().is_some_and(|text| !text.is_empty()), "{field}: {diagnostic:#}");
            }
            if let Some(location) = diagnostic["location"].as_object() {
                assert!(location["start"]["line"].as_u64().unwrap() > 0);
                assert!(directory.join(location["file"].as_str().unwrap()).is_file(), "{location:?}");
            }
        }
    }
}

#[test]
fn a_failed_build_leaves_earlier_output_alone() {
    let directory = project("valid/promises", "stale");
    assert_eq!(run(&directory, &["build"]).status.code(), Some(0));
    let output = directory.join("dist/index.js");
    let before = fs::read(&output).unwrap();
    fs::write(directory.join("src/index.ts"), "export const a: any = 1;\n").unwrap();
    assert_eq!(run(&directory, &["build"]).status.code(), Some(1));
    assert_eq!(fs::read(&output).unwrap(), before);
}

#[test]
fn output_that_cannot_be_written_is_no_verdict() {
    let directory = project("valid/promises", "unwritable");
    fs::write(directory.join("dist"), "a file where the output directory belongs").unwrap();
    let before = files(&directory);
    let output = run(&directory, &["build", "--format", "json"]);
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(json(&output)["status"], "error");
    // The directory for the record may be there, but a record would describe output that does not exist.
    let after = files(&directory).into_iter().filter(|file| !file.ends_with(".gitignore") && !file.ends_with("lock"));
    assert_eq!(after.collect::<BTreeSet<_>>(), before);
}

/// `tsc` skips such a directory silently and succeeds.
#[cfg(unix)]
#[test]
fn an_unreadable_directory_fails_the_build() {
    use std::os::unix::fs::PermissionsExt as _;

    let directory = project("valid/promises", "unlistable");
    let secret = directory.join("src/secret");
    fs::create_dir(&secret).unwrap();
    fs::write(secret.join("a.ts"), "export const a: any = 1;\n").unwrap();
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&secret).is_ok() {
        return; // Running as root, which can read everything.
    }
    let output = run(&directory, &["build", "--format", "json"]);
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(outline(&json(&output)), "error CFG002 - -\nwarning COV001 - -\n");
}

/// To open a pipe or a terminal would wait for ever. `/dev/zero` never waits, so this test cannot hang.
#[cfg(unix)]
#[test]
fn a_policy_file_that_is_no_file_is_an_error() {
    for (name, args) in
        [("strict-exceptions.json", vec!["check"]), ("strict-baseline.json", vec!["check", "--migration"])]
    {
        let directory = project("valid/promises", "special-policy-file");
        std::os::unix::fs::symlink("/dev/zero", directory.join(name)).unwrap();
        let output = run(&directory, &[&args[..], &["--format", "json"]].concat());
        assert_eq!(output.status.code(), Some(3));
        assert!(json(&output)["error"].as_str().unwrap().contains("it is not a regular file"), "{output:?}");
    }
}

/// The project brings a record of an earlier build, so a build that fails has something to change.
#[cfg(unix)]
#[test]
fn a_build_that_fails_writes_nothing_through_a_link() {
    let directory = project("valid/promises", "linked-record");
    assert_eq!(run(&directory, &["build"]).status.code(), Some(0));
    let victim = directory.with_extension("victim");
    fs::write(&victim, "precious").unwrap();
    std::os::unix::fs::symlink(&victim, directory.join(".kest/tsconfig.json.output.json.strict-new")).unwrap();
    fs::write(directory.join("src/index.ts"), "export const a: any = 1;\n").unwrap();
    assert_eq!(run(&directory, &["build"]).status.code(), Some(1));
    assert_eq!(fs::read_to_string(&victim).unwrap(), "precious");
    fs::remove_file(&victim).unwrap();
}

/// `tsc` skips such a file silently and succeeds.
#[cfg(unix)]
#[test]
fn an_unreadable_source_file_fails_the_build() {
    use std::os::unix::fs::PermissionsExt as _;

    for import in ["", "import { b } from \"./secret.js\";\nexport const c: number = b;\n"] {
        let directory = project("valid/promises", "unreadable");
        fs::write(directory.join("src/index.ts"), format!("{import}export const a = 1;\n")).unwrap();
        let secret = directory.join("src/secret.ts");
        fs::write(&secret, "export const b = 2;\n").unwrap();
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&secret).is_ok() {
            return; // Running as root, which can read everything.
        }
        let output = run(&directory, &["build", "--format", "json"]);
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(output.status.code(), Some(3));
        assert!(outline(&json(&output)).contains("CFG002"), "{output:?}");
        assert!(!directory.join("dist").exists());
    }
}

#[test]
fn environment_cannot_tune_the_compiler() {
    let directory = project("valid/promises", "environment");
    let output = Command::new(BIN)
        .args(["build", "--format", "json"])
        .env("TSRS_LIB_PATH", &directory)
        .current_dir(&directory)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(json(&output)["status"], "error");
    assert!(!directory.join("dist").exists());
}

#[test]
fn usage_errors_are_reported_in_the_requested_format() {
    let directory = project("valid/promises", "usage");
    for args in [&["check", "--allow-any"][..], &["check", "-p", "missing.json"], &["lint"], &[]] {
        let mut full = vec!["--format", "json"];
        full.extend(args);
        let output = run(&directory, &full);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert_eq!(json(&output)["status"], "error");
    }
}

#[test]
fn a_missing_configuration_says_what_to_do() {
    let directory = scratch("no-config", &[("inner/src/index.ts", "export const a = 1;\n")]);
    let inner = directory.join("inner");
    let error = |args: &[&str]| report(&inner, args).1["error"].as_str().unwrap().to_owned();
    // The one above is named, but never used by itself.
    assert!(error(&["check"]).contains("there is one in `"), "{}", error(&["check"]));
    assert!(!error(&["check", "-p", "other"]).contains("there is one"));
    fs::remove_file(directory.join("tsconfig.json")).unwrap();
    assert_eq!(report(&inner, &["check"]).0, 2);
    // Unless the machine that runs the tests has one further up.
    assert!(error(&["check"]).contains("kest init") || error(&["check"]).contains("there is one in"));
}

#[test]
fn init_writes_a_configuration_that_passes() {
    let source = "export const first = (all: readonly string[]): string => all[0] ?? \"\";\nconsole.log(first([]));\n";
    let directory = scratch("init", &[("src/index.ts", source)]);
    let config = directory.join("tsconfig.json");
    fs::remove_file(&config).unwrap();
    assert_eq!(run(&directory, &["init"]).status.code(), Some(0));
    let (code, built) = report(&directory, &["build", "--require-coverage"]);
    assert_eq!(code, 0, "{built:#}");
    // No setting in it is overridden, does nothing, or is unknown.
    assert_eq!(built["diagnostics"].as_array().unwrap().len(), 0, "{built:#}");
    assert!(directory.join("dist/index.js").is_file());
}

#[test]
fn init_changes_nothing_that_exists() {
    let directory = scratch("init-again", &[]);
    let config = directory.join("tsconfig.json");
    let before = fs::read(&config).unwrap();
    assert_eq!(report(&directory, &["init"]).0, 2);
    assert_eq!(report(&directory, &["init", "-p", "missing"]).0, 2);
    assert_eq!(fs::read(&config).unwrap(), before);
}

#[test]
fn another_policy_is_no_verdict_and_says_why() {
    let directory = project("valid/promises", "other-policy");
    let (code, report) = report(&directory, &["check", "--require-coverage", "--expect-policy", "0000"]);
    let error = report["error"].as_str().unwrap();
    assert_eq!((code, &report["status"]), (3, &Value::from("error")));
    assert!(error.contains("`--expect-policy` names 0000") && error.contains("maintains the check"), "{error}");
    assert_eq!(report["policy"]["fullCoverageRequired"], true);
}

#[test]
fn version_names_the_policy_and_the_compiler() {
    let output = run(&fixtures(), &["--version"]);
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(text.starts_with("kest ") && text.contains("TypeScript 7.1.2"), "{text}");
}

#[test]
fn human_output_explains_the_violation() {
    let directory = project("invalid/explicit-any", "human");
    let text = String::from_utf8(run(&directory, &["check"]).stdout).unwrap();
    for part in ["error[ANY001]", "--> src/index.ts:1:15", "1 | export let a: any = 1;", "^^^", "= why:", "= help:"] {
        assert!(text.contains(part), "missing {part:?} in:\n{text}");
    }
}

/// The compiler makes up the result type of these callbacks, so it has no place in the source.
#[test]
fn a_callback_without_a_result_type_does_not_end_the_check() {
    let config = TSCONFIG.replacen("\"target\"", "\"allowJs\": true, \"target\"", 1);
    for (name, tags) in [
        ("alone", "@callback Done"),
        ("namespace", "@callback Names.Inner.Done"),
        ("template", "@template T\n * @callback Done\n * @param {T} value"),
        ("this", "@callback Done\n * @this {Date}\n * @param {Date} value"),
        ("untyped", "@callback Done\n * @returns something"),
    ] {
        let source = format!("/**\n * {tags}\n */\n\n/** @param {{any}} value */\nexport const read = (value) => 1;\n");
        let directory = scratch(&format!("callback-{name}"), &[("tsconfig.json", &config), ("src/index.js", &source)]);
        let (code, found) = report(&directory, &["check"]);
        // Only the `any` that is written, which the error had hidden.
        assert_eq!((code, errors(&found)), (1, vec!["ANY001"]), "{name}: {found:#}");
        assert_eq!(found["incomplete"].as_array().unwrap().len(), 0, "{name}");
    }
}
