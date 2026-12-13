//! Saving what `hammer download` and `hammer results export` fetch, and
//! unpacking submissions' zips.

use std::io::Read;
use std::path::{Path, PathBuf};

/// Write `bytes` as `name` in `dir`, which is made if missing.
pub fn save(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    let path = dir.join(name);
    std::fs::write(&path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(path)
}

/// What unpacking found.
#[derive(Debug, PartialEq, Eq)]
pub struct Unpacked {
    pub files: usize,
    /// Distinct top-level folders (a class's zip has one per student).
    pub folders: usize,
}

/// Unpack a zip into `dir` (made if missing), refusing entries that would land
/// outside it.
pub fn extract(bytes: &[u8], dir: &Path) -> Result<Unpacked, String> {
    let mut archive =
        zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("not a zip: {e}"))?;
    let mut files = 0;
    let mut tops = std::collections::BTreeSet::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let Some(rel) = entry.enclosed_name() else {
            return Err(format!(
                "refusing {:?}: it would land outside {}",
                entry.name(),
                dir.display()
            ));
        };
        if entry.is_dir() {
            continue;
        }
        let path = dir.join(&rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot make {}: {e}", parent.display()))?;
        }
        let mut content = Vec::new();
        entry.read_to_end(&mut content).map_err(|e| e.to_string())?;
        std::fs::write(&path, &content)
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode & 0o755));
        }
        let mut parts = rel.components();
        if let (Some(first), Some(_)) = (parts.next(), parts.next()) {
            tops.insert(first.as_os_str().to_owned());
        }
        files += 1;
    }
    Ok(Unpacked {
        files,
        folders: tops.len(),
    })
}

/// "4.1 KB".
pub fn size(bytes: usize) -> String {
    match bytes {
        b if b < 1024 => format!("{b} B"),
        b if b < 1024 * 1024 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, content) in files {
            w.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(content).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn a_class_zip_unpacks_a_folder_per_student_and_nothing_escapes() {
        let dir = std::env::temp_dir().join(format!("hammer-extract-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let class = zip_of(&[
            ("a@ufl.edu/linked_list.py", b"x"),
            ("a@ufl.edu/.pedagog/results.yaml", b"tests: []"),
            ("b@ufl.edu/linked_list.py", b"y"),
        ]);
        assert_eq!(
            extract(&class, &dir).unwrap(),
            Unpacked {
                files: 3,
                folders: 2
            }
        );
        assert_eq!(
            std::fs::read(dir.join("b@ufl.edu/linked_list.py")).unwrap(),
            b"y"
        );
        let evil = zip_of(&[("../escape.txt", b"no")]);
        assert!(extract(&evil, &dir).is_err());
        assert!(!dir.parent().unwrap().join("escape.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(size(4200), "4.1 KB");
    }
}
