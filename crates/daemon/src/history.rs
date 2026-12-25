//! `~/history`: read-only to the student (an emptyDir their container
//! mounts read-only), holding
//! - `starter/`, the starter files (an init container's copy);
//! - `attempt-<n>/final/` and `attempt-<n>/submit-<time>/`, each attempt's
//!   final files and snapshots;
//! - `undo/`, the workspace as it was before the last restore.
//!
//! A copy an admin deleted keeps its folder with only [`DELETED`] in it,
//! saying so.
//!
//! Each file's contents are kept once, in `.files/<sha256>`, and linked into
//! every folder that has them. A folder is filled beside its place and
//! moved in whole, so one that's there is complete. When the contents would
//! pass the budget, the oldest copies go first; the daemon fetches a copy
//! again if it's restored.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use pedagog_core::api::{FileEntry, RestorePlan, SnapshotInfo, SnapshotKind};

use crate::walk::hex;

/// The most the contents in `~/history` come to (its emptyDir holds 768Mi,
/// with room for the starter files).
pub const BUDGET: u64 = 512 << 20;

/// What a copy may push out of `~/history` to make room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Room {
    /// Only older copies: filling in the background never undoes itself.
    Older,
    /// Any other copy, oldest first: one the student asked for.
    Any,
}

#[derive(Debug)]
pub struct History {
    dir: PathBuf,
    budget: u64,
    used: u64,
    /// Where each copy is, once it's there, and its files; by id, so
    /// oldest first.
    made: BTreeMap<i64, (PathBuf, Vec<FileEntry>)>,
    /// Folders kept by name (`undo`), never pushed out.
    named: HashMap<String, Vec<FileEntry>>,
    /// The copy last restored from, kept while the student copies from it.
    pinned: Option<i64>,
    /// Copies an admin deleted: their folders, with the note.
    deleted: HashMap<i64, PathBuf>,
}

/// The note in a deleted copy's folder.
pub const DELETED: &str = "DELETED.txt";

/// "2026-12-20 15:04 UTC", from RFC 3339 in UTC.
pub fn when_said(at: &str) -> String {
    match (at.get(..10), at.get(11..16)) {
        (Some(day), Some(time)) => format!("{day} {time} UTC"),
        _ => at.to_owned(),
    }
}

