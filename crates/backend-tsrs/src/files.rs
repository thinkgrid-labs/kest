//! The file system the compiler reads through.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use kest_core::{BackendError, Input, Mount, sha256};
use tsrs_vfs::{Entries, FS, FileInfo, FileMode, bundled, osvfs, wrapvfs};

/// Extensions that only a compiler writes into an output directory.
const DECLARATION_EXTENSIONS: [&str; 3] = [".d.ts", ".d.mts", ".d.cts"];

/// What was read, and what went wrong while reading.
#[derive(Default)]
struct Log {
    /// Digest of each file read from disk.
    read: BTreeMap<String, String>,
    /// Paths that exist but could not be read.
    unreadable: BTreeSet<String>,
    /// The first file that did not have one version throughout, and why.
    inconsistent: Option<String>,
}

/// One consistent view of the project's files.
///
/// The compiler keeps the sources it parsed in memory and emits from those, but it can read other files at any time.
/// Every read is recorded with a digest, so a file that changes in between is noticed.
#[derive(Default)]
pub(crate) struct Snapshot {
    log: Mutex<Log>,
    /// Set once analysis is done. A file read for the first time after that was never verified.
    sealed: AtomicBool,
}

impl Snapshot {
    fn log(&self) -> MutexGuard<'_, Log> {
        // Each update is a single insertion, so the log is valid even if another thread panicked.
        self.log.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn record(&self, path: &str, text: &str) {
        let digest = sha256(text.as_bytes());
        let sealed = self.sealed.load(Ordering::SeqCst);
        let mut log = self.log();
        let problem = match log.read.get(path) {
            Some(known) if *known == digest => return,
            Some(_) => format!("`{path}` changed while it was being checked"),
            None if sealed => format!("`{path}` was first read after checking had finished"),
            None => {
                log.read.insert(path.to_owned(), digest);
                return;
            }
        };
        log.inconsistent.get_or_insert(problem);
    }

    /// Analysis is done: from here on only files already seen may be read.
    pub(crate) fn seal(&self) {
        self.sealed.store(true, Ordering::SeqCst);
    }

    /// Paths that exist but could not be read.
    pub(crate) fn unreadable(&self) -> Vec<String> {
        self.log().unreadable.iter().cloned().collect()
    }

    /// Every file read from disk.
    ///
    /// # Errors
    /// When there is no single version of the project that was read.
    pub(crate) fn inputs(&self) -> Result<Vec<Input>, BackendError> {
        let log = self.log();
        if let Some(problem) = &log.inconsistent {
            return Err(BackendError::Failed(format!("{problem}; run the command again")));
        }
        Ok(log.read.iter().map(|(path, sha256)| Input { path: path.clone(), sha256: sha256.clone() }).collect())
    }
}

/// Generated declarations laid over the disk, and output directories whose own declarations are hidden.
#[derive(Default)]
pub(crate) struct Overlay {
    /// By real path.
    files: BTreeMap<String, Mount>,
    /// Every directory on the way to a mounted file.
    directories: BTreeSet<String>,
    /// Real paths of the hidden directories, each ending in `/`.
    masked: Vec<String>,
    /// Real path of each directory seen.
    real: Mutex<BTreeMap<String, String>>,
    /// Set when a mounted file could not be read back unchanged.
    broken: AtomicBool,
}

impl Overlay {
    pub(crate) fn new(mounts: &[Mount], masked: &[String]) -> Self {
        let mut overlay = Self::default();
        for mount in mounts {
            let path = overlay.real_path(&mount.path);
            let mut parent = path.as_str();
            while let Some((directory, _)) = parent.rsplit_once('/') {
                overlay.directories.insert(directory.to_owned());
                parent = directory;
            }
            overlay.files.insert(path, mount.clone());
        }
        overlay.masked = masked.iter().map(|directory| overlay.real_path(directory) + "/").collect();
        overlay
    }

    fn is_empty(&self) -> bool {
        self.files.is_empty() && self.masked.is_empty()
    }

    /// Whether `path` is a declaration generated for a referenced project.
    pub(crate) fn contains(&self, path: &str) -> bool {
        !self.is_empty() && self.files.contains_key(&self.real_path(path))
    }

