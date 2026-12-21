//! `cargo xtask registry-dev <id>`: build and test a registry interface
//! (`registries/<id>`) against this checkout's contract crate instead of its
//! git pin, then put the interface's `Cargo.lock` back as it was.

use std::path::{Path, PathBuf};
use std::process::Command;

use pedagog_e2e::{Result, root};

use crate::shown;

/// The git source the interfaces pin the contract crate from.
const CONTRACT_SOURCE: &str = "https://github.com/pedagog-org/pedagog";
const CONTRACT: &str = "pedagog-registry";

pub(crate) fn registry_dev(id: &str) -> Result<()> {
    let root = root();
    let dir = interface_dir(&root, id)?;
    let lock = dir.join("Cargo.lock");
    let saved = std::fs::read(&lock).ok();
    let patch = patch_config(&root.join("crates/registry"));
    let built = build_and_test(&dir, &lock, &patch);
    let restored = restore(&lock, saved.as_deref());
    built.and(restored)
}

fn build_and_test(dir: &Path, lock: &Path, patch: &str) -> Result<()> {
    for args in cargo_args(patch) {
        shown(Command::new("cargo").args(&args).current_dir(dir))?;
        // Cargo only warns when a patch matches nothing.
        let text = std::fs::read_to_string(lock).map_err(|e| e.to_string())?;
        if !patched(&text) {
            return Err(format!(
                "{} still comes from git: is crates/registry's version the one the interface asks for?",
                CONTRACT
            ));
        }
    }
    Ok(())
}

/// `registries/<id>`, which must be checked out.
fn interface_dir(root: &Path, id: &str) -> Result<PathBuf> {
    let valid = !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !valid {
        return Err(format!("`{id}` isn't a registry id (like `open-vsx`)"));
    }
    let dir = root.join("registries").join(id);
    if dir.join("Cargo.toml").is_file() {
        Ok(dir)
    } else {
        Err(format!(
            "{} isn't checked out: git submodule update --init registries/{id}",
            dir.display()
        ))
    }
}

/// Cargo's `--config` value patching the contract's git source with `crate_dir`.
fn patch_config(crate_dir: &Path) -> String {
    let path = crate_dir
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!("patch.\"{CONTRACT_SOURCE}\".{CONTRACT}.path=\"{path}\"")
}

fn cargo_args(patch: &str) -> [Vec<String>; 2] {
    let with = |cmd: &[&str]| {
        cmd.iter()
            .map(|s| s.to_string())
            .chain(["--config".to_owned(), patch.to_owned()])
            .collect()
    };
    [with(&["build", "--all-targets"]), with(&["test"])]
}

/// Whether the lock takes the contract from a path (no `source`) rather than git.
fn patched(lock: &str) -> bool {
    let name = format!("name = \"{CONTRACT}\"");
    let mut found = false;
    for package in lock.split("[[package]]") {
        if package.lines().any(|l| l.trim() == name) {
            found = true;
            if package
                .lines()
                .any(|l| l.trim_start().starts_with("source ="))
            {
                return false;
            }
        }
    }
    found
}

/// Put the lock back as it was: `saved`, or no lock if there was none.
fn restore(lock: &Path, saved: Option<&[u8]>) -> Result<()> {
    let now = std::fs::read(lock).ok();
    if now.as_deref() == saved {
        return Ok(());
    }
    match saved {
        Some(bytes) => std::fs::write(lock, bytes),
        None => std::fs::remove_file(lock),
    }
    .map_err(|e| format!("couldn't restore {}: {e}", lock.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("xtask-registry-dev-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_patch_names_the_git_source_and_the_crate() {
        assert_eq!(
            patch_config(Path::new("/src/pedagog/crates/registry")),
            r#"patch."https://github.com/pedagog-org/pedagog".pedagog-registry.path="/src/pedagog/crates/registry""#
        );
        assert_eq!(
            patch_config(Path::new(r#"C:\a "b"\registry"#)),
            r#"patch."https://github.com/pedagog-org/pedagog".pedagog-registry.path="C:\\a \"b\"\\registry""#
        );
    }

    #[test]
    fn both_steps_carry_the_patch() {
        let [build, test] = cargo_args("P");
        assert_eq!(build, ["build", "--all-targets", "--config", "P"]);
        assert_eq!(test, ["test", "--config", "P"]);
    }

    #[test]
    fn ids_are_plain_names_of_checked_out_interfaces() {
        let root = scratch("ids");
        std::fs::create_dir_all(root.join("registries/open-vsx")).unwrap();
        std::fs::create_dir_all(root.join("registries/pypi")).unwrap();
        std::fs::write(root.join("registries/open-vsx/Cargo.toml"), "").unwrap();
        assert_eq!(
            interface_dir(&root, "open-vsx").unwrap(),
            root.join("registries/open-vsx")
        );
        let missing = interface_dir(&root, "pypi").unwrap_err();
        assert!(
            missing.contains("git submodule update --init registries/pypi"),
            "{missing}"
        );
        for bad in ["", "../open-vsx", "open/vsx", "Open-VSX"] {
            assert!(interface_dir(&root, bad).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_lock_is_patched_when_the_contract_has_no_source() {
        let git = r#"
[[package]]
name = "pedagog-registry"
version = "0.0.0"
source = "git+https://github.com/pedagog-org/pedagog?rev=abc#abc"

[[package]]
name = "serde"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
"#;
        assert!(!patched(git));
        let path = git.replace(
            "source = \"git+https://github.com/pedagog-org/pedagog?rev=abc#abc\"\n",
            "",
        );
        assert!(patched(&path));
        assert!(!patched("[[package]]\nname = \"serde\"\n"));
    }

    #[test]
    fn the_lock_is_put_back_or_removed() {
        let dir = scratch("restore");
        let lock = dir.join("Cargo.lock");
        std::fs::write(&lock, "patched").unwrap();
        restore(&lock, Some(b"pinned")).unwrap();
        assert_eq!(std::fs::read(&lock).unwrap(), b"pinned");
        restore(&lock, Some(b"pinned")).unwrap();
        assert_eq!(std::fs::read(&lock).unwrap(), b"pinned");
        restore(&lock, None).unwrap();
        assert!(!lock.exists());
        restore(&lock, None).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
