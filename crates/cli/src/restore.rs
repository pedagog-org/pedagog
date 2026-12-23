//! `pedagog restore`: list the copies the student can restore; with
//! `--attempt N`, `--submission N` or `--undo`, restore one. The daemon
//! keeps the workspace as it is in `~/history/undo` and says what to copy
//! and remove; this process (the student's) does it, so the files stay
//! theirs. A restore that would overwrite or remove the student's files asks
//! first, unless `--yes`.

use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

use pedagog_core::api::{
    LocalRestorable, LocalSnapshot, RestorePlan, RestoreRequest, SnapshotKind,
};

use crate::ask::{Ctx, Io, SLOW, get, post, read};
use crate::say;

fn usage(io: &mut Io, what: &str) -> i32 {
    io.fail(
        what,
        &[],
        Some("pedagog restore [--attempt N | --submission N | --undo] [--yes]"),
    );
    64
}

/// What to restore, and whether `--yes` was given.
fn request(args: &[String]) -> Result<(Option<RestoreRequest>, bool), String> {
    let yes = args.iter().any(|a| a == "--yes" || a == "-y");
    let args: Vec<String> = args
        .iter()
        .filter(|a| *a != "--yes" && *a != "-y")
        .cloned()
        .collect();
    what(&args).map(|r| (r, yes))
}

fn what(args: &[String]) -> Result<Option<RestoreRequest>, String> {
    let number = |flag: &str, n: Option<&String>| {
        let n = n.ok_or_else(|| format!("{flag} needs a number"))?;
        n.trim_start_matches('#')
            .parse::<i64>()
            .map_err(|_| format!("{flag} needs a number, not {n:?}"))
    };
    match args {
        [] => Ok(None),
        [flag, rest @ ..] if rest.len() <= 1 => match flag.as_str() {
            "--undo" if rest.is_empty() => Ok(Some(RestoreRequest {
                undo: true,
                ..Default::default()
            })),
            "--attempt" => Ok(Some(RestoreRequest {
                attempt: Some(
                    i32::try_from(number(flag, rest.first())?)
                        .map_err(|_| "--attempt needs an attempt's number".to_owned())?,
                ),
                ..Default::default()
            })),
            "--submission" => Ok(Some(RestoreRequest {
                submission: Some(number(flag, rest.first())?),
                ..Default::default()
            })),
            other => Err(format!("pedagog restore doesn't take {other:?}")),
        },
        _ => Err("restore one thing at a time".into()),
    }
}

pub fn main(ctx: &Ctx, io: &mut Io, args: &[String]) -> i32 {
    let (req, yes) = match request(args) {
        Ok(r) => r,
        Err(what) => return usage(io, &what),
    };
    let Some(req) = req else {
        return match read!(get(ctx, "/v1/restore"), LocalRestorable) {
            Ok(r) => {
                for line in listed(&r) {
                    io.say(line);
                }
                0
            }
            Err(r) => r.fail(io, &|_| None),
        };
    };
    let what = if req.undo {
        "your files as they were before the last restore".to_owned()
    } else if let Some(n) = req.attempt {
        format!("attempt {n}'s final files")
    } else {
        format!(
            "submission {}'s workspace",
            req.submission.unwrap_or_default()
        )
    };
    if !yes {
        let preview = RestoreRequest {
            preview: true,
            ..req.clone()
        };
        let plan = match plan_of(ctx, io, &preview) {
            Ok(p) => p,
            Err(status) => return status,
        };
        let lost = at_risk(&plan);
        if !lost.is_empty() {
            let said = risk_said(&what, &lost);
            if !io.interactive {
                return io.fail(
                    "pedagog restore needs you to confirm",
                    &[said],
                    Some("run it in a terminal to be asked, or add --yes"),
                );
            }
            io.say(said);
            io.say(if req.undo {
                "Only the last restore can be undone, so this can't be."
            } else {
                "They're kept in ~/history/undo first: `pedagog restore --undo` puts them back."
            });
            if !io.confirm(&format!("Restore {what}?")) {
                io.say("Nothing was restored.");
                return 1;
            }
        }
    }
    let plan = match plan_of(ctx, io, &req) {
        Ok(p) => p,
        Err(status) => return status,
    };
    let problems = apply(&plan);
    if !problems.is_empty() {
        return io.fail(
            &format!("{what} were only partly restored"),
            &problems,
            Some("`pedagog restore --undo` puts your files back as they were"),
        );
    }
    io.say(format!(
        "Restored {what}: {} written, {} removed.",
        say::count(plan.write.len(), "file", "files"),
        say::count(plan.remove.len(), "file", "files"),
    ));
    if let Some(undo) = &plan.undo {
        io.say(format!(
            "Your files as they were are in {undo}; `pedagog restore --undo` puts them back."
        ));
    }
    0
}

