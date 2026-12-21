//! `cargo xtask flakes [--runs N]`: how often each e2e check failed in the
//! last N runs of the e2e workflow, worst first, from their logs (through
//! `gh`, cached under `target/flakes`).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

use pedagog_e2e::{Result, ok, root};

/// One check's line in a run's log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Line {
    pub check: String,
    pub passed: bool,
    pub message: String,
}

/// A check's record over the runs read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Record {
    pub runs: u32,
    pub failures: u32,
    /// The newest failure: the run's id and what the check said.
    pub latest: Option<(u64, String)>,
}

pub(crate) fn flakes(runs: u32) -> Result<()> {
    let listed = ok(Command::new("gh")
        .args([
            "run",
            "list",
            "--workflow",
            "e2e.yml",
            "--limit",
            &runs.to_string(),
            "--json",
            "databaseId,attempt,conclusion,status",
        ])
        .current_dir(root()))?;
    let listed: serde_json::Value =
        serde_json::from_str(&listed).map_err(|e| format!("gh run list: {e}"))?;
    // Newest first, as gh lists them; each attempt of a re-run counts.
    let mut logs = Vec::new();
    let (mut read, mut unread) = (0, 0);
    for run in listed.as_array().into_iter().flatten() {
        let done = run["status"] == "completed";
        let tested = matches!(run["conclusion"].as_str(), Some("success" | "failure"));
        let (Some(id), true, true) = (run["databaseId"].as_u64(), done, tested) else {
            continue;
        };
        let attempts = run["attempt"].as_u64().unwrap_or(1);
        for attempt in (1..=attempts).rev() {
            match log(id, attempt) {
                Ok(text) => {
                    read += 1;
                    logs.push((id, parse(&text)));
                }
                Err(why) => {
                    unread += 1;
                    eprintln!("warning: run {id} attempt {attempt}: {why}");
                }
            }
        }
    }
    let records = tally(&logs);
    println!(
        "{read} run attempt(s) read of the last {runs} e2e runs{}",
        if unread > 0 {
            format!(" ({unread} couldn't be read)")
        } else {
            String::new()
        }
    );
    print!("{}", table(&records));
    Ok(())
}

