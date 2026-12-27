//! What happens when one check finds violations and another cannot finish. An incomplete check decides the exit code, and
//! everything that was found is still reported.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use common::{TSCONFIG, errors, files, report, run, scratch, scratch_with_libraries, write};
use kest_core::Date;
use serde_json::{Value, json};

const ANY: &str = "export const bad: any = 1;\n";
const PROMISE: &str = "declare const load: () => Promise<string>;\nload();\nexport {};\n";
const TLS: &str = "process.env.NODE_TLS_REJECT_UNAUTHORIZED = \"0\";\nexport {};\n";
const TYPE: &str = "export const n: number = \"x\";\n";
const SYNTAX: &str = "export const a = ;\n";

/// A name, the sources, the violations and the checks that cannot finish.
type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [&'a str], &'a [&'a str]);

/// A command line with more parts than the security rules follow.
fn too_much_for_security() -> String {
    let sum = vec!["h"; 6000].join(" + ");
    format!(
        "import {{ execSync }} from \"node:child_process\";\nimport {{ createServer }} from \"node:http\";\n\
         createServer((req, res) => {{\n  const h = String(req.url);\n  execSync({sum});\n  res.end();\n}});\n"
    )
}

/// Loops inside each other that need more steps than a function may take.
fn too_much_for_promises() -> String {
    format!(
        "declare const load: (x: string) => Promise<string>;\ndeclare const other: () => Promise<string>;\n\
         export async function big(items: string[]): Promise<void> {{\nlet p = other();\n{}await other();{}\n}}\n",
        "for (const x of items) { p = load(x);\n".repeat(200),
        "}".repeat(200),
    )
}

/// The checks that did not finish, from every part of the report.
fn missing(report: &Value) -> BTreeSet<&str> {
    let all = report["incomplete"].as_array().unwrap().iter();
    all.flat_map(|one| one["checks"].as_array().unwrap()).map(|check| check.as_str().unwrap()).collect()
}

/// Runs `build` with `args`, and checks what has to be true of every incomplete run.
fn no_verdict(directory: &Path, args: &[&str], expected: &[&str]) -> Value {
    let before = files(directory);
    let mut full = vec!["build"];
    full.extend(args);
    let (code, found) = report(directory, &full);
    assert_eq!((code, &found["status"], &found["strict"]), (3, &json!("error"), &json!(false)), "{found:#}");
    assert_eq!(errors(&found), expected, "{found:#}");
    assert_eq!(found["summary"]["errors"], expected.len(), "{found:#}");
    assert!(found["snapshot"].is_null() && found["output"]["written"] == json!([]), "{found:#}");
    let human = run(directory, &full);
    let text = String::from_utf8(human.stdout).unwrap();
    assert_eq!(human.status.code(), Some(3), "{text}");
    for part in ["incomplete: ", "no verdict: the analysis is incomplete", "nothing was written"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    for code in expected {
        assert!(text.contains(&format!("error[{code}]")), "{code}: {text}");
    }
    assert!(!text.lines().any(|line| line.starts_with("passed") || line.starts_with("failed")), "{text}");
    assert_eq!(files(directory), before, "something was written");
    found
}

fn assert_unfinished((name, given, expected, unfinished): Case<'_>) -> (PathBuf, Value) {
    let directory = scratch_with_libraries(&format!("incomplete-{name}"), given);
    let found = no_verdict(&directory, &[], expected);
    assert_eq!(missing(&found), unfinished.iter().copied().collect(), "{name}: {found:#}");
    for one in found["incomplete"].as_array().unwrap() {
        assert_eq!((&one["project"], &one["cause"]), (&json!("tsconfig.json"), &json!("limit")));
    }
    assert_eq!(found["projects"][0]["status"], "incomplete");
    (directory, found)
}

#[test]
fn a_compiler_error_does_not_hide_an_unfinished_security_check() {
    let large = too_much_for_security();
    assert_unfinished(("compiler", &[("src/a.ts", TYPE), ("src/b.ts", &large)], &["TSC001"], &["security"]));
}

#[test]
fn a_lost_promise_does_not_hide_an_unfinished_check_of_promises() {
    let large = too_much_for_promises();
    assert_unfinished(("promise", &[("src/a.ts", PROMISE), ("src/b.ts", &large)], &["PRM001"], &["behavior"]));
}

#[test]
fn a_security_violation_does_not_hide_an_unfinished_check_of_promises() {
    let large = too_much_for_promises();
    assert_unfinished(("security", &[("src/a.ts", TLS), ("src/b.ts", &large)], &["SEC002"], &["behavior"]));
}

#[test]
fn every_unfinished_check_is_named() {
    let (security, promises) = (too_much_for_security(), too_much_for_promises());
    let given = [("src/a.ts", ANY), ("src/b.ts", promises.as_str()), ("src/c.ts", security.as_str())];
    let (directory, found) = assert_unfinished(("several", &given, &["ANY001"], &["behavior", "security"]));
    // The same again: the limits are counted in steps, not in time.
    assert_eq!(report(&directory, &["build"]).1, found);
    // And without a violation.
    std::fs::remove_file(directory.join("src/a.ts")).unwrap();
    let (code, found) = report(&directory, &["build"]);
    assert_eq!((code, errors(&found), missing(&found).len()), (3, vec![], 2), "{found:#}");
}

/// The compiler goes no further after an error in the syntax, so nobody knows what the other checks would find.
#[test]
fn a_syntax_error_leaves_the_other_checks_undone() {
    let directory = scratch("incomplete-syntax", &[("src/a.ts", SYNTAX), ("src/b.ts", ANY)]);
    let found = no_verdict(&directory, &[], &["TSC001"]);
    assert_eq!(missing(&found), ["structure", "types", "typeAware", "behavior", "security"].into_iter().collect());
    assert_eq!(found["incomplete"][0]["cause"], "errors");
    // Once it is fixed, the violation behind it shows, and the verdict is there.
    write(&directory, "src/a.ts", "export const a = 1;\n");
    let (code, found) = report(&directory, &["build"]);
    assert_eq!((code, errors(&found), &found["incomplete"]), (1, vec!["ANY001"], &json!([])), "{found:#}");
}

/// Whatever is accepted, and however: it never turns an incomplete run into a verdict.
#[test]
fn accepted_violations_change_nothing() {
    let date = Date::today().plus_days(30).to_string();
    let create = ["baseline", "--owner", "platform team", "--reason", "adopting the policy", "--expires", &date];
    let large = too_much_for_security();
    let directory = scratch_with_libraries("incomplete-accepted", &[("src/a.ts", ANY), ("src/b.ts", &large)]);
    // No baseline from a part of the violations.
    let before = files(&directory);
    let (code, found) = report(&directory, &create);
    assert_eq!((code, errors(&found), missing(&found)), (3, vec!["ANY001"], BTreeSet::from(["security"])));
    assert_eq!(files(&directory), before);

    std::fs::remove_file(directory.join("src/b.ts")).unwrap();
    assert_eq!(report(&directory, &create).0, 0);
    assert_eq!(report(&directory, &["check", "--migration"]).0, 0);
    let baseline = std::fs::read_to_string(directory.join("strict-baseline.json")).unwrap();
    write(&directory, "src/b.ts", &large);
    // The baseline still holds, and its entries are not called unused.
    let found = no_verdict(&directory, &["--migration"], &[]);
    assert_eq!((&found["summary"]["baselined"], errors(&found)), (&json!(1), vec![]), "{found:#}");
    write(&directory, "src/a.ts", "export const fixed = 1;\n");
    no_verdict(&directory, &["--migration"], &[]);
    assert_eq!(report(&directory, &["baseline", "--shrink"]).0, 3);
    assert_eq!(std::fs::read_to_string(directory.join("strict-baseline.json")).unwrap(), baseline);

    // What CI adds: approved copies and coverage of every file. Both still report.
    write(&directory, "approved/README", "nothing is approved here\n");
    write(&directory, "other/hidden.ts", ANY);
    let ci = ["--migration", "--trusted", "approved", "--require-coverage"];
    no_verdict(&directory, &ci, &["EXC004", "COV001"]);
}

#[test]
fn an_exception_is_applied_in_an_incomplete_run() {
    let directory = scratch_with_libraries("incomplete-exception", &[("src/a.ts", ANY)]);
    let any = report(&directory, &["check"]).1["diagnostics"][0].clone();
    let terms = json!({ "reason": "a test of exceptions", "owner": "platform team",
        "expires": Date::today().plus_days(30).to_string(), "rule": "ANY001", "file": "src/a.ts", "count": 1,
        "fingerprint": any["fingerprint"] });
    write(&directory, "strict-exceptions.json", &json!({ "version": 1, "exceptions": [terms] }).to_string());
    assert_eq!(report(&directory, &["check"]).0, 0);
    write(&directory, "src/b.ts", &too_much_for_promises());
    let found = no_verdict(&directory, &[], &[]);
    assert_eq!((&found["summary"]["excepted"], &found["accepted"][0]["rule"]), (&json!(1), &json!("ANY001")));
}

/// The type check that would meet the expectation did not run. That does not make the approval of the test unused.
#[test]
fn a_type_test_is_not_called_unused_by_a_run_that_did_not_get_to_it() {
    let config = TSCONFIG.replacen("\"outDir\": \"dist\", \"declaration\": true", "\"noEmit\": true", 1);
    let test = "// @ts-expect-error TS2322: not a number\nexport const a: number = \"1\";\n";
    let directory = scratch("incomplete-type-test", &[("tsconfig.json", &config), ("src/a.test-d.ts", test)]);
    let approval = json!({ "version": 1, "typeTests": [{ "file": "src/a.test-d.ts", "owner": "platform team",
        "reason": "wrong values must be rejected", "expires": Date::today().plus_days(30).to_string() }] });
    write(&directory, "strict-exceptions.json", &approval.to_string());
    assert_eq!(report(&directory, &["check"]).0, 0);
    write(&directory, "src/b.ts", SYNTAX);
    let (code, found) = report(&directory, &["check"]);
    assert_eq!((code, errors(&found)), (3, vec!["TSC001"]), "{found:#}");
}

/// The application needs more memory than allowed. What is wrong with the library is still reported.
#[test]
fn a_compiler_that_is_stopped_does_not_hide_other_projects() {
    let project =
        |more: &str| TSCONFIG.replacen("\"target\"", "\"composite\": true, \"target\"", 1).replacen('{', more, 1);
    let big = format!("export const a = [{}];\n", "[1, 'a', { b: 2 }], ".repeat(200_000));
    let directory = scratch(
        "incomplete-memory",
        &[
            ("tsconfig.json", r#"{ "files": [], "references": [{ "path": "app" }, { "path": "last" }] }"#),
            ("lib/tsconfig.json", &project("{")),
            ("lib/src/index.ts", ANY),
            ("app/tsconfig.json", &project("{ \"references\": [{ \"path\": \"../lib\" }],")),
            ("app/src/index.ts", &big),
            ("last/tsconfig.json", &project("{ \"references\": [{ \"path\": \"../app\" }],")),
            ("last/src/index.ts", ANY),
        ],
    );
    let found = no_verdict(&directory, &["--memory", "160"], &["ANY001"]);
    let state = |index: usize| (found["projects"][index]["config"].clone(), found["projects"][index]["status"].clone());
    assert_eq!(state(0), (json!("lib/tsconfig.json"), json!("failed")), "{found:#}");
    assert_eq!(state(1), (json!("app/tsconfig.json"), json!("incomplete")), "{found:#}");
    assert_eq!(state(2), (json!("last/tsconfig.json"), json!("blocked")), "{found:#}");
    let causes: Vec<&Value> = found["incomplete"].as_array().unwrap().iter().map(|one| &one["cause"]).collect();
    assert_eq!(causes, ["limit", "blocked"], "{found:#}");
    assert!(found["incomplete"][0]["reason"].as_str().unwrap().contains("160 MiB"), "{found:#}");
}

/// An earlier build stays as it is and is called what it is.
#[test]
fn output_of_an_earlier_build_is_stale_after_an_incomplete_run() {
    let directory = scratch_with_libraries("incomplete-stale", &[("src/a.ts", "export const a = 1;\n")]);
    assert_eq!(report(&directory, &["build"]).0, 0);
    let output = std::fs::read(directory.join("dist/a.js")).unwrap();
    let mut large = too_much_for_promises();
    writeln!(large, "{ANY}").unwrap();
    write(&directory, "src/b.ts", &large);
    let found = no_verdict(&directory, &[], &["ANY001"]);
    assert_eq!(found["output"], json!({ "state": "stale", "written": [], "orphaned": [] }));
    assert_eq!(std::fs::read(directory.join("dist/a.js")).unwrap(), output);
}

/// The violations are known, but the note that the output on disk is old cannot be written.
#[cfg(unix)]
#[test]
fn violations_are_reported_when_the_state_of_the_output_cannot_be_noted() {
    use std::os::unix::fs::PermissionsExt as _;

    let directory = scratch("incomplete-record", &[("src/a.ts", "export const a = 1;\n")]);
    assert_eq!(report(&directory, &["build"]).0, 0);
    write(&directory, "src/a.ts", ANY);
    let records = directory.join(".kest");
    let set = |mode| std::fs::set_permissions(&records, std::fs::Permissions::from_mode(mode)).unwrap();
    set(0o555);
    if std::fs::write(records.join("probe"), "").is_ok() {
        return; // Running as root, which can write everywhere.
    }
    let found = no_verdict(&directory, &[], &["ANY001"]);
    set(0o755);
    assert_eq!((&found["output"]["state"], &found["incomplete"][0]["checks"]), (&json!("stale"), &json!([])));
}
