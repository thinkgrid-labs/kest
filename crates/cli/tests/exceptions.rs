//! Exceptions, migration baselines and type tests, as a repository would use them.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{TSCONFIG, errors, files, report, run, scratch, write};
use kest_core::Date;
use serde_json::{Value, json};

const FILE: &str = "strict-exceptions.json";
const BASELINE: [&str; 7] =
    ["baseline", "--owner", "platform team", "--reason", "adopting strict rules", "--expires", "DATE"];

fn soon() -> String {
    Date::today().plus_days(100).to_string()
}

fn entry(violation: &Value) -> Value {
    json!({
        "rule": violation["code"], "file": violation["location"]["file"], "fingerprint": violation["fingerprint"],
        "count": 1, "reason": "the library has no types", "owner": "platform team", "expires": soon(),
    })
}

fn except(directory: &Path, entries: &[Value]) {
    write(directory, FILE, &json!({ "version": 1, "exceptions": entries }).to_string());
}

/// A project with one `any`, and the entry that accepts it.
fn violation(test: &str) -> (PathBuf, Value) {
    let directory = scratch(test, &[("src/index.ts", "export const a: any = 1;\n")]);
    let (code, report) = report(&directory, &["check"]);
    assert_eq!((code, errors(&report)), (1, vec!["ANY001"]));
    let entry = entry(&report["diagnostics"][0]);
    (directory, entry)
}

#[test]
fn an_exception_accepts_one_violation_and_is_reported() {
    let (directory, entry) = violation("exception-used");
    except(&directory, std::slice::from_ref(&entry));
    let (code, accepted) = report(&directory, &["build"]);
    assert_eq!((code, &accepted["status"], &accepted["strict"]), (0, &json!("passed"), &json!(false)), "{accepted:#}");
    assert_eq!(accepted["accepted"][0]["owner"], "platform team");
    assert_eq!(accepted["accepted"][0]["locations"][0]["start"]["line"], 1);
    assert_ne!(accepted["policy"]["effectiveFingerprint"], accepted["policy"]["fingerprint"]);
    let text = String::from_utf8(run(&directory, &["check"]).stdout).unwrap();
    assert!(
        text.contains("accepted ANY001 at src/index.ts:1: the library has no types (owner platform team"),
        "{text}"
    );

    // Moving the line keeps the match. A second occurrence, and any change of the line, do not.
    write(&directory, "src/index.ts", "// moved\n\nexport   const a: any = 1;\n");
    assert_eq!(report(&directory, &["check"]).0, 0);
    write(&directory, "src/index.ts", "export const a: any = 1;\n{\n  const a: any = 1;\n}\n");
    assert_eq!(errors(&report(&directory, &["check"]).1), ["ANY001"]);
    write(&directory, "src/index.ts", "export const a: any = 2;\n");
    assert_eq!(errors(&report(&directory, &["check"]).1), ["EXC003", "ANY001"]);
    // Neither does the same line in another file.
    fs::rename(directory.join("src/index.ts"), directory.join("src/other.ts")).unwrap();
    write(&directory, "src/other.ts", "export const a: any = 1;\n");
    assert_eq!(errors(&report(&directory, &["check"]).1), ["EXC003", "ANY001"]);
}

