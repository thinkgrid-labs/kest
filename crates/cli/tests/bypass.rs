//! Attempts to get wrong code past the policy, or to make a broken run look like a pass.
#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::fmt::Write as _;
use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{BIN, TSCONFIG, errors, report, scratch, write};
use serde_json::Value;

/// Code that breaks the policy in one place.
const BAD: &str = "export const a: any = 1;\n";

#[test]
fn settings_do_not_switch_anything_off() {
    let good = "export const a = 1;\n";
    for (name, options, expected) in [
        ("strict", "\"strict\": false, \"noImplicitAny\": false", vec!["ANY001"]),
        ("noCheck", "\"noCheck\": true", vec!["ANY001"]),
        ("skipLibCheck", "\"skipLibCheck\": true, \"skipDefaultLibCheck\": true", vec!["ANY001"]),
        ("noEmitOnError", "\"noEmitOnError\": false", vec!["ANY001"]),
        ("plugins", "\"plugins\": [{ \"name\": \"x\" }]", vec!["ANY001"]),
        ("isolated", "\"isolatedModules\": true, \"noResolve\": true", vec!["ANY001"]),
    ] {
        let config = TSCONFIG.replacen("\"target\"", &format!("{options}, \"target\""), 1);
        let directory = scratch(&format!("settings-{name}"), &[("tsconfig.json", &config), ("src/index.ts", BAD)]);
        let (code, found) = report(&directory, &["build"]);
        assert_eq!((code, errors(&found)), (1, expected), "{name}: {found:#}");
        assert!(!directory.join("dist").exists());
        write(&directory, "src/index.ts", good);
        assert_eq!(report(&directory, &["check"]).0, 0, "{name}");
    }
}

/// Comments have no power, whatever tool they are meant for.
#[test]
fn comments_grant_nothing() {
    for comment in [
        "// kest-disable-next-line ANY001",
        "// strict-exception ANY001 reason: needed owner: me expires: 2099-01-01",
        "/* eslint-disable */",
        "// eslint-disable-next-line @typescript-eslint/no-explicit-any",
        "// oxlint-disable-next-line",
        "// biome-ignore lint: needed",
        "// @ts-ignore",
        "// @ts-expect-error TS2345",
        "// @ts-nocheck",
    ] {
        let directory = scratch("comments", &[("src/index.ts", &format!("{comment}\n{BAD}"))]);
        let (code, found) = report(&directory, &["check"]);
        assert!(code == 1 && errors(&found).contains(&"ANY001"), "{comment}");
    }
}

/// Values of type `any` are followed wherever they go.
#[test]
fn any_cannot_be_laundered() {
    for (code, expected) in [
        ("export const n: number = JSON.parse(\"1\");", "ANY003"),
        ("export const n = JSON.parse(\"1\") as number;", "CST001"),
        ("export const n = (1 as unknown) as string;", "CST001"),
        ("export const n = <string><unknown>1;", "CST001"),
        ("export const f = (): string => JSON.parse(\"1\");", "ANY003"),
        ("const { a } = JSON.parse(\"{}\");\nexport const b: string = a;", "ANY003"),
        ("export const f = (...args: Parameters<typeof JSON.parse>): number => JSON.parse(...args);", "ANY003"),
        ("export type A = ReturnType<typeof JSON.parse>;\nexport const f = (a: A): string => a;", "ANY003"),
        ("export const f = (a: unknown): a is string => (a as string).length > 0;", "CST001"),
        ("export const m = new Map<string, any>();", "ANY001"),
        ("/** @type {any} */\nexport const a = 1;\nexport const b = a!;", "NUL002"),
        ("let n = 0;\nexport const o: { n: number; s: string } = { n: (n = 1), s: JSON.parse(\"1\") };", "ANY003"),
    ] {
        let directory = scratch("laundered", &[("src/index.ts", code)]);
        let (exit, found) = report(&directory, &["check"]);
        assert!(exit == 1 && errors(&found).contains(&expected), "{code}: {:?}", errors(&found));
    }
}

