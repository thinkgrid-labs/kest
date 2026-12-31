//! Writes verified output to disk, all of it or none.
//!
//! Beside the project, in a directory that git ignores, a record says what the files on disk are:
//!
//! 1. The record is set to `incomplete`.
//! 2. Every new file is written beside its destination and compared with the digest of what was verified.
//! 3. Each destination is moved aside and the new file is moved into its place.
//! 4. The record is set to `current`, with the digest of every file, and the old files are removed.
//!
//! An error in between puts the old files and the old record back. If the process is killed in between, the record still
//! says `incomplete`, and the next successful build replaces every file.
//!
//! The project can write to the record too. It is therefore only used to describe the output, never to decide which
//! files to change or whether the project passes. It can also bring symbolic links, so nothing here writes through one:
//! otherwise a build of somebody else's project could change any file of the user.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use kest_core::exceptions::{absolute, relative};
use kest_core::{CommitApproval, Mount, OutputState, Status, sha256};
use serde::{Deserialize, Serialize};

/// Largest record read. It is only information, so a larger one is treated as unreadable.
const MAX_RECORD: u64 = 64 << 20;

/// What the files on disk are.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Record {
    version: u32,
    state: RecordState,
    /// Whether the build was a strict pass or a migration.
    pub(crate) verdict: String,
    pub(crate) policy_fingerprint: String,
    pub(crate) snapshot: String,
    files: Vec<RecordedFile>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum RecordState {
    Current,
    Stale,
    Incomplete,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct RecordedFile {
    /// Relative to the project directory.
    path: String,
    sha256: String,
}

/// Where the record of one project is kept.
pub(crate) struct Store {
    /// Absolute directory of the project.
    base: String,
    directory: PathBuf,
    record: PathBuf,
}

/// What an earlier build left behind.
enum Earlier {
    Nothing,
    Known(Record),
    /// There is a record, but it cannot be used.
    Unreadable,
}

impl Store {
    pub(crate) fn new(tool: &str, base: &str, config_name: &str) -> Self {
        let directory = Path::new(base).join(format!(".{tool}"));
        let record = directory.join(format!("{config_name}.output.json"));
        Self { base: base.to_owned(), directory, record }
    }

    fn read(&self) -> Earlier {
        match fs::metadata(&self.record) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Earlier::Nothing,
            Ok(data) if data.is_file() && data.len() <= MAX_RECORD => {}
            _ => return Earlier::Unreadable,
        }
        // As text, like all other JSON here: reading it from bytes would put a second copy of the reader into the program.
        let record = fs::read_to_string(&self.record).ok().and_then(|text| serde_json::from_str(&text).ok());
        record.map_or(Earlier::Unreadable, Earlier::Known)
    }

    fn write(&self, record: &Record) -> Result<(), String> {
        let text = serde_json::to_string_pretty(record).map_err(|error| format!("cannot write the record: {error}"))?;
        self.prepare()?;
        replace(&self.record, text.as_bytes())
    }

    /// Makes the directory of the record, which git ignores.
    fn prepare(&self) -> Result<(), String> {
        refuse_link(&self.directory)?;
        let ignore = self.directory.join(".gitignore");
        let ignored = fs::create_dir_all(&self.directory).and_then(|()| create(&ignore, b"*\n"));
        match ignored {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(describe(&self.directory, &error)),
            _ => Ok(()),
        }
    }

    /// Notes that the output on disk does not belong to the sources any more, and returns what it is.
    pub(crate) fn mark_stale(&self) -> Result<Option<OutputState>, String> {
        let record = match self.read() {
            Earlier::Nothing => return Ok(None),
            Earlier::Unreadable => return Ok(Some(OutputState::Incomplete)),
            Earlier::Known(record) => record,
        };
        match record.state {
            RecordState::Incomplete => return Ok(Some(OutputState::Incomplete)),
            RecordState::Stale => {}
            RecordState::Current => self.write(&Record { state: RecordState::Stale, ..record })?,
        }
        Ok(Some(OutputState::Stale))
    }

    /// Writes `artifacts`, and returns the files of the earlier build that are still there but no longer produced.
    pub(crate) fn commit(
        &self,
        _approval: &CommitApproval,
        artifacts: &[Mount],
        verdict: Status,
        policy_fingerprint: &str,
        snapshot: &str,
    ) -> Result<Vec<String>, String> {
        self.prepare()?;
        let lock = self.directory.join("lock");
        refuse_link(&lock)?;
        let lock = fs::File::create(&lock).map_err(|error| describe(&lock, &error))?;
        // Released by the operating system when this process ends, however it ends.
        lock.try_lock().map_err(|error| format!("another build of this project is writing output ({error})"))?;

        let earlier = self.read();
        let files = artifacts.iter().map(|artifact| RecordedFile {
            path: relative(&self.base, &absolute("", &artifact.path)),
            sha256: artifact.sha256.clone(),
        });
        let mut record = Record {
            version: 1,
            state: RecordState::Incomplete,
            verdict: if verdict == Status::Migration { "migration" } else { "passed" }.to_owned(),
            policy_fingerprint: policy_fingerprint.to_owned(),
            snapshot: snapshot.to_owned(),
            files: files.collect(),
        };
        self.write(&record)?;
        let replaced = match Replaced::all(Path::new(&self.base), artifacts) {
            Ok(replaced) => replaced,
            Err(Failure { reason, restored: false }) => {
                return Err(format!(
                    "{reason}; the earlier output could not be put back, so what is there is incomplete"
                ));
            }
            Err(Failure { reason, restored: true }) => {
                self.put_back(&earlier)?;
                return Err(reason);
            }
        };
        record.state = RecordState::Current;
        self.write(&record)?;
        replaced.discard();
        Ok(self.orphans(&earlier, &record))
    }

    fn put_back(&self, earlier: &Earlier) -> Result<(), String> {
        match earlier {
            Earlier::Nothing => fs::remove_file(&self.record).map_err(|error| describe(&self.record, &error)),
            Earlier::Known(record) => self.write(record),
            Earlier::Unreadable => Ok(()),
        }
    }

    fn orphans(&self, earlier: &Earlier, record: &Record) -> Vec<String> {
        let Earlier::Known(earlier) = earlier else { return Vec::new() };
        let gone = earlier.files.iter().filter(|old| record.files.iter().all(|new| new.path != old.path));
        gone.map(|old| absolute(&self.base, &old.path)).filter(|path| Path::new(path).is_file()).collect()
    }
}