#[test]
fn entries_that_are_wrong_accept_nothing() {
    let (directory, good) = violation("exception-wrong");
    let with = |key: &str, value: Value| {
        let mut entry = good.clone();
        entry[key] = value;
        entry
    };
    for (entry, expected) in [
        (with("expires", json!("2020-01-01")), "EXC002"),
        (with("expires", json!("2999-01-01")), "EXC001"),
        (with("expires", json!("never")), "EXC001"),
        (with("reason", json!("todo")), "EXC001"),
        (with("owner", json!(" ")), "EXC001"),
        (with("file", json!("src/*.ts")), "EXC001"),
        (with("file", json!("src")), "EXC003"),
        (with("rule", json!("*")), "EXC001"),
        (with("rule", json!("TSC001")), "EXC001"),
        (with("rule", json!("CFG002")), "EXC001"),
        (with("rule", json!("ANY003")), "EXC003"),
        (with("count", json!(0)), "EXC001"),
        (with("count", json!(-1)), "EXC001"),
        (with("count", json!(2)), "EXC003"),
        (with("fingerprint", json!("*")), "EXC001"),
        (with("disabled", json!(true)), "EXC001"),
    ] {
        except(&directory, std::slice::from_ref(&entry));
        let (code, report) = report(&directory, &["build"]);
        let found = errors(&report);
        assert!(code == 1 && found.contains(&expected), "{entry:#}: {found:?}");
        // Except for the excessive count, which covers the violation and is an error itself.
        assert_eq!(found.contains(&"ANY001"), entry["count"] != 2, "{entry:#}: {found:?}");
    }
    except(&directory, &[good.clone(), good.clone()]);
    assert!(errors(&report(&directory, &["check"]).1).contains(&"EXC001"));
    for text in ["", "{", "[]", "{}", r#"{ "version": 9 }"#, r#"{ "version": 1, "disableAll": true }"#] {
        write(&directory, FILE, text);
        let (code, report) = report(&directory, &["check"]);
        assert_eq!((code, errors(&report)), (1, vec!["EXC001", "ANY001"]), "{text}");
    }
}

#[test]
fn only_the_approved_copy_can_add_exceptions() {
    let (directory, entry) = violation("exception-trusted");
    let trusted = scratch("exception-trusted-copy", &[]);
    except(&directory, std::slice::from_ref(&entry));
    let check = |expected: &[&str]| {
        let (_, report) = report(&directory, &["check", "--trusted", "../exception-trusted-copy"]);
        assert_eq!(errors(&report), expected, "{report:#}");
    };
    check(&["EXC004"]);
    except(&trusted, std::slice::from_ref(&entry));
    check(&[]);
    // More occurrences, or a later end, than approved.
    let mut wider = entry.clone();
    wider["count"] = json!(2);
    write(&directory, "src/index.ts", "export const a: any = 1;\n{\n  const a: any = 1;\n}\n");
    write(&directory, "src/index.ts", "export const a: any = 1;\nexport namespace N {\nexport const a: any = 1;\n}\n");
    except(&directory, &[wider]);
    check(&["EXC004"]);
    // The project's own files are not a trusted copy of themselves.
    assert_eq!(report(&directory, &["check", "--trusted", "."]).0, 2);
    assert_eq!(report(&directory, &["check", "--trusted", "missing"]).0, 2);
}

#[test]
fn a_baseline_only_shrinks_and_is_never_a_strict_pass() {
    // `strict` is off here, so the missing check for `undefined` is new to this project and can be recorded.
    // With `noEmitOnError` the compiler itself would refuse to write what the baseline accepts.
    let config = TSCONFIG.replacen("\"target\"", "\"strict\": false, \"noEmitOnError\": true, \"target\"", 1);
    let old = "export const a: any = 1;\nexport const n = (s?: string): number => s.length;\n";
    let directory = scratch("baseline", &[("tsconfig.json", &config), ("src/index.ts", old)]);
    let date = soon();
    let create: Vec<&str> = BASELINE.iter().map(|&arg| if arg == "DATE" { &date } else { arg }).collect();
    let (code, created) = report(&directory, &create);
    assert_eq!((code, &created["summary"]["baselined"]), (0, &json!(2)), "{created:#}");
    assert_eq!(report(&directory, &create).0, 2, "an existing baseline must not be replaced");

    assert_eq!(report(&directory, &["check"]).0, 1, "a baseline must not apply unless asked for");
    let (code, migrating) = report(&directory, &["build", "--migration"]);
    assert_eq!((code, &migrating["status"], &migrating["strict"]), (0, &json!("migration"), &json!(false)));
    assert!(directory.join("dist/index.js").exists());
    assert!(
        String::from_utf8(run(&directory, &["check", "--migration"]).stdout).unwrap().contains("not a strict pass")
    );

    write(&directory, "src/index.ts", &format!("{old}export const b: any = 1;\n"));
    assert_eq!(errors(&report(&directory, &["check", "--migration"]).1), ["ANY001"]);
    // Fixing one violation makes its entry an error until the baseline is made smaller.
    write(&directory, "src/index.ts", "export const n = (s?: string): number => s.length;\n");
    assert_eq!(errors(&report(&directory, &["check", "--migration"]).1), ["EXC003"]);
    let (code, shrunk) = report(&directory, &["baseline", "--shrink"]);
    assert_eq!((code, &shrunk["summary"]["baselined"]), (0, &json!(1)), "{shrunk:#}");
    assert_eq!(report(&directory, &["check", "--migration"]).0, 0);
    // Shrinking never adds.
    write(&directory, "src/index.ts", old);
    assert_eq!(report(&directory, &["baseline", "--shrink"]).0, 1);
    assert_eq!(errors(&report(&directory, &["check", "--migration"]).1), ["ANY001"]);
}

