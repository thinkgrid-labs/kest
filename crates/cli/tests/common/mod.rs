//! What the test files share.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

pub const BIN: &str = env!("CARGO_BIN_EXE_kest");

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

pub fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A fresh copy of a fixture, so that tests never write into the repository.
pub fn project(fixture: &str, test: &str) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test).join(fixture);
    if directory.exists() {
        fs::remove_dir_all(&directory).unwrap();
    }
    copy(&fixtures().join(fixture), &directory);
    directory
}

pub fn run(directory: &Path, args: &[&str]) -> Output {
    Command::new(BIN).args(args).current_dir(directory).output().unwrap()
}

pub fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| panic!("{error}: {output:?}"))
}

pub fn files(directory: &Path) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.insert(path);
        }
    }
    found
}

/// One line per diagnostic: severity, code, position and the compiler's own code.
pub fn outline(report: &Value) -> String {
    let mut out = String::new();
    for diagnostic in report["diagnostics"].as_array().unwrap() {
        let place = match &diagnostic["location"] {
            Value::Null => "-".to_owned(),
            location => format!(
                "{}:{}:{}",
                location["file"].as_str().unwrap(),
                location["start"]["line"],
                location["start"]["column"]
            ),
        };
        let origin = diagnostic["compilerCode"].as_str().unwrap_or("-");
        writeln!(
            out,
            "{} {} {place} {origin}",
            diagnostic["severity"].as_str().unwrap(),
            diagnostic["code"].as_str().unwrap()
        )
        .unwrap();
    }
    out
}

/// A new project of `files`, given as path and text. A `tsconfig.json` is added unless there is one.
pub fn scratch(test: &str, given: &[(&str, &str)]) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
    if directory.exists() {
        fs::remove_dir_all(&directory).unwrap();
    }
    fs::create_dir_all(&directory).unwrap();
    write(&directory, "tsconfig.json", TSCONFIG);
    for (path, text) in given {
        write(&directory, path, text);
    }
    directory
}

/// The same with the declarations of the packages that the security rules know, among them those of Node.js.
pub fn scratch_with_libraries(test: &str, given: &[(&str, &str)]) -> PathBuf {
    let config = TSCONFIG.replacen(
        "\"types\": []",
        "\"types\": [\"node\"], \"lib\": [\"es2022\"], \"experimentalDecorators\": true",
        1,
    );
    let directory = scratch(test, &[("tsconfig.json", &config), ("package.json", "{ \"type\": \"module\" }")]);
    copy(&fixtures().join("libraries"), &directory.join("node_modules"));
    for (path, text) in given {
        write(&directory, path, text);
    }
    directory
}

pub const TSCONFIG: &str = r#"{
  "compilerOptions": {
    "target": "es2022", "module": "nodenext", "types": [], "rootDir": "src", "outDir": "dist", "declaration": true
  },
  "include": ["src"]
}"#;

pub fn write(directory: &Path, path: &str, text: &str) {
    let path = directory.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Runs a command with JSON output, and returns the exit code and the report.
pub fn report(directory: &Path, args: &[&str]) -> (i32, Value) {
    let mut full = vec!["--format", "json"];
    full.extend(args);
    let output = run(directory, &full);
    (output.status.code().unwrap(), json(&output))
}

/// The codes of the diagnostics that are errors, in report order.
pub fn errors(report: &Value) -> Vec<&str> {
    let diagnostics = report["diagnostics"].as_array().unwrap();
    diagnostics.iter().filter(|one| one["severity"] == "error").map(|one| one["code"].as_str().unwrap()).collect()
}

pub fn names(group: &str) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(fixtures().join(group))
        .unwrap()
        .map(|entry| format!("{group}/{}", entry.unwrap().file_name().into_string().unwrap()))
        .collect();
    names.sort();
    assert_ne!(names, Vec::<String>::new());
    names
}
