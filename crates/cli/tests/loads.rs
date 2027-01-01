//! Code that a checked source starts by a path, other than with `import`, and that nothing checks.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::fmt::Write as _;
use std::path::Path;

use common::{errors, report, scratch_with_libraries, write};
use serde_json::json;

const SCRIPT: &str = "globalThis.x = JSON.parse(\"1\");\n";
const MODULE: &str = "import { createRequire } from \"node:module\";\n";
const THREADS: &str = "import { Worker } from \"node:worker_threads\";\n";

/// A tsconfig that compiles `src` into `dist/src`, with `more` in front of its compiler options.
fn config(more: &str) -> String {
    format!(
        "{{ \"compilerOptions\": {{ {more} \"target\": \"es2022\", \"module\": \"nodenext\", \"types\": [\"node\"], \
         \"lib\": [\"es2022\"], \"rootDir\": \".\", \"outDir\": \"dist\" }}, \"include\": [\"src\"] }}"
    )
}

/// Checks a project, and returns the exit code with `--require-coverage` and the files that COV001 names. Nothing else may
/// be wrong with it.
fn named(test: &str, given: &[(&str, &str)]) -> (i32, serde_json::Value) {
    let directory = scratch_with_libraries(test, &[("tsconfig.json", &config(""))]);
    for (path, text) in given {
        write(&directory, path, text);
    }
    let (code, strict) = report(&directory, &["check", "--require-coverage"]);
    assert!(errors(&strict).iter().all(|&code| code == "COV001"), "{test}: {strict:#}");
    (code, strict["uncovered"].clone())
}

/// Each form, and what CI, a plain check and a build say about it.
#[test]
fn a_script_that_is_loaded_by_its_path_is_named() {
    let required = |text: &str| ("src/index.cts", text.to_owned());
    let module = |text: &str| ("src/index.ts", format!("{MODULE}{text}"));
    let thread = |text: &str| ("src/index.ts", format!("{THREADS}{text}"));
    for (name, (file, index), script) in [
        ("require", required("require(\"../lib/x.js\");"), "lib/x.js"),
        ("extensionless", required("require(\"../lib/x\");"), "lib/x.js"),
        ("directory", required("require(`../lib`);"), "lib/index.js"),
        ("renamed", required("const load = require;\nload(\"../lib/x.js\");"), "lib/x.js"),
        // Nothing is compiled for this line, so it is still the function of Node.js that runs.
        (
            "declared",
            required("export {};\ndeclare const require: (path: string) => unknown;\nrequire(\"../lib/x.js\");"),
            "lib/x.js",
        ),
        ("assigned", required("require = require;\nrequire(\"../lib/x.js\");"), "lib/x.js"),
        ("hidden", required("require(\"../.old/x.js\");"), ".old/x.js"),
        ("typescript", required("require(\"../.old/x.cts\");"), ".old/x.cts"),
        ("made", module("createRequire(import.meta.url)(\"../lib/x.cjs\");"), "lib/x.cjs"),
        (
            "made-require",
            module("const require = createRequire(import.meta.url);\nrequire(\"../lib/x.cjs\");"),
            "lib/x.cjs",
        ),
        (
            "made-alias",
            module("const a = createRequire;\nconst b = a(import.meta.url);\nconst c = b;\nc(\"../lib/x.cjs\");"),
            "lib/x.cjs",
        ),
        ("worker", thread("new Worker(new URL(\"../lib/x.js\", import.meta.url));"), "lib/x.js"),
        (
            "worker-url",
            thread("const at = new URL(\"../lib/x.js\", import.meta.url);\nnew Worker(at, {});"),
            "lib/x.js",
        ),
        // An address and not the path of a module.
        ("worker-plain", thread("new Worker(new URL(\"%2e%2e/lib/x.js?a#b\", import.meta.url));"), "lib/x.js"),
    ] {
        let given = [(file, index.as_str()), (script, SCRIPT)];
        let test = format!("loads-{name}");
        assert_eq!(named(&test, &given), (1, json!([script])), "{name}");
        let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(&test);
        let (code, lenient) = report(&directory, &["check"]);
        assert_eq!((code, &lenient["uncovered"]), (0, &json!([script])), "{name}: {lenient:#}");
        write(&directory, "approved/README.md", "");
        let (code, trusted) = report(&directory, &["check", "--require-coverage", "--trusted", "approved"]);
        assert_eq!((code, errors(&trusted)), (1, vec!["COV001"]), "{name}");
        let (code, build) = report(&directory, &["build", "--require-coverage"]);
        assert_eq!((code, errors(&build)), (1, vec!["COV001"]), "{name}");
        assert!(!directory.join("dist").exists(), "{name}");
    }
}