/// A project that has promises without a handler can adopt the rules step by step: each promise is one entry, which holds
/// wherever the promise moves and however many places the report names, and a new one stands.
#[test]
fn a_baseline_records_each_promise_once() {
    let head = "export declare function load(id?: number): Promise<string>;\n";
    let late = "export const late = async (): Promise<string> => {\n  const p = load();\n  await load(2);\n  return await \
                p;\n};\n";
    let leaving = "export const leaving = async (): Promise<string> => {\n  try {\n    return load(3);\n  } catch {\n    \
                   return \"\";\n  }\n};\n";
    let directory = scratch("baseline-promises", &[("src/index.ts", &format!("{head}{late}{leaving}"))]);
    assert_eq!(errors(&report(&directory, &["check"]).1), ["PRM003", "PRM004"]);
    let date = soon();
    let create: Vec<&str> = BASELINE.iter().map(|&arg| if arg == "DATE" { &date } else { arg }).collect();
    let (code, created) = report(&directory, &create);
    assert_eq!((code, &created["summary"]["baselined"]), (0, &json!(2)), "{created:#}");

    let moved = late.replacen("  await load(2);\n", "  await load(2);\n  if (Math.random() > 0.5) return \"\";\n", 1);
    write(&directory, "src/index.ts", &format!("{head}\n\n{leaving}{moved}"));
    let (code, found) = report(&directory, &["check", "--migration"]);
    assert_eq!((code, &found["summary"]["baselined"]), (0, &json!(2)), "{found:#}");

    let more = late.replace("late", "more");
    write(&directory, "src/index.ts", &format!("{head}{late}{leaving}{more}"));
    assert_eq!(errors(&report(&directory, &["check", "--migration"]).1), ["PRM003"]);
}

/// An error that plain `tsc` reports was never allowed, so migrating must not hide it.
#[test]
fn a_baseline_does_not_cover_errors_the_project_already_had() {
    let directory = scratch("baseline-own-errors", &[("src/index.ts", "export const a: number = \"1\";\n")]);
    let date = soon();
    let create: Vec<&str> = BASELINE.iter().map(|&arg| if arg == "DATE" { &date } else { arg }).collect();
    let (code, report_) = report(&directory, &create);
    assert_eq!((code, errors(&report_)), (1, vec!["TSC001"]), "{report_:#}");
    // Neither does an entry written by hand.
    let forged = json!({ "version": 1, "reason": "adopting strict rules", "owner": "nobody", "expires": date, "entries": [{
        "file": "src/index.ts", "rule": "TSC001", "compilerCode": "TS2322", "count": 1,
        "fingerprint": report_["diagnostics"][0]["fingerprint"],
    }] });
    write(&directory, "strict-baseline.json", &forged.to_string());
    let (code, report_) = report(&directory, &["build", "--migration"]);
    assert_eq!((code, errors(&report_)), (1, vec!["EXC003", "TSC001"]), "{report_:#}");
    assert!(!directory.join("dist").exists());
}