    pub(crate) fn is_broken(&self) -> bool {
        self.broken.load(Ordering::SeqCst)
    }

    /// `path` with symbolic links resolved in the part that exists on disk. Workspaces link packages into
    /// `node_modules`, so one output file is looked up under several names, usually before it exists.
    fn real_path(&self, path: &str) -> String {
        let Some((directory, name)) = path.rsplit_once('/') else { return path.to_owned() };
        let mut real = self.real.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = real.get(directory) {
            return format!("{known}/{name}");
        }
        let mut existing = directory;
        // `C:` alone would mean the working directory of that drive.
        while !(existing.is_empty() || existing.ends_with(':') || osvfs::fs().directory_exists(existing)) {
            existing = existing.rsplit_once('/').map_or("", |(parent, _)| parent);
        }
        let rest = directory.strip_prefix(existing).unwrap_or_default();
        let is_root = existing.is_empty() || existing.ends_with(':');
        let resolved = if is_root { existing.to_owned() } else { osvfs::fs().realpath(existing) };
        let resolved = format!("{}{rest}", resolved.trim_end_matches('/'));
        real.insert(directory.to_owned(), resolved.clone());
        format!("{resolved}/{name}")
    }

    /// Whether the file on disk at the real path `path` must not be seen.
    fn hides(&self, path: &str) -> bool {
        DECLARATION_EXTENSIONS.iter().any(|extension| path.ends_with(extension))
            && self.masked.iter().any(|directory| path.starts_with(directory))
    }

    fn read(&self, mount: &Mount) -> Option<String> {
        let text = std::fs::read_to_string(&mount.staged).ok().filter(|text| sha256(text.as_bytes()) == mount.sha256);
        if text.is_none() {
            self.broken.store(true, Ordering::SeqCst);
        }
        text
    }

    /// Adds mounted files to a listing of the directory `path`, and takes hidden ones out.
    fn list(&self, path: &str, entries: &mut Entries) {
        let prefix = self.real_path(&format!("{}/", path.trim_end_matches('/')));
        entries.files.retain(|name| !self.hides(&format!("{prefix}{name}")));
        for file in
            self.files.range(prefix.clone()..).map(|(file, _)| file).take_while(|file| file.starts_with(&prefix))
        {
            let Some(rest) = file.strip_prefix(&prefix) else { continue };
            match rest.split_once('/') {
                Some((directory, _)) => entries.directories.push(directory.to_owned()),
                None => entries.files.push(rest.to_owned()),
            }
        }
        for names in [&mut entries.files, &mut entries.directories] {
            names.sort_unstable();
            names.dedup();
        }
    }
}

/// The real file system with the compiler's bundled standard library, seen through `overlay`.
///
/// The compiler drops a file or directory it cannot read without a word, then passes what is left, as `tsc` does. Such
/// paths are recorded in `snapshot` so that the session can refuse a verdict on part of a project.
pub(crate) fn open(snapshot: &Arc<Snapshot>, overlay: &Arc<Overlay>) -> Arc<dyn FS> {
    let mut replacements = read_replacements(snapshot, overlay);
    if !overlay.is_empty() {
        overlay_replacements(overlay, &mut replacements);
    }
    Arc::new(bundled::wrap_fs(wrapvfs::wrap(osvfs::fs(), replacements)))
}

fn read_replacements(snapshot: &Arc<Snapshot>, overlay: &Arc<Overlay>) -> wrapvfs::Replacements {
    let (files, directories) = (Arc::clone(snapshot), Arc::clone(snapshot));
    let (mounted, listed) = (Arc::clone(overlay), Arc::clone(overlay));
    wrapvfs::Replacements {
        read_file: Some(Box::new(move |path| {
            if !mounted.is_empty() {
                let real = mounted.real_path(path);
                if let Some(mount) = mounted.files.get(&real) {
                    return mounted.read(mount);
                }
                if mounted.hides(&real) {
                    return None;
                }
            }
            let text = osvfs::fs().read_file(path);
            match &text {
                Some(text) => files.record(path, text),
                None if osvfs::fs().file_exists(path) => {
                    files.log().unreadable.insert(path.to_owned());
                }
                None => {}
            }
            text
        })),
        get_accessible_entries: Some(Box::new(move |path| {
            let mut entries = osvfs::fs().get_accessible_entries(path);
            let empty = entries.files.is_empty() && entries.directories.is_empty();
            if empty && osvfs::fs().directory_exists(path) && std::fs::read_dir(path).is_err() {
                directories.log().unreadable.insert(path.to_owned());
            }
            if !listed.is_empty() {
                listed.list(path, &mut entries);
            }
            entries
        })),
        ..Default::default()
    }
}

