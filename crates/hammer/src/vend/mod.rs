use std::path::{Path, PathBuf};
use std::process::Command;

use miette::{Result, miette};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use pedagog_core::recipe::os::OsDef;
use pedagog_core::recipe::platform::PlatformRecipe;
use pedagog_core::recipe::primitives::ingredient::vend_path;
use pedagog_core::recipe::primitives::{Ingredient, IngredientFile, IngredientSource};
use pedagog_core::recipe::toolchain::ToolchainRecipe;

use crate::cli::VendArgs;

mod github;

struct RecipeTarget {
    /// Relative path used in output, e.g. "platform/workspace"
    label: String,
    ingredients: Vec<Ingredient>,
    /// Absolute path to the recipe's source directory
    recipe_dir: PathBuf,
}

pub fn run_vend(args: VendArgs, dirs: Vec<PathBuf>) -> Result<()> {
    let targets = collect_targets(&args, &dirs)?;
    if args.prune {
        for removed in prune(&dirs, &targets)? {
            println!("Pruned {}", removed.display());
        }
    }

    if targets.is_empty() {
        println!("Nothing to vend.");
        return Ok(());
    }

    let mut any_error = false;
    for target in targets {
        if target.ingredients.is_empty() {
            println!("Vending {} ... nothing to vend", target.label);
            continue;
        }
        // Every target's file: a build picks its own.
        for (to, file) in target.ingredients.iter().flat_map(|i| {
            i.all_files()
                .into_iter()
                .map(|(t, f)| (vend_path(t, &i.output), f))
        }) {
            let out_path = target
                .recipe_dir
                .join("ingredients")
                .join(&target.label)
                .join(&to);
            let out_dir = out_path.parent().unwrap_or(&out_path);
            std::fs::create_dir_all(out_dir)
                .map_err(|e| miette!("failed to create {}: {}", out_dir.display(), e))?;
            print!("Vending {} ... {to} ", target.label);
            if is_cached(file, &out_path) {
                println!("✓ (cached)");
                continue;
            }
            let fetched =
                fetch(file, &out_path).and_then(|()| verify_sha256(&out_path, &file.sha256));
            match fetched {
                Ok(()) => println!("✓"),
                Err(e) => {
                    println!("✗");
                    eprintln!("  error: {e}");
                    any_error = true;
                }
            }
        }
    }

    if any_error {
        Err(miette!("one or more ingredients failed to vend"))
    } else {
        Ok(())
    }
}

/// Delete files under each recipe directory's `ingredients/` that no target
/// declares (keeping `.keep`), then the directories left empty. Returns what
/// was removed, relative to its recipe directory.
fn prune(dirs: &[PathBuf], targets: &[RecipeTarget]) -> Result<Vec<PathBuf>> {
    let declared: std::collections::HashSet<PathBuf> = targets
        .iter()
        .flat_map(|t| {
            t.ingredients.iter().flat_map(|i| {
                i.all_files().into_iter().map(|(target, _)| {
                    t.recipe_dir
                        .join("ingredients")
                        .join(&t.label)
                        .join(vend_path(target, &i.output))
                })
            })
        })
        .collect();
    let mut removed = Vec::new();
    for dir in dirs {
        let root = dir.join("ingredients");
        if !root.is_dir() {
            continue;
        }
        // Deepest first, so a directory is visited after its contents.
        for entry in WalkDir::new(&root).min_depth(1).contents_first(true) {
            let entry = entry.map_err(|e| miette!("cannot read {}: {e}", root.display()))?;
            let path = entry.path();
            let relative = path.strip_prefix(dir).unwrap_or(path).to_owned();
            if entry.file_type().is_dir() {
                if std::fs::read_dir(path).is_ok_and(|mut d| d.next().is_none()) {
                    std::fs::remove_dir(path)
                        .map_err(|e| miette!("cannot remove {}: {e}", path.display()))?;
                }
            } else if entry.file_name() != ".keep" && !declared.contains(path) {
                std::fs::remove_file(path)
                    .map_err(|e| miette!("cannot remove {}: {e}", path.display()))?;
                removed.push(relative);
            }
        }
    }
    Ok(removed)
}