/// A run attempt's whole log, from `target/flakes` or else from `gh` (kept
/// there: a completed run's log doesn't change).
fn log(id: u64, attempt: u64) -> Result<String> {
    let dir = root().join("target/flakes");
    let path: PathBuf = dir.join(format!("{id}-{attempt}.log"));
    if let Ok(text) = std::fs::read_to_string(&path) {
        return Ok(text);
    }
    let text = ok(Command::new("gh")
        .args([
            "run",
            "view",
            &id.to_string(),
            "--attempt",
            &attempt.to_string(),
            "--log",
        ])
        .current_dir(root()))?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::write(&path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(text)
}

/// The `PASS`/`FAIL` lines of a log, each check once (its last line wins).
/// `gh run view --log` puts the job, the step and a timestamp before each.
pub(crate) fn parse(log: &str) -> Vec<Line> {
    let mut seen: BTreeMap<String, Line> = BTreeMap::new();
    for raw in log.lines() {
        let text = raw.rsplit('\t').next().unwrap_or(raw);
        let text = match text.split_once(' ') {
            Some((stamp, rest)) if stamp.contains('T') && stamp.ends_with('Z') => rest,
            _ => text,
        };
        let (passed, rest) = if let Some(r) = text.strip_prefix("PASS  ") {
            (true, r)
        } else if let Some(r) = text.strip_prefix("FAIL  ") {
            (false, r)
        } else {
            continue;
        };
        let (check, message) = rest.split_once(": ").unwrap_or((rest, ""));
        // "web_login (34s)": the name without its time.
        let check = check.split(" (").next().unwrap_or(check).trim();
        if check.is_empty() || check.contains(char::is_whitespace) {
            continue;
        }
        seen.insert(
            check.to_owned(),
            Line {
                check: check.to_owned(),
                passed,
                message: message.trim().to_owned(),
            },
        );
    }
    seen.into_values().collect()
}

/// Each check's record; `logs` is newest first.
pub(crate) fn tally(logs: &[(u64, Vec<Line>)]) -> BTreeMap<String, Record> {
    let mut records: BTreeMap<String, Record> = BTreeMap::new();
    for (id, lines) in logs {
        for line in lines {
            let r = records.entry(line.check.clone()).or_default();
            r.runs += 1;
            if !line.passed {
                r.failures += 1;
                if r.latest.is_none() {
                    r.latest = Some((*id, line.message.clone()));
                }
            }
        }
    }
    records
}

/// The records worst first: by failure rate, then failures, then name.
pub(crate) fn table(records: &BTreeMap<String, Record>) -> String {
    let mut rows: Vec<(&String, &Record)> = records.iter().collect();
    rows.sort_by(|(an, a), (bn, b)| {
        let rate = |r: &Record| u64::from(r.failures) * 10_000 / u64::from(r.runs.max(1));
        rate(b)
            .cmp(&rate(a))
            .then(b.failures.cmp(&a.failures))
            .then(an.cmp(bn))
    });
    let width = rows.iter().map(|(n, _)| n.len()).max().unwrap_or(5).max(5);
    let mut out = format!("{:<width$}  runs  fails  rate  latest failure\n", "check");
    for (name, r) in rows {
        let rate = f64::from(r.failures) * 100.0 / f64::from(r.runs.max(1));
        let latest = r.latest.as_ref().map_or(String::new(), |(id, m)| {
            let m: String = m.chars().take(100).collect();
            format!("run {id}: {m}")
        });
        out.push_str(&format!(
            "{name:<width$}  {:>4}  {:>5}  {rate:>3.0}%  {latest}\n",
            r.runs, r.failures
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "kind\tRun cargo xtask e2e\t2026-12-21T02:41:12.1Z PASS  personas: admin, instructor logged in
kind\tRun cargo xtask e2e\t2026-12-21T02:43:36.2641496Z FAIL  web_login (34s): the course e2e-1 isn't on Home
kind\tRun cargo xtask e2e\t2026-12-21T02:43:37.0Z SKIP  web_members: a check it builds on didn't pass
kind\tRun cargo xtask e2e\t2026-12-21T02:44:00.0Z PASS  egress_deny (6s): egress: Garage reachable, internet blocked
kind\tRun cargo xtask e2e\t2026-12-21T02:44:01.0Z FAIL  setup: couldn't reach the api
kind\tRun cargo xtask e2e\t2026-12-21T02:44:02.0Z 2 check(s) failed";

    fn line(check: &str, passed: bool, message: &str) -> Line {
        Line {
            check: check.into(),
            passed,
            message: message.into(),
        }
    }

    #[test]
    fn a_log_gives_each_checks_outcome_and_message() {
        assert_eq!(
            parse(LOG),
            [
                line(
                    "egress_deny",
                    true,
                    "egress: Garage reachable, internet blocked"
                ),
                line("personas", true, "admin, instructor logged in"),
                line("setup", false, "couldn't reach the api"),
                line("web_login", false, "the course e2e-1 isn't on Home"),
            ]
        );
    }

    #[test]
    fn lines_without_gh_prefixes_parse_too() {
        assert_eq!(
            parse("FAIL  web_live (6s): couldn't reach chromedriver\nPASS  roles (0s): ok"),
            [
                line("roles", true, "ok"),
                line("web_live", false, "couldn't reach chromedriver"),
            ]
        );
    }

    #[test]
    fn a_multi_line_failure_keeps_its_first_line() {
        let log = "FAIL  activation (0s): activation: name  email\n      e2e-good  #2\nother text";
        assert_eq!(
            parse(log),
            [line("activation", false, "activation: name  email")]
        );
    }

    #[test]
    fn records_count_runs_and_keep_the_newest_failure() {
        let logs = [
            (3, vec![line("a", true, "")]),
            (2, vec![line("a", false, "newer"), line("b", true, "")]),
            (1, vec![line("a", false, "older")]),
        ];
        let r = tally(&logs);
        assert_eq!(
            r["a"],
            Record {
                runs: 3,
                failures: 2,
                latest: Some((2, "newer".into()))
            }
        );
        assert_eq!(r["b"].failures, 0);
    }

    #[test]
    fn the_worst_comes_first() {
        let logs = [
            (2, vec![line("rare", false, "x"), line("often", false, "y")]),
            (1, vec![line("rare", true, ""), line("often", false, "z")]),
        ];
        let t = table(&tally(&logs));
        let names: Vec<&str> = t
            .lines()
            .skip(1)
            .filter_map(|l| l.split_whitespace().next())
            .collect();
        assert_eq!(names, ["often", "rare"]);
        assert!(t.contains("run 2: y"), "{t}");
    }
}
