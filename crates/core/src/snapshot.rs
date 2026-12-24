//! What a workspace copy (a checkpoint, a snapshot, the final files) takes:
//! every file but the rebuildable folders, OS clutter and the assignment's
//! `snapshot.exclude`; and, for a copy over the size limit, which folders
//! make it big.

use std::collections::BTreeMap;

use crate::api::FileEntry;
use crate::recipe::limits::ViewFiles;
use crate::recipe::submission::{Patterns, is_junk};

/// Folders anything can rebuild: never copied, at any depth.
pub const REBUILDABLE: [&str; 5] = [".git", "node_modules", ".venv", "__pycache__", "target"];

/// Whether `path` (relative, `/`-separated) is in a rebuildable folder.
pub fn rebuildable(path: &str) -> bool {
    path.split('/').any(|seg| REBUILDABLE.contains(&seg))
}

/// The rules for one workspace: the assignment's `snapshot.exclude` on top
/// of [`REBUILDABLE`] and clutter.
#[derive(Clone, Debug, Default)]
pub struct Rules {
    exclude: Patterns,
}

impl Rules {
    pub fn new(exclude: Vec<String>) -> Result<Self, String> {
        Ok(Rules {
            exclude: Patterns::new(exclude)?,
        })
    }

    /// The rules from `snapshot.exclude` as stored (a JSON list); none
    /// stored, only the defaults.
    pub fn from_json(stored: Option<&str>) -> Result<Self, String> {
        let list: Vec<String> = match stored.map(str::trim) {
            None | Some("") => Vec::new(),
            Some(json) => serde_json::from_str(json)
                .map_err(|e| format!("snapshot.exclude as stored: {e}"))?,
        };
        Rules::new(list)
    }

    pub fn exclude(&self) -> &[String] {
        self.exclude.sources()
    }

    /// Whether the file at `path` (relative, `/`-separated) is copied.
    pub fn keeps(&self, path: &str) -> bool {
        !rebuildable(path) && !is_junk(path) && !self.exclude.matches(path)
    }
}

/// Where one of a student's workspace attempts stands, for whether they see
/// its files (its submissions' files, snapshots and final files).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Standing {
    /// It's the attempt running now, the one the student is working in.
    pub running: bool,
    /// It has ended.
    pub ended: bool,
    /// The student's close has passed.
    pub closed: bool,
    /// The assignment's results are released.
    pub released: bool,
}

/// Whether a student sees an attempt's files under `view_files`. The attempt
/// running now is always theirs to see; staff see everything (not asked).
pub fn files_shown(view: ViewFiles, s: Standing) -> bool {
    s.running
        || match view {
            ViewFiles::Visible => true,
            ViewFiles::AfterAttempt => s.ended,
            ViewFiles::AfterEnd => s.closed || s.released,
            ViewFiles::AfterPublish => s.released,
            ViewFiles::Hidden => false,
        }
}

/// A folder (or a file at the top) and how much it holds.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Heavy {
    pub path: String,
    pub bytes: u64,
}

/// The `n` biggest top-level folders (and files at the top), biggest first;
/// within the biggest folder, its own biggest folders too, so the student
/// sees where the bulk is.
pub fn biggest(files: &[FileEntry], n: usize) -> Vec<Heavy> {
    let mut top: BTreeMap<&str, u64> = BTreeMap::new();
    for f in files {
        let first = f.path.split('/').next().unwrap_or(&f.path);
        *top.entry(first).or_default() += f.size;
    }
    let mut out: Vec<Heavy> = top
        .into_iter()
        .map(|(path, bytes)| Heavy {
            path: path.to_owned(),
            bytes,
        })
        .collect();
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.path.cmp(&b.path)));
    out.truncate(n);
    let Some(first) = out.first().map(|h| h.path.clone()) else {
        return out;
    };
    let prefix = format!("{first}/");
    let mut inner: BTreeMap<String, u64> = BTreeMap::new();
    for f in files.iter().filter(|f| f.path.starts_with(&prefix)) {
        let rest = &f.path[prefix.len()..];
        if let Some((sub, _)) = rest.split_once('/') {
            *inner.entry(format!("{prefix}{sub}")).or_default() += f.size;
        }
    }
    let mut inner: Vec<Heavy> = inner
        .into_iter()
        .map(|(path, bytes)| Heavy { path, bytes })
        .collect();
    inner.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.path.cmp(&b.path)));
    inner.truncate(n.saturating_sub(1).min(3));
    out.splice(1..1, inner);
    out
}

/// A size as people read it: `312 MB`, `4.5 KB`.
pub fn spoken_size(bytes: u64) -> String {
    const UNITS: [(u64, &str); 3] = [(1_000_000_000, "GB"), (1_000_000, "MB"), (1_000, "KB")];
    for (unit, name) in UNITS {
        if bytes >= unit {
            let whole = bytes / unit;
            let tenth = (bytes % unit) * 10 / unit;
            return if whole >= 100 || tenth == 0 {
                format!("{whole} {name}")
            } else {
                format!("{whole}.{tenth} {name}")
            };
        }
    }
    format!("{bytes} bytes")
}