fn fetch(file: &IngredientFile, out_path: &Path) -> Result<(), String> {
    match &file.source {
        IngredientSource::Github(gh) => github::download(gh, out_path)?,
        IngredientSource::Url(url) => {
            let status = Command::new("curl")
                .args(["-fsSL", url.as_str(), "-o", &out_path.to_string_lossy()])
                .status()
                .map_err(|e| format!("failed to run curl: {e}"))?;
            if !status.success() {
                return Err(format!("curl failed for {url}"));
            }
        }
    }
    Ok(())
}

/// A previously vended file is reused while it still matches its checksum
/// (otherwise it's deleted and fetched again).
fn is_cached(file: &IngredientFile, path: &Path) -> bool {
    path.exists() && verify_sha256(path, &file.sha256).is_ok()
}

/// Refuses (and deletes) a download whose SHA-256 isn't the recipe's.
fn verify_sha256(path: &Path, expected: &str) -> Result<(), String> {
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let actual = format!("{:x}", hasher.finalize());
    if actual != expected {
        let _ = std::fs::remove_file(path);
        return Err(format!(
            "checksum mismatch: expected sha256 {expected}, got {actual}"
        ));
    }
    Ok(())
}

fn collect_targets(args: &VendArgs, dirs: &[PathBuf]) -> Result<Vec<RecipeTarget>> {
    let mut targets = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    for dir in dirs {
        collect_dir_targets(dir, args, &mut targets, &mut warnings)?;
    }

    for w in &warnings {
        eprintln!("warning: {w}");
    }

    Ok(targets)
}

