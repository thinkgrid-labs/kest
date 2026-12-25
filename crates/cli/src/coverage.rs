//! Finds source near the project that nothing checks.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use kest_core::exceptions::absolute;

/// Most directory entries looked at.
const MAX_ENTRIES: usize = 1_000_000;

const TYPESCRIPT: [&str; 4] = [".ts", ".tsx", ".mts", ".cts"];
/// JavaScript extensions, each with the declaration that describes such a file.
const JAVASCRIPT: [(&str, &str); 4] = [(".js", ".d.ts"), (".jsx", ".d.ts"), (".mjs", ".d.mts"), (".cjs", ".d.cts")];

/// Absolute paths of the sources under `base` that are not in `covered`, sorted.
///
/// That is every TypeScript file that is not a declaration, and JavaScript that a checked declaration vouches for:
/// nothing compares the two. Packages, hidden directories and symbolic links are left out.
///
/// # Errors
/// When there are too many files to look at all of them.
pub(crate) fn uncovered(base: &str, covered: &BTreeSet<&str>) -> Result<Vec<String>, String> {
    let mut found = BTreeSet::new();
    let mut directories = vec![PathBuf::from(base)];
    let mut left = MAX_ENTRIES;
    while let Some(directory) = directories.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            // What is in there is not known, so the directory itself is reported.
            found.insert(shown(&directory));
            continue;
        };
        for entry in entries.flatten() {
            left = left
                .checked_sub(1)
                .ok_or_else(|| format!("more than {MAX_ENTRIES} files under `{base}`; check a smaller directory"))?;
            let (name, path) = (entry.file_name(), entry.path());
            let name = name.to_string_lossy();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    if !name.starts_with('.') && name != "node_modules" {
                        directories.push(path);
                    }
                }
                Ok(kind) if kind.is_file() && needs_a_check(&shown(&path), covered) => {
                    found.insert(shown(&path));
                }
                _ => {}
            }
        }
    }
    if !found.is_empty() {
        // The compiler resolves symbolic links, so the same file can have been checked under another name.
        let real: BTreeSet<PathBuf> = covered.iter().filter_map(|path| std::fs::canonicalize(path).ok()).collect();
        found.retain(|path| !std::fs::canonicalize(path).is_ok_and(|path| real.contains(&path)));
    }
    Ok(found.into_iter().collect())
}

fn needs_a_check(path: &str, covered: &BTreeSet<&str>) -> bool {
    if covered.contains(path) {
        return false;
    }
    let is_declaration = [".d.ts", ".d.mts", ".d.cts"].iter().any(|extension| path.ends_with(extension));
    let is_typescript = TYPESCRIPT.iter().any(|extension| path.ends_with(extension)) && !is_declaration;
    let is_vouched_for = JAVASCRIPT.iter().any(|(extension, declaration)| {
        path.strip_suffix(extension).is_some_and(|stem| covered.contains(format!("{stem}{declaration}").as_str()))
    });
    is_typescript || is_vouched_for
}

fn shown(path: &Path) -> String {
    absolute("", &path.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typescript_and_javascript_behind_a_declaration_need_a_check() {
        let covered = BTreeSet::from(["/p/a.ts", "/p/b.d.ts", "/p/c.d.mts"]);
        for (path, expected) in [
            ("/p/a.ts", false),
            ("/p/a.js", false),
            ("/p/x.ts", true),
            ("/p/x.tsx", true),
            ("/p/x.mts", true),
            ("/p/x.d.ts", false),
            ("/p/x.js", false),
            ("/p/b.js", true),
            ("/p/b.jsx", true),
            ("/p/b.mjs", false),
            ("/p/c.mjs", true),
        ] {
            assert_eq!(needs_a_check(path, &covered), expected, "{path}");
        }
    }
}