fn overlay_replacements(overlay: &Arc<Overlay>, replacements: &mut wrapvfs::Replacements) {
    let [exists, directory, stat, real] = [(); 4].map(|()| Arc::clone(overlay));
    replacements.file_exists = Some(Box::new(move |path| {
        let real = exists.real_path(path);
        exists.files.contains_key(&real) || (!exists.hides(&real) && osvfs::fs().file_exists(path))
    }));
    replacements.directory_exists = Some(Box::new(move |path| {
        directory.directories.contains(&directory.real_path(path)) || osvfs::fs().directory_exists(path)
    }));
    replacements.stat = Some(Box::new(move |path| {
        let real = stat.real_path(path);
        match stat.files.get(&real) {
            Some(mount) => Some(FileInfo {
                name: path.rsplit('/').next().unwrap_or(path).to_owned(),
                size: std::fs::metadata(&mount.staged).ok().and_then(|data| i64::try_from(data.len()).ok())?,
                mode: FileMode::None,
                mod_time: None,
            }),
            None if stat.hides(&real) => None,
            None => osvfs::fs().stat(path),
        }
    }));
    replacements.realpath = Some(Box::new(move |path| {
        let resolved = real.real_path(path);
        if real.files.contains_key(&resolved) || real.directories.contains(&resolved) {
            resolved
        } else {
            osvfs::fs().realpath(path)
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_must_keep_one_version() {
        let snapshot = Snapshot::default();
        snapshot.record("/a.ts", "1");
        snapshot.record("/a.ts", "1");
        assert_eq!(snapshot.inputs().map(|inputs| inputs.len()), Ok(1));
        snapshot.record("/a.ts", "2");
        assert!(matches!(snapshot.inputs(), Err(BackendError::Failed(reason)) if reason.contains("changed")));
    }

    #[test]
    fn nothing_new_may_be_read_after_analysis() {
        let snapshot = Snapshot::default();
        snapshot.record("/a.ts", "1");
        snapshot.seal();
        snapshot.record("/a.ts", "1");
        assert!(snapshot.inputs().is_ok());
        snapshot.record("/b.ts", "1");
        assert!(snapshot.inputs().is_err());
    }

    #[test]
    fn mounted_files_appear_and_leftover_declarations_do_not() {
        let mount = |path: &str| Mount { path: path.into(), staged: "/nowhere".into(), sha256: String::new() };
        let overlay = Overlay::new(
            &[mount("/no-such/a/dist/x.d.ts"), mount("/no-such/a/dist/in/y.d.ts")],
            &["/no-such/a/dist".into()],
        );
        assert!(overlay.contains("/no-such/a/dist/x.d.ts") && !overlay.contains("/no-such/a/dist/old.d.ts"));
        assert!(overlay.hides("/no-such/a/dist/old.d.ts"));
        assert!(!overlay.hides("/no-such/a/dist/old.js") && !overlay.hides("/no-such/a/distant.d.ts"));
        let mut entries =
            Entries { files: vec!["old.d.ts".into(), "x.js".into()], directories: vec![], symlinks: None };
        overlay.list("/no-such/a/dist", &mut entries);
        assert_eq!((entries.files, entries.directories), (vec!["x.d.ts".into(), "x.js".into()], vec!["in".into()]));
        assert_eq!(overlay.read(&mount("/no-such/a/dist/x.d.ts")), None);
        assert!(overlay.is_broken());
    }
}
