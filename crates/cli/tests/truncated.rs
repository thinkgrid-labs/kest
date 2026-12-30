//! What a report shows when there are more findings than it can hold: those of the security rules first, never a verdict,
//! and never a claim about a check that did not run.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use std::path::{Path, PathBuf};

use common::{TSCONFIG, files, report, run, scratch_with_libraries, write};
use kest_core::{Date, MAX_FINDINGS};
use serde_json::{Value, json};

const TLS: &str = "process.env.NODE_TLS_REJECT_UNAUTHORIZED = \"0\";\nexport {};\n";
const SHELL: &str = "import { execSync } from \"node:child_process\";\nimport { createServer } from \"node:http\";\n\
                     createServer((req, res) => {\n  execSync(`ls ${String(req.url)}`);\n  res.end();\n});\n";
const CUT: &str = "there are more than 50000 findings, and the rest is not in the report";
const ALL_SECURITY: &str = "Everything that the security rules found is in it";

/// A file with more violations than a report holds. Cheap to check, and first by name.
fn flood() -> String {
    "// @ts-ignore\n".repeat(MAX_FINDINGS + 5) + "export const n: number = 1;\n"
}

/// The security violations of a report, each as its code and file.
fn security(report: &Value) -> Vec<String> {
    let diagnostics = report["diagnostics"].as_array().unwrap().iter();
    diagnostics
        .filter(|one| one["code"].as_str().unwrap().starts_with("SEC"))
        .map(|one| format!("{} {}", one["code"].as_str().unwrap(), one["location"]["file"].as_str().unwrap()))
        .collect()
}

fn reasons(report: &Value) -> Vec<&str> {
    report["incomplete"].as_array().unwrap().iter().map(|one| one["reason"].as_str().unwrap()).collect()
}

/// Runs `build` with `args`, and checks what has to be true of every report that was cut.
fn build(directory: &Path, args: &[&str]) -> Value {
    let before = files(directory);
    let mut full = vec!["build"];
    full.extend(args);
    let (code, found) = report(directory, &full);
    assert_eq!((code, &found["status"], &found["strict"]), (3, &json!("error"), &json!(false)));
    assert!(found["snapshot"].is_null() && found["output"]["written"] == json!([]));
    assert!(reasons(&found).iter().any(|reason| reason.starts_with(CUT)), "{:?}", reasons(&found));
    assert_eq!(files(directory), before, "something was written");
    found
}

fn terms() -> Value {
    json!({ "owner": "platform team", "reason": "a test of cut reports", "expires": Date::today().plus_days(30).to_string() })
}

/// An exception for the violation `code` in `file`, as `report` shows it.
fn exception(report: &Value, code: &str, file: &str) -> String {
    let diagnostics = report["diagnostics"].as_array().unwrap();
    let one = diagnostics.iter().find(|one| one["code"] == code && one["location"]["file"] == file).unwrap();
    let mut entry = terms();
    entry["rule"] = json!(code);
    entry["file"] = json!(file);
    entry["count"] = json!(1);
    entry["fingerprint"] = one["fingerprint"].clone();
    json!({ "version": 1, "exceptions": [entry] }).to_string()
}

#[test]
fn security_violations_are_reported_however_many_others_come_first() {
    let given = [("src/a.ts", &*flood()), ("src/y.ts", SHELL), ("src/z.ts", TLS)];
    let directory = scratch_with_libraries("truncated-order", &given);
    let found = build(&directory, &[]);
    assert_eq!(security(&found), ["SEC001 src/y.ts", "SEC002 src/z.ts"]);
    assert_eq!(reasons(&found), [format!("{CUT}. {ALL_SECURITY}")]);
    assert_eq!((&found["incomplete"][0]["checks"], &found["incomplete"][0]["cause"]), (&json!([]), &json!("limit")));
    // The others fill what is left, in the order of the source and from its start.
    let diagnostics = found["diagnostics"].as_array().unwrap();
    assert_eq!((diagnostics.len(), &found["summary"]["errors"]), (MAX_FINDINGS, &json!(MAX_FINDINGS)));
    let others = diagnostics.iter().take(MAX_FINDINGS - 2).enumerate();
    assert!(others.into_iter().all(|(at, one)| one["code"] == "SUP001" && one["location"]["start"]["line"] == at + 1));

    // The same report every time, and the same content as text.
    // `assert_eq!` would print both reports, of 50000 lines each.
    let same = build(&directory, &[]) == found;
    assert!(same, "the second report differs");
    let human = run(&directory, &["build"]);
    assert_eq!(human.status.code(), Some(3));
    assert!(run(&directory, &["build"]).stdout == human.stdout);
    let text = String::from_utf8(human.stdout).unwrap();
    for part in
        ["error[SEC001]", "--> src/y.ts:4:", "error[SEC002]", "--> src/z.ts:1:", CUT, ALL_SECURITY, "no verdict: "]
    {
        assert!(text.contains(part), "{part}");
    }
    assert!(!text.lines().any(|line| line.starts_with("passed") || line.starts_with("failed")));
}

