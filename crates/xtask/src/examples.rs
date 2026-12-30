//! `cargo xtask examples`: the opt-in examples submodule (`update = none`),
//! which clones, `--recursive` and plain `git submodule update` skip.

use std::path::Path;
use std::process::Command;

use pedagog_e2e::Result;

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