/// What's said of a copy an admin deleted.
pub fn deleted_said(deleted_at: &str) -> String {
    format!("Deleted by an admin on {}", when_said(deleted_at))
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
    /// `dir`'s copies are the daemon's alone: what an earlier run left
    /// there (all but `starter/`) is cleared, and fetched again as needed.
    pub fn new(dir: impl Into<PathBuf>, budget: u64) -> Self {
        let dir = dir.into();
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            if entry.file_name() != "starter" {
                let path = entry.path();
                let _ = std::fs::remove_dir_all(&path).or_else(|_| std::fs::remove_file(&path));
            }
        }
        History {
            dir,
            budget,
            used: 0,
            made: BTreeMap::new(),
            named: HashMap::new(),
            pinned: None,
            deleted: HashMap::new(),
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

    /// Keep copy `id` while the student restores from it.
    pub fn pin(&mut self, id: i64) {
        self.pinned = Some(id);
    }

    fn blob(&self, f: &FileEntry) -> PathBuf {
        let mode = if f.executable { "x" } else { "r" };
        self.dir.join(".files").join(format!("{}-{mode}", f.sha256))
    }

    /// The bytes `files` add: their contents not kept yet.
    fn needed(&self, files: &[FileEntry]) -> u64 {
        let mut new = HashSet::new();
        files
            .iter()
            .filter(|f| {
                let blob = self.blob(f);
                !blob.exists() && new.insert(blob)
            })
            .map(|f| f.size)
            .sum()
    }

    /// Remove the contents of `files` no folder links any more.
    fn forget(&mut self, files: &[FileEntry]) {
        let linked: HashSet<PathBuf> = self
            .made
            .values()
            .flat_map(|(_, f)| f)
            .chain(self.named.values().flatten())
            .map(|f| self.blob(f))
            .collect();
        let mut gone = HashSet::new();
        for f in files {
            let blob = self.blob(f);
            if !linked.contains(&blob)
                && gone.insert(blob.clone())
                && std::fs::remove_file(&blob).is_ok()
            {
                self.used = self.used.saturating_sub(f.size);
            }
        }
    }

    /// Push out the oldest copies (older than `id`, for [`Room::Older`])
    /// until `needed` more bytes fit.
    fn make_room(&mut self, needed: u64, id: Option<i64>, room: Room) -> Result<(), String> {
        if needed > self.budget {
            return Err("that copy is bigger than ~/history holds".into());
        }
        while self.used + needed > self.budget {
            let oldest = self.made.keys().copied().find(|k| {
                Some(*k) != self.pinned
                    && Some(*k) != id
                    && (room == Room::Any || id.is_none_or(|id| *k < id))
            });
            let Some(oldest) = oldest else {
                return Err("~/history is full".into());
            };
            if let Some((path, files)) = self.made.remove(&oldest) {
                let _ = std::fs::remove_dir_all(&path);
                self.forget(&files);
            }
        }
        Ok(())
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

    /// Put `files` in the folder `name` (replacing what's there).
    fn link(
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

    /// Put `files` in the folder `name`, kept by name (replacing what's
    /// there), each file's contents from `fill` unless they're kept already.
    pub fn fill(
        &mut self,
        name: &str,
        files: &[FileEntry],
        fill: &mut dyn FnMut(&FileEntry, &Path) -> Result<(), String>,
    ) -> Result<PathBuf, String> {
        self.make_room(self.needed(files), None, Room::Any)?;
        let at = self.link(name, files, fill)?;
        if let Some(before) = self.named.insert(name.to_owned(), files.to_vec()) {
            self.forget(&before);
        }
        Ok(at)
    }

    /// Put copy `info`'s `files` in its folder, once, pushing out what
    /// `room` lets it if `~/history` is full.
    pub fn copy(
        &mut self,
        info: &SnapshotInfo,
        files: &[FileEntry],
        fill: &mut dyn FnMut(&FileEntry, &Path) -> Result<(), String>,
        room: Room,
    ) -> Result<PathBuf, String> {
        if let Some(there) = self.of(info.id) {
            return Ok(there.to_owned());
        }
        let mut name = folder(info).ok_or("checkpoints aren't kept in ~/history")?;
        if self.made.values().any(|(p, _)| p.ends_with(&name)) {
            name = format!("{name}-{}", info.id);
        }
        self.make_room(self.needed(files), Some(info.id), room)?;
        let at = self.link(&name, files, fill)?;
        self.made.insert(info.id, (at.clone(), files.to_vec()));
        Ok(at)
    }
}

impl History {
    /// Copy `info`, which an admin deleted: its folder holds only a note
    /// saying so, in place of its files if they were here.
    pub fn mark_deleted(&mut self, info: &SnapshotInfo) -> Result<PathBuf, String> {
        if let Some(at) = self.deleted.get(&info.id) {
            return Ok(at.clone());
        }
        let deleted_at = info.deleted_at.as_deref().ok_or("it isn't deleted")?;
        if self.pinned == Some(info.id) {
            self.pinned = None;
        }
        let at = match self.made.remove(&info.id) {
            Some((path, files)) => {
                let _ = std::fs::remove_dir_all(&path);
                self.forget(&files);
                path
            }
            None => {
                let mut name = folder(info).ok_or("checkpoints aren't kept in ~/history")?;
                let taken = |name: &str| {
                    self.made
                        .values()
                        .map(|(p, _)| p)
                        .chain(self.deleted.values())
                        .any(|p| p.ends_with(name))
                };
                if taken(&name) {
                    name = format!("{name}-{}", info.id);
                }
                self.dir.join(name)
            }
        };
        std::fs::create_dir_all(&at).map_err(io(&at))?;
        let note = at.join(DELETED);
        let text = format!(
            "{}.\nIts files aren't kept any more, so it can't be restored.\n",
            deleted_said(deleted_at)
        );
        let _ = std::fs::remove_file(&note);
        std::fs::write(&note, text).map_err(io(&note))?;
        std::fs::set_permissions(&note, std::fs::Permissions::from_mode(0o444))
            .map_err(io(&note))?;
        self.deleted.insert(info.id, at.clone());
        Ok(at)
    }

    /// The folder of copy `id`, which an admin deleted.
    pub fn deleted_of(&self, id: i64) -> Option<&Path> {
        self.deleted.get(&id).map(PathBuf::as_path)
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
        workspace: String::new(),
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
            deleted_at: None,
        }
    }

    #[test]
    fn a_deleted_copy_leaves_only_a_note_where_its_files_were() {
        let t = Temp::new("history-deleted");
        let mut h = History::new(t.0.join("h"), BUDGET);
        let mut fetch =
            |_: &FileEntry, to: &Path| std::fs::write(to, b"secret").map_err(|e| e.to_string());
        let kept = info(1, SnapshotKind::Final, 1);
        let at = h
            .copy(
                &kept,
                &[entry("notes.txt", b"secret")],
                &mut fetch,
                Room::Older,
            )
            .unwrap();
        assert!(at.join("notes.txt").exists());
        let deleted = SnapshotInfo {
            deleted_at: Some("2026-12-22T15:04:05.120Z".into()),
            ..kept
        };
        let marked = h.mark_deleted(&deleted).unwrap();
        assert_eq!(marked, at, "in the same place");
        assert!(!at.join("notes.txt").exists());
        assert_eq!(h.of(1), None, "not a copy to restore from any more");
        assert_eq!(h.deleted_of(1), Some(at.as_path()));
        let note = std::fs::read_to_string(at.join(DELETED)).unwrap();
        assert!(
            note.starts_with("Deleted by an admin on 2026-12-22 15:04 UTC.\n"),
            "{note}"
        );
        assert_eq!(
            std::fs::read_dir(t.0.join("h/.files")).unwrap().count(),
            0,
            "its contents went with it"
        );

        let never_here = SnapshotInfo {
            deleted_at: Some("2026-12-22T15:04:05Z".into()),
            ..info(2, SnapshotKind::Submit, 1)
        };
        let marked = h.mark_deleted(&never_here).unwrap();
        assert!(marked.ends_with("attempt-1/submit-2026-12-21T10-05-03"));
        assert!(marked.join(DELETED).exists());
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
        let mut h = History::new(t.0.join("h"), BUDGET);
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
            .copy(
                &info(1, SnapshotKind::Submit, 1),
                &one,
                &mut fetch,
                Room::Older,
            )
            .unwrap();
        let b = h
            .copy(
                &info(2, SnapshotKind::Final, 1),
                &two,
                &mut fetch,
                Room::Older,
            )
            .unwrap();
        assert_eq!(
            h.copy(
                &info(1, SnapshotKind::Submit, 1),
                &one,
                &mut fetch,
                Room::Older
            )
            .unwrap(),
            a
        );
        let mut tiny = History::new(t.0.join("tiny"), 3);
        let small = tiny.copy(
            &info(3, SnapshotKind::Final, 1),
            &one,
            &mut fetch,
            Room::Older,
        );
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
    fn the_oldest_copies_make_room_and_their_contents_go() {
        let t = Temp::new("history-room");
        std::fs::create_dir_all(t.0.join("starter")).unwrap();
        std::fs::create_dir_all(t.0.join("attempt-9/final")).unwrap();
        // 10 bytes: room for two of these copies.
        let mut h = History::new(&t.0, 10);
        assert!(t.0.join("starter").exists(), "the starter files stay");
        assert!(
            !t.0.join("attempt-9").exists(),
            "an earlier run's copies go"
        );
        let mut fetch = |f: &FileEntry, to: &Path| {
            std::fs::write(to, &f.path.as_bytes()[..f.size as usize]).map_err(|e| e.to_string())
        };
        let copy = |n: &str| [entry(n, &n.as_bytes()[..4]), entry("same", b"s")];
        let c = |id| info(id, SnapshotKind::Submit, 1);
        let (one, two, three) = (copy("one1"), copy("two2"), copy("thr3"));
        let mut i1 = c(1);
        i1.created_at = "2026-12-21T10:00:01Z".into();
        let mut i2 = c(2);
        i2.created_at = "2026-12-21T10:00:02Z".into();
        let mut i3 = c(3);
        i3.created_at = "2026-12-21T10:00:03Z".into();
        // Filled newest first, as the daemon does: the oldest doesn't fit.
        h.copy(&i3, &three, &mut fetch, Room::Older).unwrap();
        h.copy(&i2, &two, &mut fetch, Room::Older).unwrap();
        assert!(
            h.copy(&i1, &one, &mut fetch, Room::Older).is_err(),
            "only older ones make room"
        );
        assert_eq!(h.used, 9);
        // Asked for, it pushes out the oldest there.
        let at = h.copy(&i1, &one, &mut fetch, Room::Any).unwrap();
        assert!(h.of(2).is_none() && h.of(3).is_some() && at.exists());
        let blobs = std::fs::read_dir(t.0.join(".files")).unwrap().count();
        assert_eq!(
            (h.used, blobs),
            (9, 3),
            "two's contents went; the shared one stayed"
        );
        h.pin(1);
        h.copy(&i2, &two, &mut fetch, Room::Any).unwrap();
        assert!(
            h.of(1).is_some() && h.of(3).is_none(),
            "the pinned copy stays"
        );
        let big = [entry("big", b"0123456789A")];
        assert!(
            h.copy(&c(4), &big, &mut fetch, Room::Any).is_err(),
            "too big for it"
        );
        assert!(
            h.of(1).is_some() && h.of(2).is_some(),
            "nothing pushed out for it"
        );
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
