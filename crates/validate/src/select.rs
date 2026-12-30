//! Which examples a run covers: those named, those a git range changed, or all.

use std::path::{Path, PathBuf};
use std::process::Command;

/// What to validate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// Every example under the root.
    All,
    /// The examples changed since a ref of the examples repo (`REF...HEAD`).
    Since(String),
    /// These paths, each an example.
    Paths(Vec<PathBuf>),
}

/// An example: a directory holding `assignment.yml`, or a `*.yaml` file that
/// sets up an environment only.
pub fn is_example(path: &Path) -> bool {
    if path.is_dir() {
        path.join("assignment.yml").is_file()
    } else {
        path.is_file() && path.extension().is_some_and(|e| e == "yaml")
    }
}

/// The examples `selection` names under `root`, sorted, or why it can't say.
pub fn select(root: &Path, selection: &Selection) -> Result<Vec<PathBuf>, String> {
    match selection {
        Selection::All => all(root),
        Selection::Since(git_ref) => {
            let paths = changed_paths(root, git_ref)?;
            match changed(&paths) {
                Changed::All => all(root),
                Changed::Names(names) => Ok(names
                    .iter()
                    .map(|n| root.join(n))
                    .filter(|p| is_example(p))
                    .collect()),
            }
        }
        Selection::Paths(paths) => paths
            .iter()
            .map(|p| {
                if is_example(p) {
                    Ok(p.clone())
                } else {
                    Err(format!(
                        "{} isn't an example\n --> {}\n\
                         an example is a directory with assignment.yml, or a *.yaml file\n\
                         help: name an example's directory, e.g. examples/linked-list-python",
                        p.display(),
                        p.display()
                    ))
                }
            })
            .collect(),
    }
}

/// Every example directly under `root`, sorted.
pub fn all(root: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(root).map_err(|e| {
        format!(
            "can't read the examples\n --> {}\n{e}\nhelp: run `cargo xtask examples` to fetch them",
            root.display()
        )
    })?;
    let mut out: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| !is_hidden(p) && is_example(p))
        .collect();
    out.sort();
    Ok(out)
}

fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with('.'))
}

/// What a set of changed paths calls for.
#[derive(Debug, PartialEq, Eq)]
pub enum Changed {
    /// The checks themselves changed: everything.
    All,
    /// The first path segments changed, sorted and without repeats; deleted
    /// ones are dropped when they're looked up.
    Names(Vec<String>),
}

/// The examples that `paths` (relative to the examples root) touch: each
/// path's first segment, or all of them for a change under `.github/`.
pub fn changed(paths: &[String]) -> Changed {
    let mut names: Vec<String> = Vec::new();
    for path in paths {
        let first = path.split('/').next().unwrap_or_default();
        if first == ".github" {
            return Changed::All;
        }
        if !first.is_empty() && !first.starts_with('.') && !names.iter().any(|n| n == first) {
            names.push(first.to_owned());
        }
    }
    names.sort();
    Changed::Names(names)
}

/// The paths changed on this side since `git_ref` and HEAD diverged, as git
/// sees them in the examples repo at `root`.
fn changed_paths(root: &Path, git_ref: &str) -> Result<Vec<String>, String> {
    let range = format!("{git_ref}...HEAD");
    let out = Command::new("git")
        .args(["diff", "--name-only", &range])
        .current_dir(root)
        .output()
        .map_err(|e| format!("couldn't run git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "can't list what changed since {git_ref}\n --> {}\n{}\n\
             help: `--since` takes a ref of the examples repo (e.g. origin/main); \
             fetch it first, with its history",
            root.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_owned)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("pedagog-validate-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn s(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|p| (*p).to_owned()).collect()
    }

    #[test]
    fn changes_name_their_first_segment_once() {
        assert_eq!(
            changed(&s(&[
                "hspt22-dog/tests/io/judge.in",
                "pointers.yaml",
                "hspt22-dog/README.md",
                "README.md",
                ".gitignore",
            ])),
            Changed::Names(s(&["README.md", "hspt22-dog", "pointers.yaml"]))
        );
        assert_eq!(changed(&[]), Changed::Names(Vec::new()));
    }

    #[test]
    fn a_change_to_the_checks_means_every_example() {
        assert_eq!(
            changed(&s(&["hspt22-dog/README.md", ".github/workflows/check.yml"])),
            Changed::All
        );
    }

    #[test]
    fn examples_are_assignment_directories_and_yaml_files() {
        let root = scratch("examples");
        std::fs::create_dir_all(root.join("a/starter")).unwrap();
        std::fs::write(root.join("a/assignment.yml"), "").unwrap();
        std::fs::create_dir_all(root.join("not-one")).unwrap();
        std::fs::create_dir_all(root.join(".github")).unwrap();
        std::fs::write(root.join("env.yaml"), "").unwrap();
        std::fs::write(root.join("README.md"), "").unwrap();
        assert_eq!(all(&root).unwrap(), [root.join("a"), root.join("env.yaml")]);
        assert_eq!(
            select(&root, &Selection::Paths(vec![root.join("a")])).unwrap(),
            [root.join("a")]
        );
        let refused = select(&root, &Selection::Paths(vec![root.join("not-one")])).unwrap_err();
        assert!(
            refused.starts_with(&format!(
                "{} isn't an example\n --> ",
                root.join("not-one").display()
            )),
            "{refused}"
        );
        assert!(refused.contains("\nhelp: "), "{refused}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn since_diffs_inside_the_examples_repo() {
        let root = scratch("since");
        let git = |args: &[&str]| {
            let ok = Command::new("git")
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(&root)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        for name in ["a", "b"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
            std::fs::write(root.join(name).join("assignment.yml"), "").unwrap();
        }
        std::fs::write(root.join("gone.yaml"), "").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "one"]);
        git(&["checkout", "-q", "-b", "pr"]);
        std::fs::write(root.join("b/assignment.yml"), "x").unwrap();
        std::fs::remove_file(root.join("gone.yaml")).unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "two"]);
        // A deleted example is skipped; an unchanged one isn't selected.
        assert_eq!(
            select(&root, &Selection::Since("main".into())).unwrap(),
            [root.join("b")]
        );
        let unknown = select(&root, &Selection::Since("origin/nope".into())).unwrap_err();
        assert!(
            unknown.starts_with("can't list what changed since origin/nope\n --> "),
            "{unknown}"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
