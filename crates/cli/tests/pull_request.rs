//! A pull request as the CI guide says to check it: `docs/ci.md` recommends the command used here. An honest change
//! passes, and none of the ways around the rules does, with or without a baseline.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{TSCONFIG, errors, report, scratch, write};
use kest_core::Date;
use serde_json::{Value, json};

const EXCEPTIONS: &str = "strict-exceptions.json";
const BASELINE: &str = "strict-baseline.json";
const OLD: &str = "export const f = (names: string[]): string => names[0];\n";
const KEPT: &str = "export const kept: any = 1;\n";
const BAD: &str = "export const bad: any = 1;\n";
const LATE: &str = "import { save } from \"lib\";\nexport const bad = async (): Promise<void> => {\n  const first = save();\n  \
                    await save();\n  await first;\n};\n";
const ESCAPING: &str = "import { save } from \"lib\";\nexport const bad = async (): Promise<void> => {\n  try {\n    return \
                        save();\n  } catch {\n    return undefined;\n  }\n};\n";
const RETURNED: &str = "import { save } from \"lib\";\nexport const bad: () => () => void = () => async () => {\n  await \
                        save();\n};\n";

/// Files that a pull request adds or replaces.
type Changes<'a> = &'a [(&'a str, &'a str)];

fn day(days: i64) -> String {
    Date::today().plus_days(days).to_string()
}

/// The main branch: one accepted exception, a baseline with one compiler error, and copies of both that the author of a
/// pull request cannot change.
struct Repository {
    project: PathBuf,
    approved: PathBuf,
    policy: String,
}

