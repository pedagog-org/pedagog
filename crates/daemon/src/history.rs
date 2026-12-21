//! `~/history`: read-only to the student (an emptyDir their container
//! mounts read-only), holding
//! - `starter/`, the starter files (an init container's copy);
//! - `attempt-<n>/final/` and `attempt-<n>/submit-<time>/`, each attempt's
//!   final files and snapshots;
//! - `undo/`, the workspace as it was before the last restore.
//!
//! Each file's contents are kept once, in `.files/<sha256>`, and linked into
//! every folder that has them. A folder is filled beside its place and
//! moved in whole, so one that's there is complete.

use std::collections::HashMap;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use pedagog_core::api::{FileEntry, RestorePlan, SnapshotInfo, SnapshotKind};

use crate::walk::hex;

/// The most the contents in `~/history` come to (its emptyDir holds 2Gi).
pub const BUDGET: u64 = 1536 << 20;

#[derive(Debug)]
pub struct History {
    dir: PathBuf,
    budget: u64,
    used: u64,
    /// Where each copy is, once it's there, and its files.
    made: HashMap<i64, (PathBuf, Vec<FileEntry>)>,
}

/// Where a copy goes in `~/history`, by its attempt, kind and time.
pub fn folder(info: &SnapshotInfo) -> Option<String> {
    let when: String = info
        .created_at
        .chars()
        .take(19)
        .map(|c| if c == ':' { '-' } else { c })
        .collect();
    match info.kind {
        SnapshotKind::Final => Some(format!("attempt-{}/final", info.attempt)),
        SnapshotKind::Submit => Some(format!("attempt-{}/submit-{when}", info.attempt)),
        SnapshotKind::Checkpoint => None,
    }
}

fn io(what: &Path) -> impl Fn(std::io::Error) -> String + '_ {
    move |e| format!("{}: {e}", what.display())
}