/// Why a copy over the limit wasn't taken, in words: its size, the limit,
/// and the biggest folders.
pub fn over_limit(total: u64, limit: u64, heavy: &[Heavy]) -> String {
    let named: Vec<String> = heavy
        .iter()
        .map(|h| format!("{} ({})", h.path, spoken_size(h.bytes)))
        .collect();
    format!(
        "your workspace is {}, over this course's {} limit for saved copies \
         (rebuildable folders and the assignment's exclusions aren't counted); \
         the biggest: {}",
        spoken_size(total),
        spoken_size(limit),
        named.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, size: u64) -> FileEntry {
        FileEntry {
            path: path.into(),
            sha256: "0".repeat(64),
            size,
            executable: false,
        }
    }

    #[test]
    fn rebuildable_folders_clutter_and_excludes_are_left_out() {
        let r = Rules::new(vec!["*.bin".into(), "/scratch/".into()]).unwrap();
        for kept in ["main.py", "src/lib.rs", "notes/target.txt", "src/scratch/a"] {
            assert!(r.keeps(kept), "{kept}");
        }
        for left in [
            ".git/HEAD",
            "web/node_modules/x/index.js",
            ".venv/bin/python",
            "pkg/__pycache__/m.pyc",
            "target/debug/app",
            "rust/target",
            ".DS_Store",
            "a/._b",
            "data/big.bin",
            "scratch/notes.txt",
        ] {
            assert!(!r.keeps(left), "{left}");
        }
    }

    #[test]
    fn rebuildable_is_any_folder_at_any_depth() {
        assert!(rebuildable("web/node_modules/x.js"));
        assert!(rebuildable(".git/HEAD"));
        assert!(!rebuildable("src/targets.py"));
        assert!(!rebuildable("notes/target.txt.bak"));
    }

    #[test]
    fn view_files_says_when_an_attempt_shows() {
        let earlier = Standing::default();
        let ended = Standing {
            ended: true,
            ..earlier
        };
        let closed = Standing {
            closed: true,
            ..ended
        };
        let released = Standing {
            released: true,
            ..earlier
        };
        let running = Standing {
            running: true,
            ..earlier
        };
        let shown =
            |v: ViewFiles| [earlier, ended, closed, released, running].map(|s| files_shown(v, s));
        assert_eq!(shown(ViewFiles::Visible), [true; 5]);
        assert_eq!(
            shown(ViewFiles::AfterAttempt),
            [false, true, true, false, true]
        );
        assert_eq!(shown(ViewFiles::AfterEnd), [false, false, true, true, true]);
        assert_eq!(
            shown(ViewFiles::AfterPublish),
            [false, false, false, true, true]
        );
        assert_eq!(
            shown(ViewFiles::Hidden),
            [false, false, false, false, true],
            "the running attempt is always its student's"
        );
    }

    #[test]
    fn stored_excludes_read_back() {
        assert!(Rules::from_json(None).unwrap().exclude().is_empty());
        let r = Rules::from_json(Some(r#"["data/"]"#)).unwrap();
        assert_eq!(r.exclude(), ["data/"]);
        assert!(!r.keeps("data/x.csv"));
        assert!(Rules::from_json(Some("not json")).is_err());
        assert!(Rules::from_json(Some(r#"["a["]"#)).is_err());
    }

    #[test]
    fn the_biggest_folders_and_where_their_bulk_is() {
        let files = [
            file("data/raw/a.csv", 150_000_000),
            file("data/raw/b.csv", 50_000_000),
            file("data/clean/c.csv", 30_000_000),
            file("data/readme.md", 1_000),
            file("src/main.py", 2_000),
            file("model.pt", 90_000_000),
        ];
        let heavy = biggest(&files, 3);
        let shown: Vec<(&str, u64)> = heavy.iter().map(|h| (h.path.as_str(), h.bytes)).collect();
        assert_eq!(
            shown,
            [
                ("data", 230_001_000),
                ("data/raw", 200_000_000),
                ("data/clean", 30_000_000),
                ("model.pt", 90_000_000),
                ("src", 2_000),
            ]
        );
        assert!(biggest(&[], 3).is_empty());
        let said = over_limit(320_003_000, 200_000_000, &heavy[..2]);
        assert!(
            said.starts_with("your workspace is 320 MB, over this course's 200 MB"),
            "{said}"
        );
        assert!(said.ends_with("data (230 MB), data/raw (200 MB)"), "{said}");
    }

    #[test]
    fn sizes_are_spoken() {
        assert_eq!(spoken_size(999), "999 bytes");
        assert_eq!(spoken_size(4_500), "4.5 KB");
        assert_eq!(spoken_size(200_000_000), "200 MB");
        assert_eq!(spoken_size(1_250_000_000), "1.2 GB");
        assert_eq!(spoken_size(312_400_000), "312 MB");
    }
}
