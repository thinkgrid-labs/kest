//! `init`: a first `tsconfig.json`.

use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

const NAME: &str = "tsconfig.json";

/// An ordinary configuration. The locked settings are in it only so that editors show the same errors.
const TEXT: &str = r#"{
  "compilerOptions": {
    "target": "es2023",
    "module": "nodenext",
    "rootDir": "src",
    "outDir": "dist",
    // Packages with global types, such as "node" after installing @types/node.
    "types": [],

    // Kest always checks with these. They are here so that your editor shows the same errors.
    "strict": true,
    "noFallthroughCasesInSwitch": true,
    "noImplicitReturns": true,
    "noUncheckedIndexedAccess": true
  },
  "include": ["src"]
}
"#;

/// Writes the configuration into `directory`, unless there is one, and returns its path.
pub(crate) fn init(directory: Option<&Path>) -> Result<PathBuf, String> {
    let path = directory.unwrap_or(Path::new("")).join(NAME);
    // Fails on anything that is already there, also on a link that leads nowhere.
    let file = std::fs::File::create_new(&path);
    file.and_then(|mut file| file.write_all(TEXT.as_bytes())).map_err(|error| match error.kind() {
        ErrorKind::AlreadyExists => {
            format!("`{}` already exists and was not changed; run `kest check`", path.display())
        }
        _ => format!("cannot write `{}`: {error}", path.display()),
    })?;
    Ok(path)
}