impl History {
    pub fn new(dir: impl Into<PathBuf>, budget: u64) -> Self {
        History {
            dir: dir.into(),
            budget,
            used: 0,
            made: HashMap::new(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Copy `id`'s folder, if it's there.
    pub fn of(&self, id: i64) -> Option<&Path> {
        self.made.get(&id).map(|(p, _)| p.as_path())
    }

    pub fn files_of(&self, id: i64) -> Option<&[FileEntry]> {
        self.made.get(&id).map(|(_, f)| f.as_slice())
    }

    fn blob(&self, f: &FileEntry) -> PathBuf {
        let mode = if f.executable { "x" } else { "r" };
        self.dir.join(".files").join(format!("{}-{mode}", f.sha256))
    }

    /// Keep `f`'s contents, from `fill` (which writes them to the path it's
    /// given) unless they're kept already.
    fn keep(
        &mut self,
        f: &FileEntry,
        fill: &mut dyn FnMut(&FileEntry, &Path) -> Result<(), String>,
    ) -> Result<PathBuf, String> {
        let blob = self.blob(f);
        if blob.exists() {
            return Ok(blob);
        }
        if self.used + f.size > self.budget {
            return Err("~/history is full".into());
        }
        let store = self.dir.join(".files");
        std::fs::create_dir_all(&store).map_err(io(&store))?;
        let part = store.join(format!(".part-{}", f.sha256));
        fill(f, &part)?;
        let mode = if f.executable { 0o555 } else { 0o444 };
        std::fs::set_permissions(&part, std::fs::Permissions::from_mode(mode))
            .map_err(io(&part))?;
        std::fs::rename(&part, &blob).map_err(io(&blob))?;
        self.used += f.size;
        Ok(blob)
    }

    /// Put `files` in the folder `name` (replacing what's there), each
    /// file's contents from `fill` unless they're kept already.
    pub fn fill(
        &mut self,
        name: &str,
        files: &[FileEntry],
        fill: &mut dyn FnMut(&FileEntry, &Path) -> Result<(), String>,
    ) -> Result<PathBuf, String> {
        let to = self.dir.join(name);
        let filling = self
            .dir
            .join(format!(".filling-{}", name.replace('/', "_")));
        let _ = std::fs::remove_dir_all(&filling);
        for f in files {
            let blob = self.keep(f, fill)?;
            let at = filling.join(&f.path);
            if let Some(parent) = at.parent() {
                std::fs::create_dir_all(parent).map_err(io(parent))?;
            }
            std::fs::hard_link(&blob, &at).map_err(io(&at))?;
        }
        std::fs::create_dir_all(&filling).map_err(io(&filling))?;
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(io(parent))?;
        }
        let _ = std::fs::remove_dir_all(&to);
        std::fs::rename(&filling, &to).map_err(io(&to))?;
        Ok(to)
    }

    /// Put copy `info`'s `files` in its folder, once.
    pub fn copy(
        &mut self,
        info: &SnapshotInfo,
        files: &[FileEntry],
        fill: &mut dyn FnMut(&FileEntry, &Path) -> Result<(), String>,
    ) -> Result<PathBuf, String> {
        if let Some(there) = self.of(info.id) {
            return Ok(there.to_owned());
        }
        let mut name = folder(info).ok_or("checkpoints aren't kept in ~/history")?;
        if self.made.values().any(|(p, _)| p.ends_with(&name)) {
            name = format!("{name}-{}", info.id);
        }
        let at = self.fill(&name, files, fill)?;
        self.made.insert(info.id, (at.clone(), files.to_vec()));
        Ok(at)
    }
}

/// Fill from the workspace at `root`: copy the file, hashing it as it goes;
/// a file that changed since it was hashed is refused.
pub fn from_workspace(root: &Path) -> impl FnMut(&FileEntry, &Path) -> Result<(), String> + '_ {
    move |f, to| {
        let from = root.join(&f.path);
        let mut reader = std::fs::File::open(&from).map_err(io(&from))?;
        let mut writer = std::fs::File::create(to).map_err(io(to))?;
        let mut hasher = <sha2::Sha256 as sha2::Digest>::new();
        let mut buf = vec![0u8; 64 << 10];
        loop {
            let n = reader.read(&mut buf).map_err(io(&from))?;
            if n == 0 {
                break;
            }
            sha2::Digest::update(&mut hasher, &buf[..n]);
            std::io::Write::write_all(&mut writer, &buf[..n]).map_err(io(to))?;
        }
        if hex(&sha2::Digest::finalize(hasher)) != f.sha256 {
            return Err(format!("{} changed as it was copied; try again", f.path));
        }
        Ok(())
    }
}

/// What restoring `from` (whose files are `want`) over a workspace whose
/// files are `now` takes: the files to copy in (new or different) and to
/// remove.
pub fn plan(
    from: &Path,
    want: &[FileEntry],
    now: &[FileEntry],
    undo: Option<&Path>,
) -> RestorePlan {
    let current: HashMap<&str, &FileEntry> = now.iter().map(|f| (f.path.as_str(), f)).collect();
    let wanted: HashMap<&str, &FileEntry> = want.iter().map(|f| (f.path.as_str(), f)).collect();
    let mut write: Vec<String> = want
        .iter()
        .filter(|f| {
            current
                .get(f.path.as_str())
                .is_none_or(|c| c.sha256 != f.sha256 || c.executable != f.executable)
        })
        .map(|f| f.path.clone())
        .collect();
    let mut remove: Vec<String> = now
        .iter()
        .filter(|f| !wanted.contains_key(f.path.as_str()))
        .map(|f| f.path.clone())
        .collect();
    write.sort();
    remove.sort();
    RestorePlan {
        from: from.display().to_string(),
        write,
        remove,
        undo: undo.map(|u| u.display().to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::walk::sha256_of;
    use crate::walk::tests::Temp;

    fn entry(path: &str, contents: &[u8]) -> FileEntry {
        FileEntry {
            path: path.into(),
            sha256: sha256_of(contents).unwrap(),
            size: contents.len() as u64,
            executable: false,
        }
    }

    fn info(id: i64, kind: SnapshotKind, attempt: i32) -> SnapshotInfo {
        SnapshotInfo {
            id,
            kind,
            attempt,
            current: false,
            submission: None,
            created_at: "2026-12-21T10:05:03.120Z".into(),
            files: 0,
            bytes: 0,
        }
    }

    #[test]
    fn copies_have_their_folders() {
        assert_eq!(
            folder(&info(1, SnapshotKind::Final, 2)).as_deref(),
            Some("attempt-2/final")
        );
        assert_eq!(
            folder(&info(1, SnapshotKind::Submit, 1)).as_deref(),
            Some("attempt-1/submit-2026-12-21T10-05-03")
        );
        assert_eq!(folder(&info(1, SnapshotKind::Checkpoint, 1)), None);
    }

    #[test]
    fn each_contents_is_fetched_once_and_linked_where_its_needed() {
        let t = Temp::new("history");
        let mut h = History::new(&t.0, BUDGET);
        let contents: HashMap<String, &[u8]> = [
            (entry("a", b"same").sha256, &b"same"[..]),
            (entry("a", b"other").sha256, &b"other"[..]),
        ]
        .into();
        let mut fetched = Vec::new();
        let mut fetch = |f: &FileEntry, to: &Path| {
            fetched.push(f.path.clone());
            std::fs::write(to, contents[&f.sha256]).map_err(|e| e.to_string())
        };
        let one = [entry("main.py", b"same"), entry("src/b.py", b"other")];
        let two = [entry("main.py", b"same"), entry("copy.py", b"same")];
        let a = h
            .copy(&info(1, SnapshotKind::Submit, 1), &one, &mut fetch)
            .unwrap();
        let b = h
            .copy(&info(2, SnapshotKind::Final, 1), &two, &mut fetch)
            .unwrap();
        assert_eq!(
            h.copy(&info(1, SnapshotKind::Submit, 1), &one, &mut fetch)
                .unwrap(),
            a
        );
        let mut tiny = History::new(t.0.join("tiny"), 3);
        let small = tiny.copy(&info(3, SnapshotKind::Final, 1), &one, &mut fetch);
        assert!(small.is_err(), "over its budget");
        assert_eq!(
            fetched,
            ["main.py", "src/b.py"],
            "the same contents only once"
        );
        assert_eq!(std::fs::read(a.join("src/b.py")).unwrap(), b"other");
        assert_eq!(std::fs::read(b.join("copy.py")).unwrap(), b"same");
        assert!(b.ends_with("attempt-1/final"));
        let mode = std::fs::metadata(b.join("copy.py"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o444, "read-only");
    }

    #[test]
    fn the_workspace_is_kept_as_it_is() {
        let t = Temp::new("history-undo");
        t.write("ws/main.py", b"mine");
        let mut h = History::new(t.0.join("history"), BUDGET);
        let root = t.0.join("ws");
        let files = [entry("main.py", b"mine")];
        let undo = h.fill("undo", &files, &mut from_workspace(&root)).unwrap();
        assert_eq!(std::fs::read(undo.join("main.py")).unwrap(), b"mine");
        let stale = [entry("main.py", b"older")];
        assert!(
            h.fill("undo", &stale, &mut from_workspace(&root))
                .unwrap_err()
                .contains("changed"),
            "a file that changed since it was hashed"
        );
    }

    #[test]
    fn a_restore_writes_what_differs_and_removes_what_it_lacks() {
        let want = [
            entry("main.py", b"v1"),
            entry("same.py", b"s"),
            entry("gone.py", b"g"),
        ];
        let now = [
            entry("main.py", b"v2"),
            entry("same.py", b"s"),
            entry("new.py", b"n"),
        ];
        let p = plan(
            Path::new("/h/attempt-1/final"),
            &want,
            &now,
            Some(Path::new("/h/undo")),
        );
        assert_eq!(p.write, ["gone.py", "main.py"]);
        assert_eq!(p.remove, ["new.py"]);
        assert_eq!(
            (p.from.as_str(), p.undo.as_deref()),
            ("/h/attempt-1/final", Some("/h/undo"))
        );
    }
}