/// Files that nothing checks are named, and fail the run if it asks for that.
#[test]
fn files_cannot_be_hidden() {
    let excluded = TSCONFIG.replacen("\"include\"", "\"exclude\": [\"src/bad.ts\"], \"include\"", 1);
    let listed = TSCONFIG.replacen("\"include\": [\"src\"]", "\"files\": [\"src/index.ts\"]", 1);
    let good = ("src/index.ts", "export const a = 1;\n");
    for (name, config, bad, text) in [
        ("exclude", excluded.as_str(), "src/bad.ts", BAD),
        ("files", listed.as_str(), "src/bad.ts", BAD),
        ("outside", TSCONFIG, "scripts/bad.mts", BAD),
        // Renamed to JavaScript, with a declaration written by hand to keep the types.
        ("renamed", TSCONFIG, "src/bad.js", "export const a = 1;\n"),
    ] {
        let mut given = vec![("tsconfig.json", config), good, (bad, text)];
        if name == "renamed" {
            given.push(("src/bad.d.ts", "export declare const a: string;\n"));
        }
        let directory = scratch(&format!("hidden-{name}"), &given);
        let (code, lenient) = report(&directory, &["check"]);
        assert_eq!((code, &lenient["uncovered"]), (0, &serde_json::json!([bad])), "{name}: {lenient:#}");
        assert_eq!(lenient["summary"]["warnings"], 1);
        let (code, strict) = report(&directory, &["check", "--require-coverage"]);
        assert_eq!((code, errors(&strict)), (1, vec!["COV001"]), "{name}");
    }
}

/// The compiler leaves JavaScript out unless `allowJs` is on, and says nothing about a file that is only imported for what
/// it does, or that a framework finds by its name.
#[test]
fn javascript_beside_checked_sources_is_named() {
    let check = |test: &str, index: &str, other: (&str, &str)| {
        let directory = scratch(test, &[("src/index.ts", index), other]);
        let (code, strict) = report(&directory, &["check", "--require-coverage"]);
        (code, strict["uncovered"].clone())
    };
    let named = |path: &str| (1, serde_json::json!([path]));
    let none = (0, serde_json::json!([]));
    let good = "export const a = 1;\n";
    let script = "globalThis.x = JSON.parse(\"1\");\n";
    assert_eq!(check("js-imported", "import \"../lib/setup.js\";\n", ("lib/setup.js", script)), named("lib/setup.js"));
    assert_eq!(check("js-beside", good, ("src/page.js", script)), named("src/page.js"));
    assert_eq!(check("js-common", good, ("src/page.cjs", script)), named("src/page.cjs"));
    // Compiled from the source of the same name, a tool's configuration, or nowhere near the sources.
    assert_eq!(check("js-compiled", good, ("src/index.js", script)), none);
    assert_eq!(check("js-config", good, ("eslint.config.js", script)), none);
    assert_eq!(check("js-elsewhere", good, ("public/analytics.js", script)), none);
    // Not the project's own.
    let package = ("node_modules/lib/setup.js", script);
    assert_eq!(check("js-installed", "import \"lib/setup.js\";\n", package), none);

    // With `allowJs` it is checked like everything else.
    let config = TSCONFIG.replacen("\"target\"", "\"allowJs\": true, \"target\"", 1);
    let directory =
        scratch("js-checked", &[("tsconfig.json", &config), ("src/index.ts", good), ("src/page.js", script)]);
    let (code, found) = report(&directory, &["check", "--require-coverage"]);
    assert_eq!((code, &found["uncovered"]), (1, &serde_json::json!([])), "{found:#}");
    assert!(errors(&found).contains(&"ANY002"), "{found:#}");
}

/// Imported, so part of the program even though the config excludes it.
#[test]
fn an_excluded_file_that_is_used_is_checked() {
    let excluded = TSCONFIG.replacen("\"include\"", "\"exclude\": [\"src/bad.ts\"], \"include\"", 1);
    let index = "export { a } from \"./bad.js\";\n";
    let given = [("tsconfig.json", excluded.as_str()), ("src/index.ts", index), ("src/bad.ts", BAD)];
    let directory = scratch("excluded-but-used", &given);
    assert_eq!(errors(&report(&directory, &["check"]).1), ["ANY001"]);
}

#[test]
fn another_policy_is_refused() {
    let directory = scratch("expect-policy", &[("src/index.ts", "export const a = 1;\n")]);
    let (_, found) = report(&directory, &["check"]);
    let fingerprint = found["policy"]["fingerprint"].as_str().unwrap();
    assert_eq!(report(&directory, &["check", "--expect-policy", fingerprint]).0, 0);
    let (code, refused) = report(&directory, &["check", "--expect-policy", &fingerprint.replace(['0', '1'], "2")]);
    assert_eq!((code, &refused["status"]), (3, &Value::from("error")));
}

