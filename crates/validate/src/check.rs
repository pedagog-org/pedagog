//! The checks `hammer upload` runs before it sends anything, shared with the
//! local validation: the file parses, its folders are there, every target
//! resolves, and its packages are known.

use std::path::{Path, PathBuf};

use pedagog_core::recipe::assignment::AssignmentYaml;
use pedagog_core::recipe::primitives::Target;
use pedagog_core::recipe::render::AssignmentFiles;
use pedagog_core::recipe::resolve::{
    ResolveError, packages_report, packages_warning, resolve, resolve_packages,
};
use pedagog_core::recipe::store::RecipeStore;

/// An example that passed the checks.
#[derive(Debug)]
pub struct Checked {
    /// The example: its directory, or its environment-only `*.yaml`.
    pub path: PathBuf,
    /// Its `assignment.yml` (or the `*.yaml` itself).
    pub file: PathBuf,
    pub assignment: AssignmentYaml,
    /// Its starter, tests and solution; `None` for an environment-only file.
    pub files: Option<AssignmentFiles>,
    pub warnings: Vec<String>,
}

impl Checked {
    /// The example's name: its directory's, or its file's.
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// Whether a validation runs: tests and a reference solution are both there.
    pub fn validates(&self) -> bool {
        self.files
            .as_ref()
            .is_some_and(|f| f.tests.is_some() && f.solution.is_some())
            && self.assignment.testing.is_some()
    }
}

/// Runs the upload checks on the example at `path`: every problem, in the
/// friendly form, or what passed with its warnings.
pub fn check(path: &Path, store: &RecipeStore) -> Result<Checked, String> {
    let (file, dir) = if path.is_dir() {
        (path.join("assignment.yml"), Some(path))
    } else {
        (path.to_path_buf(), None)
    };
    let src = std::fs::read_to_string(&file).map_err(|e| {
        format!(
            "can't read {}\n --> {}\n{e}",
            file.display(),
            file.display()
        )
    })?;
    let assignment =
        AssignmentYaml::parse(&src).map_err(|e| e.render(&file.display().to_string()))?;
    let files = match dir {
        Some(dir) => {
            let files = AssignmentFiles::detect(&assignment.files, |d| dir.join(d).is_dir())
                .map_err(|e| format!("{e}\n --> {}", file.display()))?;
            let renamed = assignment.renamed().into_iter();
            if let Some(problem) = renamed.chain(files.problems(&assignment)).next() {
                return Err(format!("{problem}\n --> {}", file.display()));
            }
            Some(files)
        }
        None => None,
    };
    let mut warnings = every_target(&assignment, store).map_err(|e| {
        let mut message = format!("{e}\n --> {}", file.display());
        if let Some(help) = e.help() {
            message.push_str(&format!("\nhelp: {help}"));
        }
        message
    })?;
    warnings.extend(packages(&assignment, store)?);
    Ok(Checked {
        path: path.to_path_buf(),
        file,
        assignment,
        files,
        warnings,
    })
}

/// Where an upload builds isn't known here, so it must resolve for some
/// target; a target a recipe has no file for is a warning (one line each).
pub fn every_target(
    assignment: &AssignmentYaml,
    store: &RecipeStore,
) -> Result<Vec<String>, Box<ResolveError>> {
    let mut missing = Vec::new();
    for target in Target::ALL {
        match resolve(assignment, store, target) {
            Ok(_) => {}
            Err(e @ ResolveError::MissingTarget { .. }) => missing.push((target, e)),
            Err(e) => return Err(Box::new(e)),
        }
    }
    if missing.len() == Target::ALL.len() {
        return Err(Box::new(missing.remove(0).1));
    }
    Ok(missing
        .iter()
        .map(|(target, e)| format!("it can't build on {target}: {e}"))
        .collect())
}

/// The assignment's packages checked against the recipes: every problem with
/// its help, or the warning for a valid list.
pub fn packages(
    assignment: &AssignmentYaml,
    store: &RecipeStore,
) -> Result<Option<String>, String> {
    let packages = resolve_packages(assignment, store).map_err(|errs| packages_report(&errs))?;
    Ok(packages_warning(&packages))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipes() -> Option<RecipeStore> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../recipes");
        dir.join("os")
            .exists()
            .then(|| RecipeStore::load(&[dir]).unwrap())
    }

    fn scratch(name: &str, yml: &str, dirs: &[&str]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pedagog-check-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in dirs {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("assignment.yml"), yml).unwrap();
        dir
    }

    const PYTHON: &str = "id: t\nname: T\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: upload\n  toolchains:\n    - python:3.12\ntesting:\n  framework: pytest:3\n";

    #[test]
    fn an_example_with_tests_and_a_solution_validates() {
        let Some(store) = recipes() else { return };
        let dir = scratch("ok", PYTHON, &["tests", "solution"]);
        let checked = check(&dir, &store).unwrap();
        assert!(checked.validates());
        assert_eq!(checked.file, dir.join("assignment.yml"));
        let no_solution = scratch("nosol", PYTHON, &["tests"]);
        assert!(!check(&no_solution, &store).unwrap().validates());
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&no_solution).unwrap();
    }

    #[test]
    fn problems_name_the_file() {
        let Some(store) = recipes() else { return };
        let dir = scratch(
            "bad",
            "id: t\nname: T\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: upload\n  toolchains:\n    - nope:1\n",
            &[],
        );
        let err = check(&dir, &store).unwrap_err();
        assert!(
            err.contains(&format!("\n --> {}", dir.join("assignment.yml").display())),
            "{err}"
        );
        let unparsed = scratch("unparsed", "id: [\n", &[]);
        let err = check(&unparsed, &store).unwrap_err();
        assert!(err.contains("assignment.yml:"), "{err}");
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&unparsed).unwrap();
    }
}