/// A library whose types use a package that is not installed. The compiler does not mention it with `skipLibCheck`.
const UNRESOLVED: (&str, &str) = (
    "node_modules/lib/index.d.ts",
    "import type { Missing } from \"not-installed\";\nexport declare const thing: Missing;\n",
);
const LIB: (&str, &str) =
    ("node_modules/lib/package.json", r#"{ "name": "lib", "version": "1.0.0", "types": "index.d.ts" }"#);

/// A type that cannot be resolved behaves as `any`. Beside a compiler error that stands its uses are not listed, but an
/// accepted compiler error must not let them through.
#[test]
fn an_accepted_compiler_error_hides_nothing() {
    let config = TSCONFIG.replacen("\"target\"", "\"strict\": false, \"skipLibCheck\": true, \"target\"", 1);
    // New to the project: only the locked settings make it an error.
    let old = "export const f = (names: string[]): string => names[0];\n";
    let new = "import { thing } from \"lib\";\nexport const n: number = thing;\n";
    let directory = scratch("baseline-unresolved", &[("tsconfig.json", &config), ("src/old.ts", old), LIB, UNRESOLVED]);
    let date = soon();
    let create: Vec<&str> = BASELINE.iter().map(|&arg| if arg == "DATE" { &date } else { arg }).collect();
    assert_eq!(report(&directory, &create).0, 0);
    assert_eq!(report(&directory, &["check", "--migration"]).0, 0);

    write(&directory, "src/new.ts", new);
    let (code, found) = report(&directory, &["build", "--migration"]);
    assert_eq!((code, errors(&found)), (1, vec!["ANY003"]), "{found:#}");
    assert!(!directory.join("dist").exists());
    // After a warning about `strict`.
    assert_eq!(found["diagnostics"][1]["unresolved"], true);
    // Without the baseline the compiler error stands as well, and the text names only what has to be fixed first.
    assert_eq!(errors(&report(&directory, &["check"]).1), ["ANY003", "TSC001"]);
    let text = String::from_utf8(run(&directory, &["check"]).stdout).unwrap();
    assert!(text.contains("1 error(s) are not shown") && !text.contains("ANY003"), "{text}");

    // A new baseline records both, so that fixing one does not bring up the other unannounced.
    fs::remove_file(directory.join("strict-baseline.json")).unwrap();
    assert_eq!(report(&directory, &create).1["summary"]["baselined"], 2);
    assert_eq!(report(&directory, &["check", "--migration"]).0, 0);
}

/// The errors that a type test expects are no excuse either.
#[test]
fn an_expected_compiler_error_hides_nothing() {
    let config =
        TSCONFIG.replacen("\"outDir\": \"dist\", \"declaration\": true", "\"skipLibCheck\": true, \"noEmit\": true", 1);
    let test = "// @ts-expect-error TS2322: not a number\nexport const a: number = \"1\";\n";
    let given = [("tsconfig.json", config.as_str()), ("src/a.test-d.ts", test), LIB, UNRESOLVED];
    let directory = scratch("type-test-unresolved", &given);
    let approval = json!({ "version": 1, "typeTests": [{ "file": "src/a.test-d.ts",
        "reason": "wrong values must be rejected", "owner": "platform team", "expires": soon() }] });
    write(&directory, FILE, &approval.to_string());
    let (code, passed) = report(&directory, &["check"]);
    assert_eq!((code, &passed["strict"]), (0, &json!(true)), "{passed:#}");
    write(&directory, "src/index.ts", "import { thing } from \"lib\";\nexport const n: number = thing;\n");
    let (code, found) = report(&directory, &["check"]);
    assert_eq!((code, errors(&found)), (1, vec!["ANY003"]), "{found:#}");
}

#[test]
fn a_baseline_is_not_written_for_a_project_that_cannot_be_checked() {
    let directory = scratch("baseline-incomplete", &[("src/index.ts", "export const a = ;\n")]);
    let before = files(&directory);
    let date = soon();
    let create: Vec<&str> = BASELINE.iter().map(|&arg| if arg == "DATE" { &date } else { arg }).collect();
    let (code, _) = report(&directory, &create);
    assert_eq!((code, files(&directory)), (1, before));
}

#[test]
fn a_type_test_proves_exactly_the_error_it_names() {
    let test =
        "import { parse } from \"../src/index.js\";\n// @ts-expect-error TS2345: only text can be parsed\nparse(42);\n";
    let config = r#"{ "compilerOptions": { "target": "es2022", "module": "nodenext", "types": [], "noEmit": true },
        "include": ["src", "types"] }"#;
    let index = "export const parse = (text: string): number => text.length;\n";
    let directory =
        scratch("type-tests", &[("tsconfig.json", config), ("src/index.ts", index), ("types/parse.test-d.ts", test)]);
    assert_eq!(errors(&report(&directory, &["check"]).1), ["SUP001", "TSC001"], "not approved yet");
    let approval = json!({ "version": 1, "typeTests": [{ "file": "types/parse.test-d.ts",
        "reason": "wrong calls must be rejected", "owner": "platform team", "expires": soon() }] });
    write(&directory, FILE, &approval.to_string());
    let (code, passed) = report(&directory, &["check"]);
    assert_eq!((code, &passed["strict"]), (0, &json!(true)), "{passed:#}");
    assert_eq!(
        passed["expectedErrors"],
        json!([{ "file": "types/parse.test-d.ts", "line": 2, "compilerCode": "TS2345" }])
    );
    for (text, expected) in [
        // No error, another error, no code, and an error next to the expected one.
        (test.replace("42", "\"42\""), vec!["TST001"]),
        (test.replace("TS2345", "TS2322"), vec!["TST001", "TSC001"]),
        (test.replace(" TS2345: only text can be parsed", ""), vec!["TST001", "TSC001"]),
        (format!("{test}const n: number = \"1\";\n"), vec!["TSC001"]),
        (test.replace("@ts-expect-error TS2345", "@ts-ignore"), vec!["EXC003", "SUP001", "TSC001"]),
        // The rest of the policy holds in the file as well.
        (format!("{test}export const a: any = 1;\n"), vec!["ANY001"]),
    ] {
        write(&directory, "types/parse.test-d.ts", &text);
        let mut found = report(&directory, &["check"]).1;
        let mut codes: Vec<String> = errors(&found).iter().map(|&code| code.to_owned()).collect();
        codes.sort();
        let mut expected = expected;
        expected.sort_unstable();
        assert_eq!(codes, expected, "{text}: {:#}", found["diagnostics"].take());
    }
    // Nothing may use the file, and nothing may be built from it.
    write(&directory, "types/parse.test-d.ts", &format!("{test}export const used = 1;\n"));
    write(&directory, "src/index.ts", &format!("{index}export {{ used }} from \"../types/parse.test-d.js\";\n"));
    assert_eq!(errors(&report(&directory, &["check"]).1), ["TST001"]);
    write(&directory, "src/index.ts", index);
    write(&directory, "tsconfig.json", &config.replace("\"noEmit\": true", "\"outDir\": \"dist\", \"rootDir\": \".\""));
    assert_eq!(errors(&report(&directory, &["build"]).1), ["CFG002"]);
    // An approval for a file that expects nothing would hide it when that changes.
    write(&directory, "tsconfig.json", config);
    write(&directory, "types/parse.test-d.ts", "export {};\n");
    assert_eq!(errors(&report(&directory, &["check"]).1), ["EXC003"]);
}