/// What is checked, made by the build, or no source of the project.
#[test]
fn checked_and_foreign_files_are_fine() {
    let good = "export const n = 1;\n";
    let cases: [(&str, &[(&str, &str)]); 5] = [
        (
            "checked",
            &[
                ("src/index.cts", "require(\"./x\"); require(\"./x.cjs\"); require(\"./y.js\");"),
                ("src/x.cts", good),
                ("src/y.ts", good),
            ],
        ),
        (
            "data",
            &[
                (
                    "src/index.cts",
                    "require(\"../lib/x.json\"); require(\"../lib/x.css\"); require(\"../lib/none.js\");",
                ),
                ("lib/x.json", "{}"),
                ("lib/x.css", ""),
            ],
        ),
        (
            "packages",
            &[
                ("src/index.cts", "require(\"lib\"); require(\"node:fs\"); require(\"../node_modules/lib/index.js\");"),
                ("node_modules/lib/index.js", SCRIPT),
            ],
        ),
        (
            "worker",
            &[
                (
                    "src/index.ts",
                    "import { Worker } from \"node:worker_threads\";\nexport const w = new Worker(new URL(\"./w.js\", import.meta.url));",
                ),
                ("src/w.ts", good),
            ],
        ),
        (
            "output",
            &[
                (
                    "src/index.ts",
                    "import { Worker } from \"node:worker_threads\";\nexport const w = [new Worker(new URL(\"../dist/src/w.js\", import.meta.url)), new Worker(new URL(\"./bundle.js\", import.meta.url))];",
                ),
                ("src/w.ts", good),
                ("dist/src/w.js", SCRIPT),
                ("dist/src/bundle.js", SCRIPT),
            ],
        ),
    ];
    for (name, given) in cases {
        assert_eq!(named(&format!("loads-fine-{name}"), given), (0, json!([])), "{name}");
    }
}

/// What only has the name of a function that loads files.
#[test]
fn other_functions_with_these_names_are_fine() {
    let cases: [(&str, &[(&str, &str)]); 8] = [
        (
            "parameter",
            &[
                (
                    "src/index.ts",
                    "export const f = (require: (path: string) => void): void => { require(\"../lib/x.js\"); };",
                ),
                ("lib/x.js", SCRIPT),
            ],
        ),
        (
            "function",
            &[
                (
                    "src/index.ts",
                    "const require = (path: string): string => path;\nexport const n = require(\"../lib/x.js\");",
                ),
                ("lib/x.js", SCRIPT),
            ],
        ),
        (
            "import",
            &[
                ("src/index.ts", "import { require } from \"./r.js\";\nexport const n = require(\"../lib/x.js\");"),
                ("src/r.ts", "export const require = (path: string): string => path;"),
                ("lib/x.js", SCRIPT),
            ],
        ),
        (
            "made",
            &[
                (
                    "src/index.ts",
                    "const createRequire = (from: string) => (path: string): string => from + path;\nexport const n = createRequire(import.meta.url)(\"../lib/x.cjs\");",
                ),
                ("lib/x.cjs", SCRIPT),
            ],
        ),
        (
            "class",
            &[
                (
                    "src/index.ts",
                    "class Worker { at: URL; constructor(at: URL) { this.at = at; } }\nexport const w = new Worker(new URL(\"../lib/x.js\", import.meta.url));",
                ),
                ("lib/x.js", SCRIPT),
            ],
        ),
        // What has the method is a class and not a call, so there is no address to ask for.
        (
            "method",
            &[
                (
                    "src/index.ts",
                    "import { Agent } from \"node:https\";\nexport class Own extends Agent { from(): void { this.load(\"../lib/x.js\"); } }",
                ),
                (
                    "src/agent.d.ts",
                    "declare module \"https\" { interface Agent { load(path: string): void } }\nexport {};",
                ),
                ("lib/x.js", SCRIPT),
            ],
        ),
        (
            "elsewhere",
            &[
                (
                    "src/index.ts",
                    "import { Worker } from \"node:worker_threads\";\nexport const w = [new Worker(new URL(\"https://example.com/x.js\", import.meta.url)), new Worker(new URL(\"../lib/x.js\", \"https://example.com\"))];",
                ),
                ("lib/x.js", SCRIPT),
            ],
        ),
        (
            "read",
            &[("src/index.ts", "export const at = new URL(\"../lib/x.js\", import.meta.url);"), ("lib/x.js", SCRIPT)],
        ),
    ];
    for (name, given) in cases {
        assert_eq!(named(&format!("loads-fine-{name}"), given), (0, json!([])), "{name}");
    }
}