/// Takes far longer than a second to check, also on fast machines: each of these functions compares every pair of two
/// large unions, which costs about 10 ms in a release build. That is 40 seconds or more in all.
fn slow_source() -> String {
    let members = |prefix: &str| {
        (0..1500)
            .map(|n| format!("{{ k: \"{prefix}{n}\"; v: {{ n: {n}; m: [{n}, {n}] }} }}"))
            .collect::<Vec<_>>()
            .join(" | ")
    };
    let mut source = format!("type A = {};\ntype B = {};\n", members("a"), members("b"));
    for n in 0..4000 {
        writeln!(source, "export const f{n} = (a: A & {{ x: {n} }}): B | {{ y: {n} }} => a;").unwrap();
    }
    source
}

/// That the limit ended the run follows from the answer: a run that is not stopped ends with violations and code 1. The
/// time it took says nothing about that on a busy machine, so the bound only has to catch a command that hangs.
#[test]
fn a_run_that_takes_too_long_is_no_verdict() {
    let sum = format!("export const n = 0{};\n", " + 1".repeat(200_000));
    for (name, text) in [("sum", sum), ("unions", slow_source())] {
        let directory = scratch(&format!("timeout-{name}"), &[("src/index.ts", &text)]);
        let started = Instant::now();
        let (code, found) = report(&directory, &["build", "--timeout", "1"]);
        assert!(started.elapsed() < Duration::from_secs(120), "{name}: {:?}", started.elapsed());
        // Whether it hangs or crashes, the answer is the same.
        assert_eq!((code, &found["status"]), (3, &Value::from("error")), "{name}: {found:#}");
        if name == "unions" {
            assert!(found["error"].as_str().unwrap().contains("--timeout"), "{found:#}");
        }
        assert!(!directory.join("dist").exists());
    }
}

#[test]
fn a_run_that_needs_too_much_memory_is_no_verdict() {
    let directory = scratch("memory", &[("src/index.ts", "export const a = 1;\n")]);
    let big = format!("export const a = [{}];\n", "[1, 'a', { b: 2 }], ".repeat(200_000));
    write(&directory, "src/index.ts", &big);
    let (code, found) = report(&directory, &["check", "--memory", "128"]);
    assert_eq!(code, 3);
    assert!(found["error"].as_str().unwrap().contains("128 MiB"), "{found:#}");
}

/// Stopping the command, even by force, stops the compiler too.
#[cfg(unix)]
#[test]
fn no_worker_outlives_the_command() {
    let directory = scratch("orphan", &[("src/index.ts", &slow_source())]);
    let mut command = Command::new(BIN)
        .arg("check")
        .current_dir(&directory)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let list = |args: &[&str]| {
        let output = Command::new("pgrep").args(args).output().unwrap();
        String::from_utf8(output.stdout).unwrap().split_whitespace().map(str::to_owned).collect::<Vec<_>>()
    };
    let mut workers = Vec::new();
    for _ in 0..200 {
        workers = list(&["-P", &command.id().to_string()]);
        if !workers.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(300));
    assert!(command.try_wait().unwrap().is_none(), "finished before it could be stopped");
    command.kill().unwrap();
    command.wait().unwrap();
    assert_eq!(workers.len(), 1);
    for _ in 0..500 {
        if !list(&["-f", "__worker"]).contains(&workers[0]) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _stopped = Command::new("kill").args(["-9", &workers[0]]).status();
    panic!("the worker was still running 5 s after the command was killed");
}

/// The record of the output is only a description. Forging it must not turn a failure into a pass.
#[test]
fn a_forged_record_changes_no_verdict() {
    let directory = scratch("forged-record", &[("src/index.ts", BAD)]);
    let record = ".kest/tsconfig.json.output.json";
    for text in ["", "{", r#"{ "version": 1, "state": "current" }"#] {
        write(&directory, record, text);
        let (code, found) = report(&directory, &["build"]);
        assert_eq!((code, &found["output"]["state"]), (1, &Value::from("incomplete")));
    }
    write(&directory, "src/index.ts", "export const a = 1;\n");
    assert_eq!(report(&directory, &["build"]).1["output"]["state"], "current");
    assert!(fs::read_to_string(directory.join(record)).unwrap().contains("\"current\""));
}