/// Writes a small file in one step.
pub(crate) fn replace(path: &Path, contents: &[u8]) -> Result<(), String> {
    let temporary = beside(path, "new");
    write_new(&temporary, contents)
        .and_then(|()| fs::rename(&temporary, path))
        .inspect_err(|_| forget(&temporary))
        .map_err(|error| describe(path, &error))
}

struct Failure {
    reason: String,
    /// Whether everything is as it was.
    restored: bool,
}

/// Destinations that hold their new contents, each with the old file beside it if there was one.
struct Replaced(Vec<(PathBuf, bool)>);

impl Replaced {
    fn all(base: &Path, artifacts: &[Mount]) -> Result<Self, Failure> {
        for (index, artifact) in artifacts.iter().enumerate() {
            if let Err(reason) = stage(base, artifact) {
                for staged in artifacts.iter().take(index.saturating_add(1)) {
                    forget(&beside(Path::new(&staged.path), "new"));
                }
                return Err(Failure { reason, restored: true });
            }
        }
        let mut done = Self(Vec::new());
        for artifact in artifacts {
            let path = PathBuf::from(&artifact.path);
            match swap(&path) {
                Ok(had_old) => done.0.push((path, had_old)),
                Err(Failure { reason, restored }) => {
                    let restored = done.undo() && restored;
                    for artifact in artifacts {
                        forget(&beside(Path::new(&artifact.path), "new"));
                    }
                    return Err(Failure { reason, restored });
                }
            }
        }
        Ok(done)
    }

    /// Puts every old file back, and returns whether that worked for all of them.
    fn undo(self) -> bool {
        let mut restored = true;
        for (path, had_old) in self.0.into_iter().rev() {
            let result = if had_old { fs::rename(beside(&path, "old"), &path) } else { fs::remove_file(&path) };
            restored &= result.is_ok();
        }
        restored
    }

    fn discard(self) {
        for (path, had_old) in self.0 {
            if had_old {
                forget(&beside(&path, "old"));
            }
        }
    }
}

/// Copies a verified file beside its destination.
fn stage(base: &Path, artifact: &Mount) -> Result<(), String> {
    let path = Path::new(&artifact.path);
    refuse_linked_directories(base, path)?;
    let text = fs::read(&artifact.staged).map_err(|error| describe(path, &error))?;
    if sha256(&text) != artifact.sha256 {
        return Err(format!("cannot write `{}`: the compiled file changed after it was verified", path.display()));
    }
    let temporary = beside(path, "new");
    let directory = path.parent().map_or(Ok(()), fs::create_dir_all);
    directory.and_then(|()| write_new(&temporary, &text)).map_err(|error| describe(path, &error))
}

/// Moves the new file into place and the old one aside. Returns whether there was an old one.
fn swap(path: &Path) -> Result<bool, Failure> {
    let old = beside(path, "old");
    let fail = |error: &io::Error, restored| Failure { reason: describe(path, error), restored };
    let had_old = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(fail(&error, true)),
        Ok(data) if data.is_dir() => return Err(fail(&io::ErrorKind::IsADirectory.into(), true)),
        Ok(_) => true,
    };
    if had_old {
        fs::rename(path, &old).map_err(|error| fail(&error, true))?;
    }
    fs::rename(beside(path, "new"), path).map_err(|error| {
        let restored = !had_old || fs::rename(&old, path).is_ok();
        fail(&error, restored)
    })?;
    Ok(had_old)
}

