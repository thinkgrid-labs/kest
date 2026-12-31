//! Kest changes and removes only its own files. Everything named `precious` here belongs to whoever runs it.
//!
//! `.strict-new` and `.strict-old` were the temporary names before 0.1.0 was released. A run removed whatever had them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use common::{files, report, scratch, write};

const GOOD: &str = "export const a: number = 1;\n";
const BAD: &str = "export const a: any = 1;\n";

/// A symbolic link, or on Windows a junction, which needs no special right.
fn link_directory(target: &Path, link: &Path) {
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        // `mklink` takes `/` for the start of an option.
        let native = |path: &Path| path.to_string_lossy().replace('/', "\\");
        let mut command = std::process::Command::new("cmd");
        let made = command.args(["/C", "mklink", "/J"]).arg(native(link)).arg(native(target)).output().unwrap();
        assert!(made.status.success(), "{made:?}");
    }
}

/// An empty directory beside the project, for what a link leads to.
fn outside(project: &Path) -> PathBuf {
    let directory = project.with_extension("outside");
    if directory.exists() {
        fs::remove_dir_all(&directory).unwrap();
    }
    fs::create_dir(&directory).unwrap();
    directory
}

/// Every file with its contents, without what belongs to Kest: the record, the lock and the file for git.
fn contents(directory: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let own = [".gitignore", "lock", "tsconfig.json.output.json"].map(|name| Path::new(".kest").join(name));
    let all = files(directory).into_iter().filter(|path| !own.iter().any(|own| path.ends_with(own)));
    all.map(|path| (path.clone(), fs::read(path).unwrap())).collect()
}

fn precious(directory: &Path, names: &[&str]) {
    for name in names {
        write(directory, name, "precious");
    }
}

#[test]
fn a_refused_directory_keeps_its_files() {
    let directory = scratch("ownership-linked", &[("src/a.ts", GOOD)]);
    let outside = outside(&directory);
    precious(&outside, &["a.js", "a.js.strict-new", "a.js.strict-old", "a.d.ts.strict-new"]);
    link_directory(&outside, &directory.join("dist"));
    let before = contents(&outside);
    for _ in 0..2 {
        assert_eq!(report(&directory, &["build"]).0, 3);
        assert_eq!(contents(&outside), before);
    }
}

#[test]
fn a_refused_directory_behind_another_link_keeps_its_files() {
    let directory = scratch("ownership-nested", &[("src/deep/a.ts", GOOD)]);
    let outside = outside(&directory);
    precious(&outside, &["far/a.js.strict-new", "far/a.d.ts.strict-new"]);
    link_directory(&outside.join("far"), &outside.join("near/deep"));
    link_directory(&outside.join("near"), &directory.join("dist"));
    let before = contents(&outside);
    assert_eq!(report(&directory, &["build"]).0, 3);
    assert_eq!(contents(&outside), before);
}

/// `a.js` is staged before the link is found. It is taken back, and nothing else is.
#[test]
fn a_refusal_after_a_staged_file_changes_nothing() {
    let directory = scratch("ownership-staged", &[("src/a.ts", GOOD), ("src/sub/b.ts", GOOD), ("src/z.ts", GOOD)]);
    let outside = outside(&directory);
    precious(&outside, &["b.js", "b.js.strict-new", "b.d.ts.strict-new"]);
    precious(&directory, &["dist/a.js", "dist/a.js.strict-new", "dist/a.js.strict-old", "dist/z.js.strict-new"]);
    link_directory(&outside, &directory.join("dist/sub"));
    let before = (contents(&directory), contents(&outside));
    assert_eq!(report(&directory, &["build"]).0, 3);
    assert_eq!((contents(&directory), contents(&outside)), before);
}

/// `z.js` is a directory, which is found only when the other files are in place.
#[test]
fn a_build_that_cannot_finish_puts_everything_back() {
    let directory = scratch("ownership-swap", &[("src/a.ts", GOOD), ("src/z.ts", GOOD)]);
    precious(&directory, &["dist/a.js", "dist/a.js.strict-new", "dist/a.js.strict-old", "dist/z.js/inside"]);
    let before = contents(&directory);
    assert_eq!(report(&directory, &["build"]).0, 3);
    assert_eq!(contents(&directory), before);
}

#[test]
fn a_build_that_passes_changes_only_its_output() {
    let directory = scratch("ownership-passes", &[("src/a.ts", GOOD)]);
    let own = ["dist/a.js.strict-new", "dist/a.js.strict-old", ".kest/tsconfig.json.output.json.strict-new"];
    precious(&directory, &own);
    precious(&directory, &["dist/a.js", ".kest/lock"]);
    let before = contents(&directory);
    for _ in 0..2 {
        assert_eq!(report(&directory, &["build"]).0, 0);
        let mut after = contents(&directory);
        assert!(after.remove(&directory.join("dist/a.d.ts")).is_some());
        assert_ne!(after.insert(directory.join("dist/a.js"), b"precious".to_vec()).unwrap(), b"precious");
        assert_eq!(after, before);
    }
    assert_eq!(fs::read_to_string(directory.join(".kest/lock")).unwrap(), "precious");
}

/// There is output of an earlier build, so a build with violations has a record to change.
#[test]
fn a_build_with_violations_changes_only_the_record() {
    let directory = scratch("ownership-violations", &[("src/a.ts", GOOD)]);
    assert_eq!(report(&directory, &["build"]).0, 0);
    write(&directory, "src/a.ts", BAD);
    precious(&directory, &[".kest/tsconfig.json.output.json.strict-new", "dist/a.js.strict-new"]);
    let before = contents(&directory);
    assert_eq!(report(&directory, &["build"]).0, 1);
    assert_eq!(contents(&directory), before);
}

#[test]
fn a_baseline_changes_only_the_baseline() {
    let directory = scratch("ownership-baseline", &[("src/a.ts", BAD)]);
    precious(&directory, &["strict-baseline.json.strict-new", "strict-baseline.json.strict-old"]);
    let expires = kest_core::Date::today().plus_days(30).to_string();
    let create = ["baseline", "--owner", "me", "--reason", "known and planned", "--expires", expires.as_str()];
    let baseline = directory.join("strict-baseline.json");
    let before = contents(&directory);
    let without = |mut all: BTreeMap<PathBuf, Vec<u8>>| {
        assert!(all.remove(&baseline).is_some());
        all
    };
    assert_eq!(report(&directory, &create).0, 0);
    assert_eq!(without(contents(&directory)), before);
    // A second one is refused, and the first stays.
    let made = contents(&directory);
    assert_eq!(report(&directory, &create).0, 2);
    assert_eq!(contents(&directory), made);
    write(&directory, "src/a.ts", GOOD);
    let before = without(contents(&directory));
    report(&directory, &["baseline", "--shrink"]);
    assert_eq!(without(contents(&directory)), before);
    assert_ne!(contents(&directory).get(&baseline), made.get(&baseline));
}
