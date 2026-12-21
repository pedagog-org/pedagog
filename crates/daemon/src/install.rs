//! The pod's init step: the daemon image's `pedagog` command (and later the
//! extension) into a folder code-server's container mounts read-only.

use std::path::Path;

/// Copy the `pedagog` beside this binary into `dir/bin`.
pub fn install(dir: &str) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| format!("finding myself: {e}"))?;
    let from = me.parent().ok_or("the daemon has no folder")?.to_path_buf();
    install_from(&from, Path::new(dir))?;
    tracing::info!(dir, "pedagog installed");
    Ok(())
}

fn install_from(from: &Path, dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).map_err(|e| format!("making {}: {e}", bin.display()))?;
    let to = bin.join("pedagog");
    std::fs::copy(from.join("pedagog"), &to)
        .map_err(|e| format!("copying pedagog to {}: {e}", to.display()))?;
    std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("making {} runnable: {e}", to.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_command_is_copied_runnable() {
        let root = std::env::temp_dir().join(format!("pedagog-install-{}", std::process::id()));
        let (from, to) = (root.join("image"), root.join("opt"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::write(from.join("pedagog"), b"#!/bin/sh\n").unwrap();
        install_from(&from, &to).unwrap();
        let copied = to.join("bin/pedagog");
        assert_eq!(std::fs::read(&copied).unwrap(), b"#!/bin/sh\n");
        let mode = std::fs::metadata(&copied).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert!(install_from(&root.join("nowhere"), &to).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