/// A temporary name next to `path`. It is always the same, so that the next build replaces what a killed one left.
fn beside(path: &Path, role: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".strict-{role}"));
    PathBuf::from(name)
}

/// Writes a file that does not exist yet. A link in its place is an error, also one that leads nowhere.
fn create(path: &Path, contents: &[u8]) -> io::Result<()> {
    fs::File::create_new(path).and_then(|mut file| file.write_all(contents))
}

/// Writes a file under a temporary name. What a killed build left there is removed, and so is a link, but not what the
/// link leads to.
fn write_new(path: &Path, contents: &[u8]) -> io::Result<()> {
    forget(path);
    create(path, contents)
}

fn refuse_link(path: &Path) -> Result<(), String> {
    let is_link = fs::symlink_metadata(path).is_ok_and(|data| data.is_symlink());
    if is_link { Err(format!("cannot write `{}`: it is a symbolic link", path.display())) } else { Ok(()) }
}

/// Fails if a directory on the way from the project to `path` is a link, which the project could have brought. Above the
/// directory that both are in, links belong to whoever runs the build, such as `/tmp` on macOS.
fn refuse_linked_directories(base: &Path, path: &Path) -> Result<(), String> {
    let mut shared = PathBuf::new();
    shared.extend(base.components().zip(path.components()).take_while(|(one, other)| one == other).map(|(one, _)| one));
    let directories = path.ancestors().skip(1).take_while(|directory| *directory != shared);
    directories.filter(|directory| !directory.as_os_str().is_empty()).try_for_each(refuse_link)
}

fn forget(path: &Path) {
    // Usually it was never created or has been moved. What cannot be removed does no harm under its temporary name.
    let _nothing_to_do = fs::remove_file(path);
}