fn collect_dir_targets(
    dir: &Path,
    args: &VendArgs,
    targets: &mut Vec<RecipeTarget>,
    warnings: &mut Vec<String>,
) -> Result<()> {
    for subdir in ["os", "platforms", "toolchains"] {
        let base = dir.join(subdir);
        if !base.exists() {
            continue;
        }
        for entry in WalkDir::new(&base)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().is_some_and(|x| x == "yaml"))
        {
            let path = entry.path();
            let src = std::fs::read_to_string(path)
                .map_err(|e| miette!("cannot read {}: {}", path.display(), e))?;

            match subdir {
                "os" => {
                    let def = match serde_yaml::from_str::<OsDef>(&src) {
                        Ok(d) => d,
                        Err(e) => {
                            warnings.push(unparsed(&src, &e, path));
                            continue;
                        }
                    };
                    if !matches_os_filter(args, def.id.as_str()) {
                        continue;
                    }
                    targets.push(RecipeTarget {
                        label: format!("os/{}", def.id),
                        ingredients: def.ingredients,
                        recipe_dir: dir.to_owned(),
                    });
                }
                "platforms" => {
                    let recipe = match serde_yaml::from_str::<PlatformRecipe>(&src) {
                        Ok(r) => r,
                        Err(e) => {
                            warnings.push(unparsed(&src, &e, path));
                            continue;
                        }
                    };
                    if !matches_platform_filter(args, &recipe.platform.to_string()) {
                        continue;
                    }
                    targets.push(RecipeTarget {
                        label: format!("platform/{}", recipe.platform),
                        ingredients: recipe.ingredients,
                        recipe_dir: dir.to_owned(),
                    });
                }
                "toolchains" => {
                    let tc = match serde_yaml::from_str::<ToolchainRecipe>(&src) {
                        Ok(t) => t,
                        Err(e) => {
                            warnings.push(unparsed(&src, &e, path));
                            continue;
                        }
                    };
                    let label = format!("toolchain/{}/{}", tc.id, tc.version);
                    if !matches_toolchain_filter(args, &label) {
                        continue;
                    }
                    targets.push(RecipeTarget {
                        label,
                        ingredients: tc.ingredients,
                        recipe_dir: dir.to_owned(),
                    });
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn matches_os_filter(args: &VendArgs, id: &str) -> bool {
    if no_filter(args) {
        return true;
    }
    args.os.as_deref() == Some(id)
}

fn matches_platform_filter(args: &VendArgs, kind: &str) -> bool {
    if no_filter(args) {
        return true;
    }
    args.platform.as_deref() == Some(kind)
}

fn matches_toolchain_filter(args: &VendArgs, label: &str) -> bool {
    if no_filter(args) {
        return true;
    }
    // label is "toolchain/<id>/<version>"; --toolchain may be "gcc" or "gcc:12"
    if let Some(filter) = &args.toolchain {
        let rest = label.strip_prefix("toolchain/").unwrap_or(label);
        let normalized = rest.replace('/', ":");
        return normalized == *filter || rest.starts_with(&format!("{}/", filter));
    }
    false
}

fn no_filter(args: &VendArgs) -> bool {
    args.assignment.is_none()
        && args.platform.is_none()
        && args.os.is_none()
        && args.toolchain.is_none()
}

/// A recipe file that didn't parse, laid out like rustc's.
fn unparsed(src: &str, e: &serde_yaml::Error, path: &Path) -> String {
    pedagog_core::recipe::problem::ParseError::from_yaml(src, e).render(&path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recipe_that_doesnt_parse_is_a_warning_with_where_and_a_fix() {
        let src = "id: ubuntu-22\ningredients: 5\n";
        let e = serde_yaml::from_str::<OsDef>(src).unwrap_err();
        let said = unparsed(src, &e, Path::new("os/ubuntu-22.yaml"));
        assert!(said.starts_with("ingredients: expected "), "{said}");
        assert!(said.contains("\n --> os/ubuntu-22.yaml:2:14\n"), "{said}");
        assert!(said.contains("\nhelp: "), "{said}");
    }

    fn scratch_file(name: &str, content: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hammer-vend-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("file");
        std::fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn prune_removes_only_what_no_recipe_declares() {
        let dir = std::env::temp_dir().join(format!("hammer-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ing = dir.join("ingredients");
        for (path, content) in [
            ("platform/workspace/code-server.deb", "new"),
            ("platform/workspace/linux-x64/cs.deb", "new"),
            ("platform/workspace/linux-x64/old.deb", "stale"),
            ("platform/interactive/code-server.deb", "stale"),
            ("toolchain/python/3.12/notes.txt", "stale"),
            (".keep", ""),
        ] {
            std::fs::create_dir_all(ing.join(path).parent().unwrap()).unwrap();
            std::fs::write(ing.join(path), content).unwrap();
        }
        let ingredient: Ingredient = serde_yaml::from_str(&format!(
            "output: code-server.deb\nurl: https://example.com/cs.deb\nsha256: {HELLO}\n"
        ))
        .unwrap();
        let per_target: Ingredient = serde_yaml::from_str(&format!(
            "output: cs.deb\nfiles:\n  linux-x64:\n    url: https://example.com/cs.deb\n    sha256: {HELLO}\n"
        ))
        .unwrap();
        let targets = [RecipeTarget {
            label: "platform/workspace".into(),
            ingredients: vec![ingredient, per_target],
            recipe_dir: dir.clone(),
        }];
        let mut removed = prune(std::slice::from_ref(&dir), &targets).unwrap();
        removed.sort();
        assert_eq!(
            removed,
            [
                PathBuf::from("ingredients/platform/interactive/code-server.deb"),
                PathBuf::from("ingredients/platform/workspace/linux-x64/old.deb"),
                PathBuf::from("ingredients/toolchain/python/3.12/notes.txt"),
            ]
        );
        assert!(ing.join("platform/workspace/code-server.deb").exists());
        assert!(ing.join("platform/workspace/linux-x64/cs.deb").exists());
        assert!(ing.join(".keep").exists());
        assert!(
            !ing.join("platform/interactive").exists(),
            "empty dirs go too"
        );
        assert!(!ing.join("toolchain").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // sha256("hello")
    const HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    #[test]
    fn matching_checksum_keeps_the_file() {
        let path = scratch_file("ok", b"hello");
        verify_sha256(&path, HELLO).unwrap();
        assert!(path.exists());
    }

    fn ingredient(sha256: &str) -> IngredientFile {
        serde_yaml::from_str(&format!("url: 'https://example.com/f'\nsha256: {sha256}\n")).unwrap()
    }

    #[test]
    fn only_matching_files_count_as_cached() {
        let path = scratch_file("cache", b"hello");
        assert!(is_cached(&ingredient(HELLO), &path));
        let other = "0".repeat(64);
        assert!(!is_cached(&ingredient(&other), &path), "stale: refetch");
        assert!(!path.exists(), "a stale file is removed");
        assert!(!is_cached(&ingredient(HELLO), &path), "missing: fetch");
    }

    #[test]
    fn mismatched_checksum_deletes_the_file() {
        let path = scratch_file("bad", b"tampered");
        let err = verify_sha256(&path, HELLO).unwrap_err();
        assert!(
            err.contains("checksum mismatch") && err.contains(HELLO),
            "{err}"
        );
        assert!(!path.exists());
    }
}