#[test]
fn a_project_that_is_cut_hides_nothing_of_the_others() {
    let project = |more: &str| {
        let config = TSCONFIG.replacen("\"target\"", "\"composite\": true, \"target\"", 1).replacen('{', more, 1);
        config.replacen("\"types\": []", "\"types\": [\"node\"], \"lib\": [\"es2022\"]", 1)
    };
    let directory = scratch_with_libraries(
        "truncated-projects",
        &[
            ("tsconfig.json", r#"{ "files": [], "references": [{ "path": "app" }, { "path": "small" }] }"#),
            ("lib/tsconfig.json", &project("{")),
            ("lib/src/a.ts", &flood()),
            ("lib/src/z.ts", TLS),
            ("app/tsconfig.json", &project("{ \"references\": [{ \"path\": \"../lib\" }],")),
            ("app/src/z.ts", SHELL),
            ("small/tsconfig.json", &project("{")),
            ("small/src/z.ts", TLS),
        ],
    );
    let found = build(&directory, &[]);
    assert_eq!(security(&found), ["SEC001 app/src/z.ts", "SEC002 lib/src/z.ts", "SEC002 small/src/z.ts"]);
    // Each project has a limit of its own, and only the one that reaches it is incomplete.
    assert_eq!(found["summary"]["errors"], MAX_FINDINGS + 2);
    let state = |config: &str| {
        let projects = found["projects"].as_array().unwrap();
        projects.iter().find(|one| one["config"] == config).unwrap()["status"].clone()
    };
    let states = ["lib/tsconfig.json", "app/tsconfig.json", "small/tsconfig.json"].map(state);
    assert_eq!(states, ["incomplete", "failed", "failed"]);
    assert_eq!(found["incomplete"].as_array().unwrap().len(), 1);
}

/// A project whose only violation is in `src/z.ts`.
fn one_violation(name: &str) -> (PathBuf, Value) {
    let directory = scratch_with_libraries(name, &[("src/z.ts", TLS)]);
    let (code, found) = report(&directory, &["check"]);
    assert_eq!((code, security(&found)), (1, vec!["SEC002 src/z.ts".to_owned()]));
    (directory, found)
}

#[test]
fn an_accepted_violation_stays_accepted_and_hides_no_other() {
    let (directory, found) = one_violation("truncated-exception");
    write(&directory, "strict-exceptions.json", &exception(&found, "SEC002", "src/z.ts"));
    assert_eq!(report(&directory, &["check"]).0, 0);
    write(&directory, "src/a.ts", &flood());
    write(&directory, "src/y.ts", SHELL);
    // Nobody approved the exception. That is reported as well.
    write(&directory, "approved/README", "nothing is approved here\n");
    let found = build(&directory, &["--trusted", "approved"]);
    assert_eq!((&found["summary"]["excepted"], &found["accepted"][0]["rule"]), (&json!(1), &json!("SEC002")));
    let codes = found["diagnostics"].as_array().unwrap().iter().map(|one| one["code"].as_str().unwrap());
    assert_eq!(codes.filter(|&code| code == "EXC004").count(), 1);
    assert_eq!(security(&found), ["SEC001 src/y.ts"]);
}

#[test]
fn a_baseline_accepts_only_what_it_records() {
    let (directory, _) = one_violation("truncated-baseline");
    let terms = terms();
    let term = |name: &str| terms[name].as_str().unwrap();
    let create = ["baseline", "--owner", term("owner"), "--reason", term("reason"), "--expires", term("expires")];
    assert_eq!(report(&directory, &create).0, 0);
    write(&directory, "src/a.ts", &flood());
    write(&directory, "src/y.ts", SHELL);
    let found = build(&directory, &["--migration"]);
    assert_eq!((security(&found), &found["summary"]["baselined"]), (vec!["SEC001 src/y.ts".to_owned()], &json!(1)));
}

/// Whatever else is missing is still named, and nothing vouches for a security check that did not finish.
#[test]
fn a_cut_report_still_names_the_checks_that_did_not_finish() {
    let sum = vec!["h"; 6000].join(" + ");
    let large = format!(
        "import {{ execSync }} from \"node:child_process\";\nimport {{ createServer }} from \"node:http\";\n\
         createServer((req, res) => {{\n  const h = String(req.url);\n  execSync({sum});\n  res.end();\n}});\n"
    );
    let given = [("src/a.ts", &*flood()), ("src/y.ts", &large), ("src/z.ts", TLS)];
    let directory = scratch_with_libraries("truncated-incomplete", &given);
    let found = build(&directory, &[]);
    // What was found before it gave up is there.
    assert_eq!(security(&found), ["SEC002 src/z.ts"]);
    assert_eq!(found["incomplete"][0]["checks"], json!(["security"]));
    assert_eq!(reasons(&found)[1..], [CUT]);

    // After an error in the syntax no security rule runs at all.
    write(&directory, "src/y.ts", "export const a = ;\n");
    let output = run(&directory, &["build"]);
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(3));
    let missing: Vec<&str> = text.lines().filter(|line| line.starts_with("incomplete: ")).collect();
    assert!(missing[0].contains("behavior, security: not run"), "{missing:?}");
    assert!(missing[1].ends_with(CUT) && !text.contains("[SEC"), "{missing:?}");
}
