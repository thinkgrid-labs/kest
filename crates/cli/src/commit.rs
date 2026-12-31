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
//! Only files that this run made are ever removed. Nobody can tell what a killed build left from a file of the user, so
//! temporary files have a new name in each run, are never written over anything, and are removed by the list of those that
//! were made, not by the list of destinations.
//!
//! The project can write to the record too. It is therefore only used to describe the output, never to decide which
//! files to change or whether the project passes. It can also bring symbolic links, so nothing here writes through one:
//! otherwise a build of somebody else's project could change any file of the user.

use std::fs;
use std::hash::{BuildHasher as _, RandomState};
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
        // Only locked, so what is in it stays.
        let options = fs::OpenOptions::new().write(true).create(true).truncate(false).open(&lock);
        let lock = options.map_err(|error| describe(&lock, &error))?;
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
        let replaced = Replaced::all(Path::new(&self.base), artifacts, &Names::new());
        record.state = RecordState::Current;
        let replaced = match replaced.and_then(|replaced| self.finish(replaced, &record)) {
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
        replaced.discard();
        Ok(self.orphans(&earlier, &record))
    }

    /// Notes that the output is in place. Without that note it is taken back.
    fn finish(&self, replaced: Replaced, record: &Record) -> Result<Replaced, Failure> {
        match self.write(record) {
            Ok(()) => Ok(replaced),
            Err(reason) => Err(Failure { reason, restored: replaced.undo() }),
        }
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
    let temporary = Names::new().beside(path, "new");
    create(&temporary, contents)
        .and_then(|()| fs::rename(&temporary, path).inspect_err(|_| forget(&temporary)))
        .map_err(|error| describe(path, &error))
}

/// The temporary names of one run. They are only unlikely to be taken. What makes them safe is that [`create`] refuses a
/// name that is, also if two outputs turn out to be one file, as `A.js` and `a.js` can.
struct Names(String);

impl Names {
    fn new() -> Self {
        Self(format!("{:06x}", RandomState::new().hash_one(()) & 0xff_ffff))
    }

    /// A name next to `path`, such as `a.js.new-1f3a9c`.
    fn beside(&self, path: &Path, role: &str) -> PathBuf {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".{role}-{}", self.0));
        PathBuf::from(name)
    }
}

struct Failure {
    reason: String,
    /// Whether everything is as it was.
    restored: bool,
}

/// Destinations that hold their new contents, each with the name under which the old file is kept, if there was one.
struct Replaced(Vec<(PathBuf, Option<PathBuf>)>);

impl Replaced {
    fn all(base: &Path, artifacts: &[Mount], names: &Names) -> Result<Self, Failure> {
        // The new files that were made and are not in their place yet. Nothing else may be removed after an error.
        let mut staged = Vec::with_capacity(artifacts.len());
        for artifact in artifacts {
            match stage(base, artifact, names) {
                Ok(new) => staged.push((PathBuf::from(&artifact.path), new)),
                Err(reason) => {
                    for (_, new) in &staged {
                        forget(new);
                    }
                    return Err(Failure { reason, restored: true });
                }
            }
        }
        let mut done = Self(Vec::with_capacity(staged.len()));
        let mut staged = staged.into_iter();
        while let Some((path, new)) = staged.next() {
            match swap(&path, &new, names) {
                Ok(old) => done.0.push((path, old)),
                Err(Failure { reason, restored }) => {
                    let restored = done.undo() && restored;
                    forget(&new);
                    for (_, new) in staged {
                        forget(&new);
                    }
                    return Err(Failure { reason, restored });
                }
            }
        }
        Ok(done)
    }

    /// Puts every old file back, and returns whether that worked for all of them. An old file that cannot be put back stays
    /// under its temporary name.
    fn undo(self) -> bool {
        let mut restored = true;
        for (path, old) in self.0.into_iter().rev() {
            let result = old.map_or_else(|| fs::remove_file(&path), |old| fs::rename(old, &path));
            restored &= result.is_ok();
        }
        restored
    }

    fn discard(self) {
        for old in self.0.into_iter().filter_map(|(_, old)| old) {
            forget(&old);
        }
    }
}

/// Copies a verified file beside its destination, and returns its temporary name. After an error there is no such file.
fn stage(base: &Path, artifact: &Mount, names: &Names) -> Result<PathBuf, String> {
    let path = Path::new(&artifact.path);
    refuse_linked_directories(base, path)?;
    let text = fs::read(&artifact.staged).map_err(|error| describe(path, &error))?;
    if sha256(&text) != artifact.sha256 {
        return Err(format!("cannot write `{}`: the compiled file changed after it was verified", path.display()));
    }
    let new = names.beside(path, "new");
    let directory = path.parent().map_or(Ok(()), fs::create_dir_all);
    directory.and_then(|()| create(&new, &text)).map_err(|error| describe(path, &error))?;
    Ok(new)
}