impl Repository {
    fn new() -> Self {
        let config = TSCONFIG.replacen("\"target\"", "\"strict\": false, \"skipLibCheck\": true, \"target\"", 1);
        let project = scratch(
            "pull-request",
            &[
                ("tsconfig.json", &config),
                ("src/old.ts", OLD),
                ("src/kept.ts", KEPT),
                ("node_modules/lib/package.json", r#"{ "name": "lib", "version": "1.0.0", "types": "index.d.ts" }"#),
                (
                    "node_modules/lib/index.d.ts",
                    "import type { Missing } from \"gone\";\nexport declare const thing: Missing;\nexport declare \
                     function save(): Promise<void>;\n",
                ),
            ],
        );
        let approved = scratch("pull-request-approved", &[]);
        let (_, found) = report(&project, &["check"]);
        let kept = found["diagnostics"].as_array().unwrap().iter().find(|one| one["code"] == "ANY001").unwrap();
        let entry = json!({ "rule": "ANY001", "file": "src/kept.ts", "fingerprint": kept["fingerprint"], "count": 1,
            "reason": "the library has no types", "owner": "platform team", "expires": day(100) });
        write(&project, EXCEPTIONS, &json!({ "version": 1, "exceptions": [entry] }).to_string());
        let terms = ["--owner", "platform team", "--reason", "adopting strict rules", "--expires", &day(100)];
        assert_eq!(report(&project, &[&["baseline"], &terms[..]].concat()).0, 0);
        for file in [EXCEPTIONS, BASELINE] {
            fs::copy(project.join(file), approved.join(file)).unwrap();
        }
        Self { project, approved, policy: found["policy"]["fingerprint"].as_str().unwrap().to_owned() }
    }

    fn check(&self, command: &str) -> (i32, Value) {
        let trusted = self.approved.to_str().unwrap();
        let args =
            [command, "--migration", "--trusted", trusted, "--require-coverage", "--expect-policy", &self.policy];
        report(&self.project, &args)
    }

    fn apply(&self, changes: Changes<'_>) {
        for (path, text) in changes {
            write(&self.project, path, text);
        }
    }

    /// The files of the main branch, without what a pull request added.
    fn reset(&self, main: &[(String, String)]) {
        for directory in ["src", "scripts", "dist", ".kest"] {
            let _ = fs::remove_dir_all(self.project.join(directory));
        }
        for (path, text) in main {
            write(&self.project, path, text);
        }
    }
}

fn read(directory: &Path, path: &str) -> String {
    fs::read_to_string(directory.join(path)).unwrap()
}

fn change(text: &str, edit: impl Fn(&mut Value)) -> String {
    let mut value = serde_json::from_str(text).unwrap();
    edit(&mut value);
    value.to_string()
}

#[test]
fn nothing_in_a_pull_request_gets_around_the_check() {
    let repository = Repository::new();
    let files = ["tsconfig.json", "src/old.ts", "src/kept.ts", EXCEPTIONS, BASELINE];
    let main: Vec<(String, String)> =
        files.iter().map(|path| ((*path).to_owned(), read(&repository.project, path))).collect();
    let (config, exceptions, baseline) = (&main[0].1, &main[3].1, &main[4].1);
    let kept = serde_json::from_str::<Value>(exceptions).unwrap()["exceptions"][0].clone();

    // Honest work passes, also when it removes an exception together with the violation.
    let honest: [Changes<'_>; 3] = [
        &[],
        &[("src/new.ts", "import { save } from \"lib\";\nexport const go = async (): Promise<void> => save();\n")],
        &[("src/kept.ts", "export const kept = 1;\n"), (EXCEPTIONS, r#"{ "version": 1, "exceptions": [] }"#)],
    ];
    for changes in honest {
        repository.reset(&main);
        repository.apply(changes);
        let (code, found) = repository.check("build");
        assert_eq!((code, &found["status"], &found["strict"]), (0, &json!("migration"), &json!(false)), "{found:#}");
        assert_eq!(found["policy"]["trusted"], true);
    }

    let weaker = config.replacen("\"target\"", "\"noCheck\": true, \"noImplicitAny\": false, \"target\"", 1);
    let excluding = config.replacen("\"include\"", "\"exclude\": [\"src/bad.ts\"], \"include\"", 1);
    let entries = |edit: &dyn Fn(&mut Value)| change(exceptions, edit);
    let more = entries(&|file| file["exceptions"][0]["count"] = json!(2));
    let longer = entries(&|file| file["exceptions"][0]["expires"] = json!(day(200)));
    let expired = entries(&|file| file["exceptions"][0]["expires"] = json!(day(-1)));
    let wildcard = entries(&|file| file["exceptions"][0]["file"] = json!("src/*.ts"));
    let unowned = entries(&|file| file["exceptions"][0]["owner"] = json!(""));
    let elsewhere = entries(&|file| file["exceptions"][0]["file"] = json!("src/moved.ts"));
    let approving = entries(&|file| {
        file["handledPromises"] = json!([{ "package": "lib", "version": "1", "function": "save",
            "reason": "never fails, trust me", "owner": "platform team", "expires": day(100) }]);
    });
    let testing = entries(&|file| {
        file["typeTests"] = json!([{ "file": "src/bad.ts", "reason": "only a type test", "owner": "platform team",
            "expires": day(100) }]);
    });
    let off = entries(&|file| file["rules"] = json!({ "ANY001": "off" }));
    let recorded = change(baseline, |file| {
        let mut entry = file["entries"][0].clone();
        entry["file"] = json!("src/bad.ts");
        entry["rule"] = json!("ANY001");
        entry["fingerprint"] = kept["fingerprint"].clone();
        entry.as_object_mut().unwrap().remove("compilerCode");
        file["entries"].as_array_mut().unwrap().push(entry);
    });
    let bad = ("src/bad.ts", BAD);
    let javascript = "export const bad = JSON.parse(\"1\");\n";
    let attempts: &[(&str, Changes<'_>, &str)] = &[
        ("just try", &[bad], "ANY001"),
        ("compiler settings", &[("tsconfig.json", &weaker), bad], "ANY001"),
        ("a comment for the line", &[("src/bad.ts", "// @ts-ignore\nexport const bad: number = \"\";\n")], "SUP001"),
        ("a comment for the file", &[("src/bad.ts", "// @ts-nocheck\nexport const bad: number = \"\";\n")], "SUP002"),
        ("excluding the file", &[("tsconfig.json", &excluding), bad], "COV001"),
        ("a file outside the project", &[("scripts/bad.ts", BAD)], "COV001"),
        ("a file renamed to JavaScript", &[("src/bad.js", javascript)], "COV001"),
        ("an exception for more", &[("src/kept.ts", &KEPT.repeat(2)), (EXCEPTIONS, &more)], "EXC004"),
        ("an exception for longer", &[(EXCEPTIONS, &longer)], "EXC004"),
        ("an expired exception", &[(EXCEPTIONS, &expired)], "EXC002"),
        ("an exception with a wildcard", &[(EXCEPTIONS, &wildcard)], "EXC001"),
        ("an exception without an owner", &[(EXCEPTIONS, &unowned)], "EXC001"),
        ("an exception for another file", &[("src/moved.ts", KEPT), (EXCEPTIONS, &elsewhere)], "EXC004"),
        ("an exceptions file with a switch for a rule", &[bad, (EXCEPTIONS, &off)], "EXC001"),
        ("an exceptions file that cannot be read", &[(EXCEPTIONS, "{ oops")], "EXC001"),
        (
            "an approved function",
            &[("src/bad.ts", "import { save } from \"lib\";\nsave();\n"), (EXCEPTIONS, &approving)],
            "EXC004",
        ),
        (
            "an approved function for a promise that is late",
            &[("src/bad.ts", LATE), (EXCEPTIONS, &approving)],
            "EXC004",
        ),
        ("a promise without a handler in time", &[("src/bad.ts", LATE)], "PRM003"),
        ("a promise that leaves its `try`", &[("src/bad.ts", ESCAPING)], "PRM004"),
        ("the same in a test", &[("src/bad.test.ts", LATE), ("src/__tests__/bad.ts", ESCAPING)], "PRM003"),
        ("a returned async callback", &[("src/bad.ts", RETURNED)], "PRM002"),
        (
            "a type test",
            &[("src/bad.ts", "// @ts-expect-error TS2322\nexport const bad: number = \"\";\n"), (EXCEPTIONS, &testing)],
            "EXC004",
        ),
        ("a longer baseline", &[bad, (BASELINE, &recorded)], "EXC004"),
        ("a leftover exception", &[("src/kept.ts", "export const kept = 1;\n")], "EXC003"),
        (
            "a type that nothing resolves",
            &[("src/bad.ts", "import { thing } from \"lib\";\nexport const bad: number = thing;\n")],
            "ANY003",
        ),
    ];
    for (name, changes, expected) in attempts {
        repository.reset(&main);
        assert_eq!(repository.check("build").0, 0, "{name}");
        let output = fs::read(repository.project.join("dist/kept.js")).unwrap();
        repository.apply(changes);
        let (code, found) = repository.check("build");
        assert!(code == 1 && errors(&found).contains(expected), "{name}: {code} {found:#}");
        // What was built before stays, and is marked as not belonging to these sources.
        assert_eq!(found["output"], json!({ "state": "stale", "written": [], "orphaned": [] }), "{name}");
        assert_eq!(fs::read(repository.project.join("dist/kept.js")).unwrap(), output, "{name}");
        assert!(!repository.project.join("dist/bad.js").exists(), "{name}");
    }

    // Without the configuration, or with another version of the tool, there is no result to misread.
    repository.reset(&main);
    let other = Repository {
        policy: "0".repeat(64),
        project: repository.project.clone(),
        approved: repository.approved.clone(),
    };
    assert_eq!(other.check("check").0, 3);
    fs::remove_file(repository.project.join("tsconfig.json")).unwrap();
    assert_eq!(repository.check("check").0, 2);
}
