//! The workspace's files as a copy takes them (`core::snapshot`'s rules):
//! each kept file's path, size, mode and SHA-256. Hashes are remembered by
//! path, size and modification time, so a walk rehashes only what changed.
//! Symbolic links aren't followed or copied.

use std::collections::HashMap;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use pedagog_core::api::{FileEntry, Manifest};
use pedagog_core::snapshot::Rules;
use sha2::{Digest, Sha256};

/// One walk: the manifest, and the files it couldn't read.
#[derive(Debug, Default)]
pub struct Walked {
    pub manifest: Manifest,
    pub unreadable: Vec<String>,
}

#[derive(Clone, Debug)]
struct Known {
    size: u64,
    modified_ns: u128,
    sha256: String,
}

#[derive(Debug)]
pub struct Walker {
    root: PathBuf,
    rules: Rules,
    known: HashMap<String, Known>,
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The SHA-256 of what `reader` holds, read a piece at a time.
pub fn sha256_of(mut reader: impl Read) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        match reader.read(&mut buf)? {
            0 => return Ok(hex(&hasher.finalize())),
            n => hasher.update(&buf[..n]),
        }
    }
}

/// A manifest's own hash: whether anything changed since the last copy.
pub fn manifest_hash(m: &Manifest) -> String {
    hex(&Sha256::digest(serde_json::to_vec(m).unwrap_or_default()))
}

impl Walker {
    pub fn new(root: impl Into<PathBuf>, rules: Rules) -> Self {
        Walker {
            root: root.into(),
            rules,
            known: HashMap::new(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn walk(&mut self) -> Walked {
        let mut out = Walked::default();
        let mut seen = HashMap::new();
        let entries = walkdir::WalkDir::new(&self.root)
            .follow_links(false)
            .sort_by_file_name()
            .into_iter()
            .filter_entry(|e| {
                relative(&self.root, e.path()).is_none_or(|rel| self.rules.keeps(&rel))
            });
        for entry in entries {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    let at = e.path().and_then(|p| relative(&self.root, p));
                    out.unreadable.push(at.unwrap_or_else(|| e.to_string()));
                    continue;
                }
            };
            if !entry.file_type().is_file() {
                continue;
            }
            let Some(rel) = relative(&self.root, entry.path()) else {
                continue;
            };
            match self.entry(entry.path(), &rel) {
                Ok((file, known)) => {
                    seen.insert(rel, known);
                    out.manifest.files.push(file);
                }
                Err(_) => out.unreadable.push(rel),
            }
        }
        self.known = seen;
        out
    }

    fn entry(&self, path: &Path, rel: &str) -> std::io::Result<(FileEntry, Known)> {
        let meta = std::fs::metadata(path)?;
        let modified_ns = meta
            .modified()?
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let size = meta.len();
        let sha256 = match self.known.get(rel) {
            Some(k) if k.size == size && k.modified_ns == modified_ns => k.sha256.clone(),
            _ => sha256_of(std::fs::File::open(path)?)?,
        };
        let file = FileEntry {
            path: rel.to_owned(),
            sha256: sha256.clone(),
            size,
            executable: meta.permissions().mode() & 0o111 != 0,
        };
        Ok((
            file,
            Known {
                size,
                modified_ns,
                sha256,
            },
        ))
    }
}

/// `path` under `root`, `/`-separated; `None` for the root itself or a
/// name that isn't text.
fn relative(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let parts: Option<Vec<&str>> = rel.components().map(|c| c.as_os_str().to_str()).collect();
    let joined = parts?.join("/");
    (!joined.is_empty()).then_some(joined)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A fresh folder under the system's temp folder, removed when dropped.
    pub(crate) struct Temp(pub PathBuf);

    impl Temp {
        pub(crate) fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "pedagog-daemon-{name}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Temp(dir)
        }

        pub(crate) fn write(&self, rel: &str, contents: &[u8]) {
            let path = self.0.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn paths(w: &Walked) -> Vec<&str> {
        w.manifest.files.iter().map(|f| f.path.as_str()).collect()
    }

    #[test]
    fn a_walk_keeps_what_copies_take_and_hashes_it() {
        let t = Temp::new("walk");
        t.write("main.py", b"print(1)\n");
        t.write("src/lib.py", b"x = 1\n");
        t.write(".git/HEAD", b"ref\n");
        t.write("web/node_modules/a/index.js", b"js");
        t.write("pkg/__pycache__/m.pyc", b"pyc");
        t.write("data/big.bin", b"0101");
        t.write(".DS_Store", b"junk");
        std::os::unix::fs::symlink("/etc/passwd", t.0.join("link")).unwrap();
        std::fs::set_permissions(t.0.join("main.py"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        let rules = Rules::new(vec!["*.bin".into()]).unwrap();
        let mut w = Walker::new(&t.0, rules);
        let walked = w.walk();
        assert_eq!(
            paths(&walked),
            ["main.py", "src/lib.py"],
            "sorted, links left out"
        );
        let main = &walked.manifest.files[0];
        assert_eq!(main.sha256, sha256_of(&b"print(1)\n"[..]).unwrap());
        assert_eq!((main.size, main.executable), (9, true));
        assert!(!walked.manifest.files[1].executable);
        assert!(walked.unreadable.is_empty());
        let before = manifest_hash(&walked.manifest);
        assert_eq!(manifest_hash(&w.walk().manifest), before, "nothing changed");
        t.write("src/lib.py", b"x = 2\n");
        let changed = w.walk();
        assert_ne!(manifest_hash(&changed.manifest), before);
        assert_eq!(
            changed.manifest.files[1].sha256,
            sha256_of(&b"x = 2\n"[..]).unwrap(),
            "rehashed: its size or time moved"
        );
    }

    #[test]
    fn unreadable_files_are_named_not_fatal() {
        let t = Temp::new("unreadable");
        t.write("ok.txt", b"ok");
        t.write("secret/key", b"k");
        std::fs::set_permissions(t.0.join("secret"), std::fs::Permissions::from_mode(0o000))
            .unwrap();
        let walked = Walker::new(&t.0, Rules::default()).walk();
        std::fs::set_permissions(t.0.join("secret"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        assert_eq!(paths(&walked), ["ok.txt"]);
        if walked.unreadable.is_empty() {
            // Root reads everything (as in some CI containers).
            return;
        }
        assert_eq!(walked.unreadable, ["secret"]);
    }
}