fn describe(path: &Path, error: &io::Error) -> String {
    format!("cannot write `{}`: {error}", path.display())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn artifacts(directory: &Path, files: &[(&str, &str)]) -> Vec<Mount> {
        let mounts = files.iter().enumerate().map(|(index, (name, text))| {
            let staged = directory.join(format!("staged-{index}"));
            fs::write(&staged, text).unwrap();
            let path = directory.join("dist").join(name).to_string_lossy().replace('\\', "/");
            Mount { path, staged, sha256: sha256(text.as_bytes()) }
        });
        mounts.collect()
    }

    fn listing(directory: &Path) -> Vec<(String, String)> {
        let mut files: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.path().is_file())
            .map(|entry| (entry.file_name().into_string().unwrap(), fs::read_to_string(entry.path()).unwrap()))
            .collect();
        files.sort();
        files
    }

    #[test]
    fn a_failure_on_the_last_file_puts_every_old_file_back() {
        let directory = tempfile::tempdir().unwrap();
        let dist = directory.path().join("dist");
        fs::create_dir_all(dist.join("c.js")).unwrap();
        fs::write(dist.join("a.js"), "old a").unwrap();
        let before = listing(&dist);
        // `c.js` is a directory, which is only noticed after `a.js` and `b.js` are in place.
        let new = artifacts(directory.path(), &[("a.js", "new a"), ("b.js", "new b"), ("c.js", "new c")]);
        assert!(
            Replaced::all(directory.path(), &new)
                .is_err_and(|failure| failure.restored && failure.reason.contains("c.js"))
        );
        assert_eq!(listing(&dist), before);
    }

    #[test]
    fn a_staged_file_that_changed_is_not_written() {
        let directory = tempfile::tempdir().unwrap();
        let new = artifacts(directory.path(), &[("a.js", "a"), ("b.js", "b")]);
        fs::write(&new[1].staged, "tampered").unwrap();
        assert!(
            Replaced::all(directory.path(), &new)
                .is_err_and(|failure| failure.reason.contains("changed after it was verified"))
        );
        assert_eq!(listing(&directory.path().join("dist")), []);
    }

    #[test]
    fn success_replaces_everything_and_leaves_no_temporary_files() {
        let directory = tempfile::tempdir().unwrap();
        for text in ["one", "two"] {
            Replaced::all(directory.path(), &artifacts(directory.path(), &[("a.js", text)])).ok().unwrap().discard();
            assert_eq!(listing(&directory.path().join("dist")), [("a.js".to_owned(), text.to_owned())]);
        }
    }

    /// Whoever wrote the project chose the links. `victim` stands for any file of whoever builds it.
    #[test]
    #[cfg(unix)]
    fn nothing_is_written_through_a_link() {
        let names = [
            "dist/a.js.strict-new",
            "dist/a.js.strict-old",
            "dist/a.js",
            ".tool",
            ".tool/lock",
            ".tool/.gitignore",
            ".tool/tsconfig.json.output.json",
            ".tool/tsconfig.json.output.json.strict-new",
        ];
        for (name, exists) in names.into_iter().flat_map(|name| [(name, true), (name, false)]) {
            let directory = tempfile::tempdir().unwrap();
            let (project, victim) = (directory.path().join("project"), directory.path().join("victim"));
            let link = project.join(name);
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            if exists {
                fs::write(&victim, "precious").unwrap();
            }
            std::os::unix::fs::symlink(&victim, &link).unwrap();
            let store = Store::new("tool", &project.to_string_lossy(), "tsconfig.json");
            let record = Record {
                version: 1,
                state: RecordState::Current,
                verdict: String::new(),
                policy_fingerprint: String::new(),
                snapshot: String::new(),
                files: vec![],
            };
            let new = artifacts(&project, &[("a.js", "new")]);
            let written =
                store.write(&record).and_then(|()| Replaced::all(&project, &new).map_err(|failure| failure.reason));
            assert_eq!(written.is_err(), name == ".tool", "{name}: {:?}", written.err());
            assert_eq!(fs::read_to_string(&victim).ok(), exists.then(|| "precious".to_owned()), "{name}");
        }
    }

    /// A junction is the link of Windows that needs no special right, so a project can bring one.
    fn link_directory(target: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(link).arg(target).output();
            assert!(made.unwrap().status.success());
        }
    }

    #[test]
    fn nothing_is_written_through_a_linked_directory() {
        // The link, the file that is built, and whether the link is the project's.
        let cases = [
            ("project/dist", "project/dist/a.js", true),
            ("project/dist/sub", "project/dist/sub/a.js", true),
            ("project/build", "project/build/out/a.js", true),
            ("out", "out/project/a.js", true),
            ("project/.tool", "project/dist/a.js", true),
            ("project/other", "project/dist/a.js", false),
        ];
        for (link, file, refused) in cases {
            let directory = tempfile::tempdir().unwrap();
            let (project, victim) = (directory.path().join("project"), directory.path().join("victim"));
            fs::create_dir_all(directory.path().join(link).parent().unwrap()).unwrap();
            fs::create_dir_all(&project).unwrap();
            fs::create_dir(&victim).unwrap();
            link_directory(&victim, &directory.path().join(link.replace('/', std::path::MAIN_SEPARATOR_STR)));
            let store = Store::new("tool", &project.to_string_lossy(), "tsconfig.json");
            let staged = directory.path().join("staged");
            fs::write(&staged, "new").unwrap();
            let path = directory.path().join(file).to_string_lossy().replace('\\', "/");
            let new = [Mount { path: path.clone(), staged, sha256: sha256(b"new") }];
            let written =
                store.prepare().and_then(|()| Replaced::all(&project, &new).map_err(|failure| failure.reason));
            assert_eq!(written.is_err(), refused, "{link}");
            assert_eq!(Path::new(&path).is_file(), !refused, "{link}");
            assert_eq!(fs::read_dir(&victim).unwrap().count(), 0, "{link}");
        }
    }

    /// The directory that holds the project can be reached through a link, and the output can be beside the project.
    #[test]
    fn a_link_above_the_project_is_not_refused() {
        let directory = tempfile::tempdir().unwrap();
        let (real, link) = (directory.path().join("real"), directory.path().join("link"));
        fs::create_dir_all(real.join("project")).unwrap();
        link_directory(&real, &link);
        for path in [link.join("project/dist/a.js"), link.join("out/a.js")] {
            assert_eq!(refuse_linked_directories(&link.join("project"), &path), Ok(()));
        }
    }

    #[test]
    fn an_interrupted_or_unreadable_record_never_looks_current() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new("tool", &directory.path().to_string_lossy(), "tsconfig.json");
        assert_eq!(store.mark_stale(), Ok(None));
        let record = |state| Record {
            version: 1,
            state,
            verdict: "passed".into(),
            policy_fingerprint: String::new(),
            snapshot: String::new(),
            files: vec![],
        };
        store.write(&record(RecordState::Incomplete)).unwrap();
        assert_eq!(store.mark_stale(), Ok(Some(OutputState::Incomplete)));
        store.write(&record(RecordState::Current)).unwrap();
        assert_eq!(store.mark_stale(), Ok(Some(OutputState::Stale)));
        assert_eq!(store.mark_stale(), Ok(Some(OutputState::Stale)));
        fs::write(&store.record, "{").unwrap();
        assert_eq!(store.mark_stale(), Ok(Some(OutputState::Incomplete)));
    }
}