/// Moves the old file aside and `new` into its place. Returns the temporary name of the old one, if there was one.
fn swap(path: &Path, new: &Path, names: &Names) -> Result<Option<PathBuf>, Failure> {
    let fail = |error: &io::Error, restored| Failure { reason: describe(path, error), restored };
    let old = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(fail(&error, true)),
        Ok(data) if data.is_dir() => return Err(fail(&io::ErrorKind::IsADirectory.into(), true)),
        Ok(_) => Some(names.beside(path, "old")),
    };
    if let Some(old) = &old {
        // A rename replaces what has the name already. So an empty file takes the name first, which fails if there is one.
        create(old, b"")
            .and_then(|()| fs::rename(path, old).inspect_err(|_| forget(old)))
            .map_err(|error| fail(&error, true))?;
    }
    fs::rename(new, path).map_err(|error| {
        let restored = old.as_ref().is_none_or(|old| fs::rename(old, path).is_ok());
        fail(&error, restored)
    })?;
    Ok(old)
}

/// Writes a file that does not exist yet. A link in its place is an error, also one that leads nowhere. After an error,
/// everything is as it was.
fn create(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create_new(path)?;
    let written = file.write_all(contents);
    drop(file);
    written.inspect_err(|_| forget(path))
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

/// Removes a file that this run made. Never call it for one that only has a name as if it had.
fn forget(path: &Path) {
    // What cannot be removed does no harm under its temporary name.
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

    fn record(state: RecordState) -> Record {
        Record {
            version: 1,
            state,
            verdict: "passed".into(),
            policy_fingerprint: String::new(),
            snapshot: String::new(),
            files: vec![],
        }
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
            Replaced::all(directory.path(), &new, &Names::new())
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
            Replaced::all(directory.path(), &new, &Names::new())
                .is_err_and(|failure| failure.reason.contains("changed after it was verified"))
        );
        assert_eq!(listing(&directory.path().join("dist")), []);
    }

    #[test]
    fn success_replaces_everything_and_leaves_no_temporary_files() {
        let directory = tempfile::tempdir().unwrap();
        for text in ["one", "two"] {
            let new = artifacts(directory.path(), &[("a.js", text)]);
            Replaced::all(directory.path(), &new, &Names::new()).ok().unwrap().discard();
            assert_eq!(listing(&directory.path().join("dist")), [("a.js".to_owned(), text.to_owned())]);
        }
    }

    /// Whoever wrote the project chose the links. `victim` stands for any file of whoever builds it.
    #[test]
    #[cfg(unix)]
    fn nothing_is_written_through_a_link() {
        let names = ["dist/a.js", ".tool", ".tool/lock", ".tool/.gitignore", ".tool/tsconfig.json.output.json"];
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
            let new = artifacts(&project, &[("a.js", "new")]);
            let written = store
                .write(&record(RecordState::Current))
                .and_then(|()| Replaced::all(&project, &new, &Names::new()).map_err(|failure| failure.reason));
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

    /// Every file below `directory`, with its contents.
    fn tree(directory: &Path) -> Vec<(PathBuf, String)> {
        let mut found = Vec::new();
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                found.extend(tree(&path));
            } else {
                found.push((path.clone(), fs::read_to_string(&path).unwrap()));
            }
        }
        found.sort();
        found
    }

    #[test]
    fn nothing_behind_a_linked_directory_is_written_or_removed() {
        // The link, the file that is built, and whether the link is the project's.
        let cases = [
            ("project/dist", "project/dist/a.js", true),
            ("project/dist/sub", "project/dist/sub/a.js", true),
            ("project/build", "project/build/out/a.js", true),
            ("out", "out/project/a.js", true),
            ("project/.tool", "project/dist/a.js", true),
            ("project/other", "project/dist/a.js", false),
        ];
        // Behind the link is the directory, or another link to it.
        for ((link, file, refused), nested) in cases.into_iter().flat_map(|case| [(case, false), (case, true)]) {
            let directory = tempfile::tempdir().unwrap();
            let (project, victim) = (directory.path().join("project"), directory.path().join("victim"));
            let link = directory.path().join(link.replace('/', std::path::MAIN_SEPARATOR_STR));
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            fs::create_dir_all(&project).unwrap();
            fs::create_dir(&victim).unwrap();
            if nested {
                link_directory(&victim, &directory.path().join("between"));
                link_directory(&directory.path().join("between"), &link);
            } else {
                link_directory(&victim, &link);
            }
            let path = directory.path().join(file).to_string_lossy().replace('\\', "/");
            let names = Names("x".to_owned());
            // Files of the user, with every name that this run could use.
            for role in [None, Some("new"), Some("old")] {
                let name = Path::new(&path).file_name().unwrap();
                let inner = Path::new(&path).strip_prefix(&link).map_or(Path::new(""), |inner| inner.parent().unwrap());
                let own = victim.join(inner).join(name);
                fs::create_dir_all(own.parent().unwrap()).unwrap();
                fs::write(role.map_or(own.clone(), |role| names.beside(&own, role)), "precious").unwrap();
            }
            let before = tree(&victim);
            let mut new = artifacts(&project, &[("first.js", "first"), ("last.js", "last")]);
            let staged = directory.path().join("staged");
            fs::write(&staged, "new").unwrap();
            // An earlier file is staged already when the link is found, and a later one is not yet.
            new.insert(1, Mount { path: path.clone(), staged, sha256: sha256(b"new") });
            for one in &mut new {
                one.path = one.path.replace("project/dist/first.js", "project/first/first.js");
            }
            let store = Store::new("tool", &project.to_string_lossy(), "tsconfig.json");
            let written =
                store.prepare().and_then(|()| Replaced::all(&project, &new, &names).map_err(|failure| failure.reason));
            assert_eq!(written.is_err(), refused, "{link:?}");
            assert_eq!(tree(&victim), before, "{link:?}");
            assert_eq!(project.join("first/first.js").is_file(), !refused, "{link:?}");
            if refused && project.join("first").is_dir() {
                assert_eq!(listing(&project.join("first")), [], "{link:?}");
            }
        }
    }

    /// The name is random, so this should never happen. If it does, nothing may be lost.
    #[test]
    fn a_file_with_a_temporary_name_is_left_alone() {
        let names = Names("x".to_owned());
        for taken in ["a.js.new-x", "b.js.new-x", "a.js.old-x", "b.js.old-x"] {
            for is_link in [false, true] {
                let directory = tempfile::tempdir().unwrap();
                let (dist, victim) = (directory.path().join("dist"), directory.path().join("victim"));
                fs::create_dir(&dist).unwrap();
                fs::write(dist.join("a.js"), "old a").unwrap();
                fs::write(dist.join("b.js"), "old b").unwrap();
                fs::write(&victim, "precious").unwrap();
                if is_link && cfg!(unix) {
                    #[cfg(unix)]
                    std::os::unix::fs::symlink(&victim, dist.join(taken)).unwrap();
                } else {
                    fs::write(dist.join(taken), "precious").unwrap();
                }
                let before = listing(&dist);
                let new = artifacts(directory.path(), &[("a.js", "new a"), ("b.js", "new b")]);
                assert!(
                    Replaced::all(directory.path(), &new, &names).is_err_and(|failure| failure.restored),
                    "{taken}"
                );
                assert_eq!(listing(&dist), before, "{taken}");
                assert_eq!(fs::read_to_string(&victim).unwrap(), "precious", "{taken}");
            }
        }
    }

    /// Two outputs can be one file under two names, such as `A.js` and `a.js` on macOS. One of them would be lost.
    #[test]
    fn two_outputs_that_are_one_file_are_refused() {
        let directory = tempfile::tempdir().unwrap();
        let new = artifacts(directory.path(), &[("a.js", "one"), ("a.js", "two")]);
        assert!(Replaced::all(directory.path(), &new, &Names::new()).is_err_and(|failure| failure.restored));
        assert_eq!(listing(&directory.path().join("dist")), []);
    }

    /// Such as on a full disk, where the files fit and the last note does not.
    #[test]
    fn output_is_taken_back_if_the_record_cannot_be_written() {
        let directory = tempfile::tempdir().unwrap();
        let (base, dist) = (directory.path(), directory.path().join("dist"));
        fs::create_dir(&dist).unwrap();
        fs::write(dist.join("a.js"), "old a").unwrap();
        let store = Store::new("tool", &base.to_string_lossy(), "tsconfig.json");
        fs::create_dir_all(&store.record).unwrap();
        let before = listing(&dist);
        let replaced = Replaced::all(base, &artifacts(base, &[("a.js", "a"), ("b.js", "b")]), &Names::new());
        assert_eq!(fs::read_to_string(dist.join("b.js")).unwrap(), "b");
        assert!(store.finish(replaced.ok().unwrap(), &record(RecordState::Current)).is_err_and(|one| one.restored));
        assert_eq!(listing(&dist), before);
        assert_eq!(listing(&store.directory), [(".gitignore".to_owned(), "*\n".to_owned())]);
    }

    #[test]
    fn a_small_file_that_cannot_be_replaced_leaves_nothing_behind() {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir(directory.path().join("file")).unwrap();
        fs::write(directory.path().join("file.strict-new"), "precious").unwrap();
        assert!(replace(&directory.path().join("file"), b"new").is_err());
        assert_eq!(listing(directory.path()), [("file.strict-new".to_owned(), "precious".to_owned())]);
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
        store.write(&record(RecordState::Incomplete)).unwrap();
        assert_eq!(store.mark_stale(), Ok(Some(OutputState::Incomplete)));
        store.write(&record(RecordState::Current)).unwrap();
        assert_eq!(store.mark_stale(), Ok(Some(OutputState::Stale)));
        assert_eq!(store.mark_stale(), Ok(Some(OutputState::Stale)));
        fs::write(&store.record, "{").unwrap();
        assert_eq!(store.mark_stale(), Ok(Some(OutputState::Incomplete)));
    }
}