/// `POST /v1/restore`: the plan, or the exit status once the refusal is said.
fn plan_of(ctx: &Ctx, io: &mut Io, req: &RestoreRequest) -> Result<RestorePlan, i32> {
    let body = serde_json::to_vec(req).unwrap_or_default();
    read!(post(ctx, "/v1/restore", &body, SLOW), RestorePlan).map_err(|r| {
        r.fail(io, &|status| {
            matches!(status, 404 | 410)
                .then(|| "`pedagog restore` lists what you can restore".into())
        })
    })
}

/// The student's files the plan would overwrite or remove, by how: a file
/// it writes that isn't in the workspace yet loses nothing.
fn at_risk(plan: &RestorePlan) -> Vec<(&str, &'static str)> {
    let root = Path::new(&plan.workspace);
    let mut out: Vec<(&str, &'static str)> = plan
        .write
        .iter()
        .filter(|p| inside(root, p).is_some_and(|at| at.symlink_metadata().is_ok()))
        .map(|p| (p.as_str(), "overwrite"))
        .chain(plan.remove.iter().map(|p| (p.as_str(), "remove")))
        .collect();
    out.sort_unstable();
    out
}

const NAMED: usize = 5;

/// "Restoring … would overwrite 2 of your files and remove 1: a.py, …".
fn risk_said(what: &str, lost: &[(&str, &str)]) -> String {
    let hows: Vec<String> = ["overwrite", "remove"]
        .into_iter()
        .map(|how| (how, lost.iter().filter(|l| l.1 == how).count()))
        .filter(|(_, k)| *k > 0)
        .map(|(how, k)| format!("{how} {k}"))
        .collect();
    let names: Vec<&str> = lost.iter().take(NAMED).map(|l| l.0).collect();
    let more = match lost.len().saturating_sub(NAMED) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    format!(
        "Restoring {what} would {} of your files: {}{more}.",
        hows.join(" and "),
        names.join(", "),
    )
}

fn name(s: &LocalSnapshot) -> (String, String) {
    let i = &s.info;
    match (i.kind, i.submission) {
        (SnapshotKind::Final, _) => (
            format!("attempt {}, its final files", i.attempt),
            format!("pedagog restore --attempt {}", i.attempt),
        ),
        (_, Some(n)) => (
            format!("attempt {}, submission {n}", i.attempt),
            format!("pedagog restore --submission {n}"),
        ),
        _ => (format!("attempt {}", i.attempt), String::new()),
    }
}

fn listed(r: &LocalRestorable) -> Vec<String> {
    if r.snapshots.is_empty() {
        return vec![
            "Nothing to restore yet: each submission keeps a copy of your workspace, and \
             each attempt its final files."
                .to_owned(),
        ];
    }
    let mut out = vec!["What you can restore, newest first:".to_owned()];
    for s in r.snapshots.iter().rev() {
        let (what, how) = name(s);
        let line = match &s.info.deleted_at {
            Some(at) => format!(
                "  {what}  {}  Deleted by an admin on {}",
                say::when(&s.info.created_at),
                say::when(at)
            ),
            None => format!(
                "  {what}  {}  {}  {how}",
                say::when(&s.info.created_at),
                say::count(usize::try_from(s.info.files).unwrap_or(0), "file", "files"),
            ),
        };
        out.push(line);
    }
    out.push("Each is in ~/history too, read-only, to look through or copy from.".to_owned());
    if r.undo.is_some() {
        out.push(
            "`pedagog restore --undo` puts back your files from before the last restore."
                .to_owned(),
        );
    }
    out
}

/// A path the plan names, if it stays inside its folder.
fn inside(root: &Path, path: &str) -> Option<PathBuf> {
    let p = Path::new(path);
    p.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then(|| root.join(p))
}

/// Remove what `plan` removes, then copy what it writes; what went wrong.
fn apply(plan: &RestorePlan) -> Vec<String> {
    let root = Path::new(&plan.workspace);
    let from = Path::new(&plan.from);
    let mut problems = Vec::new();
    for path in &plan.remove {
        let Some(at) = inside(root, path) else {
            problems.push(format!("{path}: not inside the workspace"));
            continue;
        };
        match std::fs::remove_file(&at) {
            Ok(()) => remove_empty_parents(root, &at),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => problems.push(format!("{path}: {e}")),
        }
    }
    for path in &plan.write {
        let (Some(src), Some(to)) = (inside(from, path), inside(root, path)) else {
            problems.push(format!("{path}: not inside the workspace"));
            continue;
        };
        if let Err(e) = copy(&src, &to) {
            problems.push(format!("{path}: {e}"));
        }
    }
    problems
}

/// Copy a file out of `~/history` (read-only there) as the student's own:
/// writable, executable if it was.
fn copy(src: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let executable = std::fs::metadata(src)?.permissions().mode() & 0o111 != 0;
    match std::fs::remove_file(to) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::fs::copy(src, to)?;
    let mode = if executable { 0o755 } else { 0o644 };
    std::fs::set_permissions(to, std::fs::Permissions::from_mode(mode))
}

/// Folders a removal left empty go too, up to the workspace.
fn remove_empty_parents(root: &Path, file: &Path) {
    let mut dir = file.parent();
    while let Some(d) = dir {
        if d == root || std::fs::remove_dir(d).is_err() {
            return;
        }
        dir = d.parent();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ask::tests::{Term, fake};

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Temp {
            let dir =
                std::env::temp_dir().join(format!("pedagog-cli-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Temp(dir)
        }

        fn write(&self, path: &str, contents: &str, mode: u32) {
            let at = self.0.join(path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            let _ = std::fs::remove_file(&at);
            std::fs::write(&at, contents).unwrap();
            std::fs::set_permissions(&at, std::fs::Permissions::from_mode(mode)).unwrap();
        }

        fn read(&self, path: &str) -> Option<String> {
            std::fs::read_to_string(self.0.join(path)).ok()
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_restore_writes_and_removes_as_the_daemon_says() {
        let t = Temp::new("restore");
        t.write("history/attempt-1/final/main.py", "v1", 0o444);
        t.write("history/attempt-1/final/run.sh", "#!/bin/sh", 0o555);
        t.write("ws/main.py", "v2", 0o644);
        t.write("ws/scratch/new.py", "new", 0o644);
        t.write("ws/keep.txt", "same", 0o644);
        let plan = serde_json::json!({
            "workspace": t.0.join("ws"),
            "from": t.0.join("history/attempt-1/final"),
            "write": ["main.py", "run.sh"],
            "remove": ["scratch/new.py"],
            "undo": "/home/student/history/undo",
        })
        .to_string();
        let d = fake(Box::new(move |_, _, _| (200, plan.clone())));
        let mut term = Term::new("y\n");
        let args = ["--attempt".to_owned(), "1".to_owned()];
        assert_eq!(main(&d.ctx, &mut term.io(), &args), 0, "{}", term.err());
        assert_eq!(t.read("ws/main.py").as_deref(), Some("v1"));
        assert_eq!(t.read("ws/keep.txt").as_deref(), Some("same"));
        assert!(!t.0.join("ws/scratch").exists(), "its emptied folder too");
        let mode = |p: &str| std::fs::metadata(t.0.join(p)).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            (mode("ws/main.py"), mode("ws/run.sh")),
            (0o644, 0o755),
            "theirs to edit"
        );
        assert_eq!(
            term.out(),
            "Restoring attempt 1's final files would overwrite 1 and remove 1 of your files: \
             main.py, scratch/new.py.\n\
             They're kept in ~/history/undo first: `pedagog restore --undo` puts them back.\n\
             Restore attempt 1's final files? [y/N] \
             Restored attempt 1's final files: 2 files written, 1 file removed.\n\
             Your files as they were are in /home/student/history/undo; \
             `pedagog restore --undo` puts them back.\n"
        );
        let bodies: Vec<String> = d
            .asked
            .lock()
            .unwrap()
            .iter()
            .map(|a| a.2.clone())
            .collect();
        assert_eq!(
            bodies,
            [
                r#"{"snapshot":null,"attempt":1,"submission":null,"undo":false,"preview":true}"#,
                r#"{"snapshot":null,"attempt":1,"submission":null,"undo":false,"preview":false}"#
            ],
            "asked before anything is kept in undo"
        );
    }

    fn plan_over(t: &Temp) -> String {
        serde_json::json!({
            "workspace": t.0.join("ws"),
            "from": t.0.join("history/submit"),
            "write": ["main.py", "new.py"],
            "remove": [],
            "undo": null,
        })
        .to_string()
    }

    #[test]
    fn a_restore_that_would_lose_changes_asks_first() {
        let t = Temp::new("restore-ask");
        t.write("history/submit/main.py", "v1", 0o444);
        t.write("history/submit/new.py", "new", 0o444);
        t.write("ws/main.py", "v2", 0o644);
        let plan = plan_over(&t);
        let d = fake(Box::new(move |_, _, _| (200, plan.clone())));
        let args = ["--submission".to_owned(), "14".to_owned()];

        let mut term = Term::new("n\n");
        assert_eq!(main(&d.ctx, &mut term.io(), &args), 1);
        assert!(
            term.out().ends_with("[y/N] Nothing was restored.\n"),
            "{}",
            term.out()
        );
        assert_eq!(t.read("ws/main.py").as_deref(), Some("v2"), "untouched");
        assert_eq!(d.asked.lock().unwrap().len(), 1, "only the preview");

        let mut term = Term::new("");
        term.interactive = false;
        assert_eq!(main(&d.ctx, &mut term.io(), &args), 1);
        assert_eq!(
            term.err(),
            "error: pedagog restore needs you to confirm\n\
             \x20 Restoring submission 14's workspace would overwrite 1 of your files: main.py.\n\
             help: run it in a terminal to be asked, or add --yes\n"
        );
        assert_eq!(t.read("ws/main.py").as_deref(), Some("v2"));

        let before = d.asked.lock().unwrap().len();
        let mut term = Term::new("");
        term.interactive = false;
        let yes = [args.as_slice(), &["--yes".to_owned()]].concat();
        assert_eq!(main(&d.ctx, &mut term.io(), &yes), 0, "{}", term.err());
        assert_eq!(t.read("ws/main.py").as_deref(), Some("v1"));
        let asked = d.asked.lock().unwrap();
        assert_eq!(asked.len(), before + 1, "no preview with --yes");
        assert!(asked[before].2.ends_with(r#""preview":false}"#));
    }

    #[test]
    fn a_restore_that_only_adds_files_doesnt_ask() {
        let t = Temp::new("restore-adds");
        t.write("history/submit/main.py", "v1", 0o444);
        t.write("history/submit/new.py", "new", 0o444);
        let plan = plan_over(&t);
        let d = fake(Box::new(move |_, _, _| (200, plan.clone())));
        let mut term = Term::new("");
        term.interactive = false;
        let args = ["--submission".to_owned(), "14".to_owned()];
        assert_eq!(main(&d.ctx, &mut term.io(), &args), 0, "{}", term.err());
        assert_eq!(t.read("ws/new.py").as_deref(), Some("new"));
        assert!(!term.out().contains("[y/N]"));
    }

    #[test]
    fn a_long_list_of_lost_files_is_cut_short() {
        let lost: Vec<(&str, &str)> = ["a", "b", "c", "d", "e", "f", "g"]
            .into_iter()
            .map(|p| (p, if p == "g" { "remove" } else { "overwrite" }))
            .collect();
        assert_eq!(
            risk_said("your files as they were before the last restore", &lost),
            "Restoring your files as they were before the last restore would overwrite 6 and \
             remove 1 of your files: a, b, c, d, e and 2 more."
        );
    }

    #[test]
    fn a_plan_that_leaves_the_workspace_is_refused() {
        let t = Temp::new("restore-escape");
        t.write("outside.txt", "mine", 0o644);
        let plan = RestorePlan {
            workspace: t.0.join("ws").display().to_string(),
            from: t.0.join("h").display().to_string(),
            write: vec!["../outside.txt".into()],
            remove: vec!["/etc/passwd".into(), "../outside.txt".into()],
            undo: None,
        };
        let problems = apply(&plan);
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert_eq!(t.read("outside.txt").as_deref(), Some("mine"));
    }

    #[test]
    fn the_list_says_how_to_restore_each_and_which_were_deleted() {
        let listing = serde_json::json!({
            "snapshots": [
                {"id": 1, "kind": "final", "attempt": 1, "current": false, "submission": null,
                 "created_at": "2026-12-19T15:00:00Z", "files": 10, "bytes": 1,
                 "path": "/home/student/history/attempt-1/final"},
                {"id": 2, "kind": "submit", "attempt": 2, "current": true, "submission": 14,
                 "created_at": "2026-12-20T10:42:00Z", "files": 12, "bytes": 1,
                 "deleted_at": "2026-12-21T09:00:00Z", "path": null},
            ],
            "undo": null,
        })
        .to_string();
        let d = fake(Box::new(move |_, _, _| (200, listing.clone())));
        let mut t = Term::new("");
        assert_eq!(main(&d.ctx, &mut t.io(), &[]), 0);
        assert_eq!(
            t.out(),
            "What you can restore, newest first:\n\
             \x20 attempt 2, submission 14  2026-12-20 10:42 UTC  Deleted by an admin on 2026-12-21 09:00 UTC\n\
             \x20 attempt 1, its final files  2026-12-19 15:00 UTC  10 files  pedagog restore --attempt 1\n\
             Each is in ~/history too, read-only, to look through or copy from.\n"
        );
    }

    #[test]
    fn a_deleted_copy_cant_be_restored_and_the_student_is_told_where_to_look() {
        let d = fake(Box::new(|_, _, _| {
            (
                410,
                r#"{"error":"Deleted by an admin on 2026-12-21 09:00 UTC, so its files can't be restored"}"#.into(),
            )
        }));
        let mut t = Term::new("");
        let args = ["--submission".to_owned(), "14".to_owned()];
        assert_eq!(main(&d.ctx, &mut t.io(), &args), 1);
        assert_eq!(
            t.err(),
            "error: Deleted by an admin on 2026-12-21 09:00 UTC, so its files can't be restored\n\
             help: `pedagog restore` lists what you can restore\n"
        );
    }

    #[test]
    fn restore_takes_one_thing_by_number() {
        let ok = |args: &[&str]| {
            request(&args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>()).map(|r| r.0)
        };
        assert!(ok(&["--undo"]).unwrap().unwrap().undo);
        assert_eq!(
            ok(&["--submission", "#14"]).unwrap().unwrap().submission,
            Some(14)
        );
        let args = ["-y".to_owned(), "--attempt".to_owned(), "2".to_owned()];
        let (req, yes) = request(&args).unwrap();
        assert_eq!((req.unwrap().attempt, yes), (Some(2), true));
        assert!(ok(&["--attempt"]).unwrap_err().contains("needs a number"));
        assert!(
            ok(&["--attempt", "two"])
                .unwrap_err()
                .contains("not \"two\"")
        );
        assert!(ok(&["--undo", "1"]).is_err());
        assert!(ok(&["--attempt", "1", "--undo"]).is_err());
    }
}
