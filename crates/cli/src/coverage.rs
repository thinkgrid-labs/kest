//! Finds source near the project that nothing checks.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use kest_core::Compiled;
use kest_core::exceptions::absolute;

/// Most directory entries looked at.
const MAX_ENTRIES: usize = 1_000_000;

const TYPESCRIPT: [&str; 4] = [".ts", ".tsx", ".mts", ".cts"];
/// JavaScript extensions, each with the declaration that describes such a file.
const JAVASCRIPT: [(&str, &str); 4] = [(".js", ".d.ts"), (".jsx", ".d.ts"), (".mjs", ".d.mts"), (".cjs", ".d.cts")];

/// Extensions of compiled files, each with one that the source can have.
const COMPILED: [(&str, &str); 10] = [
    (".js", ".ts"),
    (".js", ".tsx"),
    (".js", ".js"),
    (".js", ".jsx"),
    (".jsx", ".tsx"),
    (".jsx", ".jsx"),
    (".mjs", ".mts"),
    (".mjs", ".mjs"),
    (".cjs", ".cts"),
    (".cjs", ".cjs"),
];

/// Absolute paths of the sources that are not in `covered`, sorted: those of `loaded`, which projects load from anywhere,
/// and those under `base`. What was `compiled` from a covered source is fine.
///
/// The latter are:
/// - every TypeScript file that is not a declaration
/// - JavaScript that a checked declaration vouches for: nothing compares the two
/// - JavaScript in a directory with checked sources, where a file could have been renamed to escape the check. In the
///   directory of a package or project it is taken for a tool's configuration, such as `eslint.config.js`.
///
/// Packages, hidden directories and symbolic links are left out.
///
/// # Errors
/// When there are too many files to look at all of them.
pub(crate) fn uncovered<'a>(
    base: &str,
    covered: &BTreeSet<&str>,
    loaded: impl Iterator<Item = &'a String>,
    compiled: &[Compiled],
) -> Result<Vec<String>, String> {
    let with_sources: BTreeSet<&str> =
        covered.iter().filter_map(|path| path.rsplit_once('/')).map(|(directory, _)| directory).collect();
    // What one project loads can be checked by another.
    let mut found: BTreeSet<String> = loaded.filter(|path| !is_compiled(path, compiled, covered)).cloned().collect();
    let mut directories = vec![PathBuf::from(base)];
    let mut left = MAX_ENTRIES;
    while let Some(directory) = directories.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            // What is in there is not known, so the directory itself is reported.
            found.insert(shown(&directory));
            continue;
        };
        let location = shown(&directory);
        let beside_sources = with_sources.contains(location.as_str())
            && location != base
            && !["package.json", "tsconfig.json"].iter().any(|name| directory.join(name).exists());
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
                Ok(kind) if kind.is_file() && needs_a_check(&shown(&path), covered, beside_sources) => {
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

fn needs_a_check(path: &str, covered: &BTreeSet<&str>, beside_sources: bool) -> bool {
    if covered.contains(path) {
        return false;
    }
    let is_declaration = [".d.ts", ".d.mts", ".d.cts"].iter().any(|extension| path.ends_with(extension));
    let is_typescript = TYPESCRIPT.iter().any(|extension| path.ends_with(extension)) && !is_declaration;
    let has = |stem: &str, extension: &str| covered.contains(format!("{stem}{extension}").as_str());
    let is_unchecked_javascript = JAVASCRIPT.iter().any(|(extension, declaration)| {
        path.strip_suffix(extension).is_some_and(|stem| {
            // Next to a source of the same name it is that source's compiled form.
            has(stem, declaration) || (beside_sources && !TYPESCRIPT.iter().any(|extension| has(stem, extension)))
        })
    });
    is_typescript || is_unchecked_javascript
}

/// Whether the JavaScript file `path` is what one of the projects writes for a source in `covered`.
fn is_compiled(path: &str, compiled: &[Compiled], covered: &BTreeSet<&str>) -> bool {
    compiled.iter().any(|Compiled { directory, sources }| {
        let inside = path.strip_prefix(directory.trim_end_matches('/')).filter(|rest| rest.starts_with('/'));
        inside.is_some_and(|rest| {
            COMPILED.iter().any(|(extension, source)| {
                let stem = rest.strip_suffix(extension);
                stem.is_some_and(|stem| {
                    covered.contains(format!("{}{stem}{source}", sources.trim_end_matches('/')).as_str())
                })
            })
        })
    })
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
        // Whether it needs a check in a package's own directory, and beside sources.
        for (path, expected) in [
            ("/p/a.ts", (false, false)),
            ("/p/a.js", (false, false)),
            ("/p/x.ts", (true, true)),
            ("/p/x.tsx", (true, true)),
            ("/p/x.mts", (true, true)),
            ("/p/x.d.ts", (false, false)),
            ("/p/x.js", (false, true)),
            ("/p/x.cjs", (false, true)),
            ("/p/x.json", (false, false)),
            ("/p/b.js", (true, true)),
            ("/p/b.jsx", (true, true)),
            ("/p/b.mjs", (false, true)),
            ("/p/c.mjs", (true, true)),
        ] {
            let actual = (needs_a_check(path, &covered, false), needs_a_check(path, &covered, true));
            assert_eq!(actual, expected, "{path}");
        }
    }

    #[test]
    fn only_the_output_of_a_covered_source_is_compiled() {
        let covered = BTreeSet::from(["/p/src/a.ts", "/p/src/in/b.mts"]);
        let compiled = [Compiled { directory: "/p/dist/".into(), sources: "/p/src".into() }];
        for (path, expected) in [
            ("/p/dist/a.js", true),
            ("/p/dist/in/b.mjs", true),
            ("/p/dist/b.mjs", false),
            ("/p/dist/a.mjs", false),
            ("/p/dist/other.js", false),
            ("/p/distant/a.js", false),
            ("/p/src/a.js", false),
        ] {
            assert_eq!(is_compiled(path, &compiled, &covered), expected, "{path}");
        }
    }
}
