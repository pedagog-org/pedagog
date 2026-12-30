//! `cargo xtask examples`: the opt-in examples submodule (`update = none`),
//! which clones, `--recursive` and plain `git submodule update` skip.

use std::path::Path;
use std::process::Command;

use pedagog_core::recipe::store::RecipeStore;
use pedagog_e2e::{Result, root};
use pedagog_validate::check::check;
use pedagog_validate::engine::{Engine, Validator, VendFilter};
use pedagog_validate::report::{self, Outcome, Status};
use pedagog_validate::select::{Selection, select};

/// `--checkout` also moves a checkout that a plain `git submodule update` left
/// behind pedagog's pin.
const FETCH: [&str; 6] = [
    "submodule",
    "update",
    "--init",
    "--checkout",
    "-q",
    "examples",
];

/// Checks out the examples at the commit the checkout in `dir` pins.
pub(crate) fn fetch(dir: &Path) -> Result<()> {
    let out = Command::new("git")
        .args(FETCH)
        .current_dir(dir)
        .output()
        .map_err(|e| format!("couldn't run git: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    Err(failure(&dir.join("examples"), &stderr))
}

/// What a failed fetch says: what, where, why (git's own words last) and help.
fn failure(where_: &Path, stderr: &str) -> String {
    let (why, help) = if stderr.contains("No url found for submodule path")
        || stderr.contains("did not match any file(s) known to git")
    {
        (
            "this checkout has no examples submodule (it predates the move to pedagog-org/examples)",
            "check out a newer pedagog, or use the examples in recipes/examples/ that this one has",
        )
    } else if stderr.contains("not our ref")
        || stderr.contains("did not contain")
        || stderr.contains("reference is not a tree")
    {
        (
            "the examples commit pedagog pins isn't on GitHub",
            "push that commit to pedagog-org/examples (merged to main), or point pedagog at one that is",
        )
    } else if stderr.contains("Could not resolve host")
        || stderr.contains("unable to access")
        || stderr.contains("Failed to connect")
    {
        (
            "GitHub can't be reached",
            "check the network and run `cargo xtask examples` again",
        )
    } else {
        (
            "git refused",
            "run `git submodule update --init --checkout examples` to see git's whole message",
        )
    };
    format!(
        "couldn't fetch the examples\n --> {}\n{why}: {}\nhelp: {help}",
        where_.display(),
        stderr.trim()
    )
}

/// `cargo xtask validate`: each selected example checked, built and
/// validated with the pinned recipes, a line each as it finishes, then a
/// summary (also to `$GITHUB_STEP_SUMMARY` in CI). Fails if any did.
pub(crate) fn validate(selection: &Selection) -> Result<()> {
    let root = root();
    let recipes = root.join("recipes");
    let store = RecipeStore::load(std::slice::from_ref(&recipes))
        .map_err(|errs| format!("the recipes in {} didn't load: {errs:?}", recipes.display()))?;
    let selection = match selection {
        Selection::Paths(paths) => Selection::Paths(
            paths
                .iter()
                .map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone()))
                .collect(),
        ),
        other => other.clone(),
    };
    let chosen = select(&root.join("examples"), &selection)?;
    if chosen.is_empty() {
        println!("no examples changed: nothing to validate");
        return Ok(());
    }
    let scratch = root.join("target/validate");
    let mut validator = Validator::new(Engine::from_env(), &store, recipes.clone(), scratch)?;
    let mut vend = |filters: &[VendFilter]| -> Result<()> {
        for f in filters {
            crate::shown(
                crate::here(
                    "cargo",
                    &["run", "-q", "-p", "hammer", "--", "vend", f.flag, &f.value],
                )
                .env("HAMMER_RECIPES", &recipes),
            )?;
        }
        Ok(())
    };
    let mut outcomes: Vec<Outcome> = Vec::new();
    for path in &chosen {
        let outcome = match check(path, &store) {
            Ok(checked) => validator.validate(&checked, &mut vend),
            Err(problem) => Outcome {
                name: path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                status: Status::Failed,
                problems: vec![problem],
                warnings: Vec::new(),
                took: std::time::Duration::ZERO,
            },
        };
        println!("{}", report::line(&outcome));
        outcomes.push(outcome);
    }
    if let Ok(file) = std::env::var("GITHUB_STEP_SUMMARY") {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&file)
            .map_err(|e| format!("{file}: {e}"))?;
        writeln!(f, "{}", report::summary(&outcomes)).map_err(|e| format!("{file}: {e}"))?;
    }
    let bad: Vec<&str> = outcomes
        .iter()
        .filter(|o| o.status.is_bad())
        .map(|o| o.name.as_str())
        .collect();
    println!("\n{} validated, {} failed", outcomes.len(), bad.len());
    if bad.is_empty() {
        Ok(())
    } else {
        Err(format!("{} didn't validate: {}", bad.len(), bad.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fetch_checks_out_the_pinned_commit() {
        assert_eq!(
            FETCH.join(" "),
            "submodule update --init --checkout -q examples"
        );
    }

    #[test]
    fn failures_say_why_and_what_helps() {
        let at = Path::new("/p/examples");
        let say = |stderr: &str| failure(at, stderr);

        let offline = say(
            "fatal: unable to access 'https://github.com/pedagog-org/examples.git/': Could not resolve host: github.com",
        );
        assert!(
            offline.starts_with("couldn't fetch the examples\n --> /p/examples\nGitHub can't be reached: fatal: unable to access"),
            "{offline}"
        );
        assert!(
            offline.ends_with("\nhelp: check the network and run `cargo xtask examples` again")
        );

        let unpushed = say(
            "error: Server does not allow request for unadvertised object abc\nfatal: Fetched in submodule path 'examples', but it did not contain abc.",
        );
        assert!(
            unpushed.contains("\nthe examples commit pedagog pins isn't on GitHub: error: Server")
        );
        assert!(unpushed.contains("\nhelp: push that commit to pedagog-org/examples"));

        let old = say("error: pathspec 'examples' did not match any file(s) known to git");
        assert!(old.contains("\nthis checkout has no examples submodule"));

        let other = say("fatal: something else");
        assert!(other.contains("\ngit refused: fatal: something else\nhelp: run `git submodule update --init --checkout examples`"));
    }
}