/// JavaScript that the project includes is checked, also if it is only loaded by its path.
#[test]
fn allow_js_covers_what_is_loaded() {
    let index = "require(\"./x.js\");\n";
    let given = [("tsconfig.json", config("\"allowJs\": true,")), ("src/index.cts", index.into())];
    let given: Vec<(&str, &str)> = given.iter().map(|(path, text)| (*path, text.as_str())).collect();
    let directory = scratch_with_libraries("loads-allow-js", &given);
    write(&directory, "src/x.js", "export const n = 1;\n");
    assert_eq!(report(&directory, &["check", "--require-coverage"]).1["uncovered"], json!([]));
    // Outside of `include`, the compiler does not look at it, and says nothing.
    write(&directory, "src/index.cts", "require(\"../lib/x.js\");\n");
    write(&directory, "lib/x.js", SCRIPT);
    assert_eq!(report(&directory, &["check", "--require-coverage"]).1["uncovered"], json!(["lib/x.js"]));
}

/// Another project of the same run can be the one that checks the file.
#[test]
fn a_worker_can_belong_to_another_project() {
    let project = "{ \"compilerOptions\": { \"composite\": true, \"target\": \"es2022\", \"module\": \"nodenext\", \
                   \"types\": [\"node\"], \"lib\": [\"es2022\"], \"rootDir\": \".\", \"outDir\": \"dist\" } }";
    let index = format!("{THREADS}export const w = new Worker(new URL(\"../jobs/w.js\", import.meta.url));\n");
    let both = "{ \"files\": [], \"references\": [{ \"path\": \"app\" }, { \"path\": \"jobs\" }] }";
    let directory = scratch_with_libraries(
        "loads-projects",
        &[
            ("tsconfig.json", both),
            ("app/tsconfig.json", project),
            ("jobs/tsconfig.json", project),
            ("app/index.ts", &index),
            ("jobs/w.ts", "export const n = 1;\n"),
        ],
    );
    let (code, found) = report(&directory, &["check", "--require-coverage"]);
    assert_eq!((code, &found["uncovered"]), (0, &json!([])), "{found:#}");
    // Nobody checks it if only the one is looked at.
    let (code, found) = report(&directory, &["check", "--require-coverage", "-p", "app"]);
    assert_eq!((code, errors(&found)), (1, vec!["COV001"]), "{found:#}");
}

/// A path that is right only for the compiled file, which is what runs. Nothing else would notice it.
#[test]
fn a_path_from_the_output_is_followed() {
    let directory = scratch_with_libraries("loads-from-output", &[("lib/x.js", SCRIPT)]);
    let config = config("").replacen(
        "\"rootDir\": \".\", \"outDir\": \"dist\"",
        "\"rootDir\": \"src\", \"outDir\": \"out/a/b\"",
        1,
    );
    write(&directory, "tsconfig.json", &config);
    write(&directory, "src/index.cts", "require(\"../../../lib/x.js\");\n");
    assert_eq!(report(&directory, &["check", "--require-coverage"]).1["uncovered"], json!(["lib/x.js"]));
}

/// Links, or junctions on Windows, lead to the same file. Whether it is installed depends on where it is.
#[test]
fn a_link_does_not_hide_or_invent_a_script() {
    let directory = scratch_with_libraries(
        "loads-links",
        &[
            ("tsconfig.json", &config("")),
            ("old/x.js", SCRIPT),
            ("src/in/y.cts", "export const n = 1;\n"),
            ("packages/b/x.js", SCRIPT),
        ],
    );
    link(&directory.join("src/old"), &directory.join("old"));
    link(&directory.join("near"), &directory.join("src/in"));
    link(&directory.join("node_modules/b"), &directory.join("packages/b"));
    link(&directory.join("vendor"), &directory.join("node_modules/zod"));
    write(&directory, "node_modules/zod/x.js", SCRIPT);
    for (path, expected) in [
        ("./old/x.js", json!(["old/x.js"])),
        ("../near/y.cjs", json!([])),
        ("../node_modules/b/x.js", json!(["packages/b/x.js"])),
        ("../vendor/x.js", json!([])),
    ] {
        write(&directory, "src/index.cts", &format!("require(\"{path}\");\n"));
        let (_, found) = report(&directory, &["check", "--require-coverage"]);
        assert_eq!(found["uncovered"], expected, "{path}: {found:#}");
    }
}

/// A symbolic link, or on Windows a junction, which needs no special right.
fn link(from: &Path, to: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, from).unwrap();
    #[cfg(windows)]
    {
        // `mklink` takes `/` for the start of an option.
        let native = |path: &Path| path.to_str().unwrap().replace('/', "\\");
        let mut command = std::process::Command::new("cmd");
        let made = command.args(["/C", "mklink", "/J"]).arg(native(from)).arg(native(to)).output().unwrap();
        assert!(made.status.success(), "{made:?}");
    }
}

/// Each path takes a step of the budget that one file has, so a file full of them ends in time.
#[test]
fn thousands_of_paths_are_followed() {
    let mut index = String::new();
    for n in 0..5000 {
        writeln!(index, "require(\"../lib/x{n}.js\"); require(\"../lib/x.js\");").unwrap();
    }
    assert_eq!(named("loads-many", &[("src/index.cts", &index), ("lib/x.js", SCRIPT)]), (1, json!(["lib/x.js"])));
}
