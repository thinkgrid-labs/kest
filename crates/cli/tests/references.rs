//! Projects that reference other projects, and repositories of several packages.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use std::fs;
use std::path::Path;

use common::{errors, project, report, scratch, write};
use serde_json::Value;

const COMPOSITE: &str = r#"{
  "compilerOptions": {
    "target": "es2022", "module": "nodenext", "types": [], "composite": true, "rootDir": "src", "outDir": "dist"
  },
  "include": ["src"]
}"#;

/// `COMPOSITE` with a reference.
fn referencing(path: &str) -> String {
    COMPOSITE.replacen('{', &format!(r#"{{ "references": [{{ "path": "{path}" }}],"#), 1)
}

fn statuses(report: &Value) -> Vec<(&str, &str)> {
    let projects = report["projects"].as_array().unwrap().iter();
    projects.map(|one| (one["config"].as_str().unwrap(), one["status"].as_str().unwrap())).collect()
}

/// Two projects: `app` uses the function `load` of `base`.
fn pair(test: &str, base: &str) -> std::path::PathBuf {
    scratch(
        test,
        &[
            ("tsconfig.json", r#"{ "files": [], "references": [{ "path": "app" }] }"#),
            ("base/tsconfig.json", COMPOSITE),
            ("base/src/index.ts", base),
            ("app/tsconfig.json", &referencing("../base")),
            (
                "app/src/index.ts",
                "import { load } from \"../../base/src/index.js\";\nexport const port: number = load();\n",
            ),
        ],
    )
}

const GOOD: &str = "export const load = (): number => 1;\n";

#[test]
fn every_project_is_verified_in_order_and_built() {
    let directory = project("valid/references", "references");
    let (code, report) = report(&directory, &["build"]);
    assert_eq!(code, 0, "{report:#}");
    assert_eq!(report["strict"], true);
    assert_eq!(
        statuses(&report),
        [
            ("packages/base/tsconfig.json", "passed"),
            ("packages/api/tsconfig.json", "passed"),
            ("packages/app/tsconfig.json", "passed"),
            ("tsconfig.json", "solution"),
        ]
    );
    for file in ["base/dist/index.js", "base/dist/index.d.ts", "api/dist/deep/kinds.d.ts.map", "app/dist/index.js"] {
        assert!(directory.join("packages").join(file).is_file(), "{file}");
    }
}

#[test]
fn one_failing_project_means_no_output_at_all() {
    let directory = pair("no-partial-output", "export const load = (): string => \"1\";\n");
    let (code, report) = report(&directory, &["build"]);
    assert_eq!((code, errors(&report)), (1, vec!["TSC001"]));
    assert_eq!(statuses(&report)[..2], [("base/tsconfig.json", "passed"), ("app/tsconfig.json", "failed")]);
    assert!(!directory.join("base/dist").exists() && !directory.join("app/dist").exists());
}

/// `tsc` trusts the declarations on disk. Here they could be old, or written by hand to hide a problem.
#[test]
fn declarations_on_disk_are_not_trusted() {
    let directory = pair("untrusted-declarations", GOOD);
    assert_eq!(report(&directory, &["build"]).0, 0);
    write(&directory, "base/src/index.ts", "export const load = (): string => \"1\";\n");
    assert_eq!(errors(&report(&directory, &["check"]).1), ["TSC001"], "an old declaration hid the change");

    write(&directory, "base/src/index.ts", GOOD);
    write(&directory, "base/dist/ghost.d.ts", "export declare const ghost: number;\n");
    write(&directory, "app/src/index.ts", "export { ghost } from \"../../base/dist/ghost.js\";\n");
    assert_eq!(errors(&report(&directory, &["check"]).1), ["TSC001"], "a declaration without a source was accepted");
}

/// The state on disk after a failed build says that its output is old, for all projects.
#[test]
fn output_of_an_earlier_build_is_called_stale() {
    let directory = pair("stale-output", GOOD);
    let (_, first) = report(&directory, &["build"]);
    assert_eq!(first["output"]["state"], "current");
    write(&directory, "app/src/index.ts", "export const a: any = 1;\n");
    let (code, second) = report(&directory, &["build"]);
    assert_eq!((code, &second["output"]["state"]), (1, &Value::from("stale")));
    let record = fs::read_to_string(directory.join(".kest/tsconfig.json.output.json")).unwrap();
    assert!(record.contains("\"stale\""), "{record}");

    // A source that is gone leaves its output behind, which the next build says.
    fs::remove_file(directory.join("app/src/index.ts")).unwrap();
    write(&directory, "app/src/main.ts", "export const a = 1;\n");
    let (code, third) = report(&directory, &["build"]);
    assert_eq!((code, &third["output"]["state"]), (0, &Value::from("current")));
    assert_eq!(third["output"]["orphaned"], serde_json::json!(["app/dist/index.d.ts", "app/dist/index.js"]));
}

/// Repositories have projects for a `package.json` alone. One such project is fine, a run without any source is not.
#[test]
fn a_project_without_sources_does_not_stop_the_others() {
    let json = COMPOSITE.replace("\"include\": [\"src\"]", "\"files\": [\"src/data.json\"]");
    let json = json.replace("\"types\"", "\"resolveJsonModule\": true, \"types\"");
    let directory = pair("json-project", GOOD);
    write(&directory, "tsconfig.json", r#"{ "files": [], "references": [{ "path": "app" }, { "path": "data" }] }"#);
    write(&directory, "data/tsconfig.json", &json);
    write(&directory, "data/src/data.json", "{ \"a\": 1 }\n");
    let (code, all) = report(&directory, &["build"]);
    assert_eq!(code, 0, "{all:#}");
    assert_eq!(all["projects"][2]["files"], 0);
    assert_eq!(report(&directory, &["check", "-p", "data"]).0, 3);
}

/// Each project names the JavaScript that it imports, and the output of a referenced project is not taken for some.
#[test]
fn javascript_behind_a_declaration_is_named_in_its_own_project() {
    let base = "export { load } from \"./.legacy/store.js\";\n";
    let directory = pair("references-described", base);
    write(&directory, "base/src/.legacy/store.d.ts", "export declare const load: () => number;\n");
    assert_eq!(report(&directory, &["check"]).1["uncovered"], serde_json::json!([]));
    write(&directory, "base/src/.legacy/store.js", "export const load = () => JSON.parse(\"1\");\n");
    let (code, found) = report(&directory, &["check", "--require-coverage"]);
    assert_eq!((code, errors(&found)), (1, vec!["COV001"]), "{found:#}");
    assert_eq!(found["uncovered"], serde_json::json!(["base/src/.legacy/store.js"]));

    // Built, so that `dist` holds JavaScript and declarations.
    let directory = pair("references-built", GOOD);
    for _ in 0..2 {
        let (code, found) = report(&directory, &["build", "--require-coverage"]);
        assert_eq!((code, &found["uncovered"]), (0, &serde_json::json!([])), "{found:#}");
    }
}

/// A package can describe its own output by hand. What the build writes there was checked as its source, also for a
/// project that references it. What the build does not write was not.
#[test]
fn output_of_a_checked_source_is_not_named() {
    let config = |reference: &str| {
        format!(
            r#"{{ "compilerOptions": {{ "target": "es2022", "module": "nodenext", "types": [], "composite": true,
                "rootDir": "src", "outDir": "dist" }}, "include": ["src"], "references": [{reference}] }}"#
        )
    };
    let package = r##"{ "name": "base", "type": "module",
        "imports": { "#own/*": { "types": "./types/*.d.ts", "default": "./dist/*.js" } },
        "exports": { "./*": { "types": "./types/*.d.ts", "default": "./dist/*.js" } } }"##;
    let types = "export declare const load: () => number;\n";
    let directory = scratch(
        "references-output",
        &[
            ("tsconfig.json", r#"{ "files": [], "references": [{ "path": "app" }] }"#),
            ("base/package.json", package),
            ("base/tsconfig.json", &config("")),
            ("base/types/store.d.ts", types),
            ("base/types/other.d.ts", types),
            ("base/src/store.ts", GOOD),
            ("base/dist/store.js", "export const load = () => 1;\n"),
            ("base/dist/other.js", "export const load = () => JSON.parse(\"1\");\n"),
            ("app/tsconfig.json", &config(r#"{ "path": "../base" }"#)),
            ("app/package.json", r#"{ "type": "module" }"#),
        ],
    );
    let uses = |name: &str| format!("import {{ load }} from \"{name}\";\nexport const own = (): number => load();\n");
    write(&directory, "app/src/index.ts", "export const a = 1;\n");
    for (name, expected) in
        [("#own/store", serde_json::json!([])), ("#own/other", serde_json::json!(["base/dist/other.js"]))]
    {
        write(&directory, "base/src/use.ts", &uses(name));
        let (_, found) = report(&directory, &["check"]);
        assert_eq!((errors(&found), &found["uncovered"]), (vec![], &expected), "{name}: {found:#}");
    }
    #[cfg(unix)]
    {
        write(&directory, "base/src/use.ts", "export const b = 1;\n");
        link(&directory.join("app/node_modules/base"), "../../base");
        for (name, expected) in
            [("base/store", serde_json::json!([])), ("base/other", serde_json::json!(["base/dist/other.js"]))]
        {
            write(&directory, "app/src/index.ts", &uses(name));
            let (_, found) = report(&directory, &["check"]);
            assert_eq!((errors(&found), &found["uncovered"]), (vec![], &expected), "{name}: {found:#}");
        }
    }
}

#[cfg(unix)]
fn link(from: &Path, to: &str) {
    fs::create_dir_all(from.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(to, from).unwrap();
}

/// npm and Yarn link workspace packages into the root `node_modules`, pnpm into that of each package. Either way they
/// are this repository's own code.
#[cfg(unix)]
#[test]
fn a_linked_workspace_package_is_not_a_dependency() {
    for (name, at, to) in [
        ("hoisted", "node_modules/@w/base", "../../packages/base"),
        ("isolated", "packages/app/node_modules/@w/base", "../../../base"),
    ] {
        for (entry, preserve) in [("./src/index.ts", false), ("./src/index.ts", true), ("./dist/index.js", false)] {
            let package = format!(r#"{{ "name": "@w/base", "type": "module", "exports": "{entry}" }}"#);
            let app = r#"{ "compilerOptions": { "target": "es2022", "module": "esnext", "moduleResolution": "bundler",
                "types": [], "noEmit": true, "preserveSymlinks": PRESERVE }, "include": ["src"], "references": REFERENCES }"#;
            let references = if entry.contains("dist") { r#"[{ "path": "../base" }]"# } else { "[]" };
            let app = app.replace("PRESERVE", &preserve.to_string()).replace("REFERENCES", references);
            let directory = scratch(
                &format!("linked-{name}"),
                &[
                    ("packages/base/package.json", &package),
                    ("packages/base/tsconfig.json", COMPOSITE),
                    ("packages/base/src/index.ts", "export const load = (text: any): number => 1;\n"),
                    ("packages/app/tsconfig.json", &app),
                    (
                        "packages/app/src/index.ts",
                        "import { load } from \"@w/base\";\nexport const port: number = load(\"1\");\n",
                    ),
                ],
            );
            link(&directory.join(at), to);
            let (code, report) = report(&directory, &["check", "-p", "packages/app"]);
            assert_eq!((code, errors(&report)), (1, vec!["ANY001"]), "{name} {entry} {preserve}: {report:#}");
        }
    }
}

/// Source in a real dependency is not checked against the policy, which has to be visible.
#[test]
fn typescript_source_in_a_dependency_is_reported() {
    let directory = scratch(
        "source-dependency",
        &[
            ("package.json", r#"{ "type": "module" }"#),
            ("node_modules/lib/package.json", r#"{ "name": "lib", "type": "module", "exports": "./index.ts" }"#),
            ("node_modules/lib/index.ts", "export const load = (text: any): number => 1;\n"),
            ("src/index.ts", "import { load } from \"lib\";\nexport const port: number = load(\"1\");\n"),
        ],
    );
    let (code, lenient) = report(&directory, &["check"]);
    assert_eq!((code, &lenient["uncovered"]), (0, &serde_json::json!(["node_modules/lib/index.ts"])), "{lenient:#}");
    let (code, strict) = report(&directory, &["check", "--require-coverage"]);
    assert_eq!((code, errors(&strict)), (1, vec!["COV001"]));
}
