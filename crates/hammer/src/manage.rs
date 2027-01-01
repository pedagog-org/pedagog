//! `hammer users`, `courses`, `members`: managing the platform through the
//! api with the saved session.

use std::time::Duration;

use crate::account;

/// The api, as the logged-in user.
pub struct Api {
    base: String,
    token: String,
    client: reqwest::blocking::Client,
}

impl Api {
    pub fn from_session() -> Result<Self, String> {
        let session = account::load().ok_or("not logged in: run `hammer login`")?;
        Self::new(&session.api, session.token)
    }

    /// The api at `host` (`https://pedagog.example`), with a session's token.
    pub fn new(host: &str, token: String) -> Result<Self, String> {
        Ok(Self {
            base: account::rest(host),
            token,
            client: reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(60))
                .build()
                .map_err(|e| e.to_string())?,
        })
    }

    fn send(&self, req: reqwest::blocking::RequestBuilder) -> Result<serde_json::Value, String> {
        let reply = req
            .bearer_auth(&self.token)
            .send()
            .map_err(|e| format!("cannot reach the api at {}: {e}", self.base))?;
        let status = reply.status();
        let text = reply.text().map_err(|e| e.to_string())?;
        let body = if text.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text))
        };
        if status.is_success() {
            Ok(body)
        } else {
            Err(body
                .get("error")
                .and_then(|e| e.as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("the api answered {status}")))
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    pub fn get(&self, path: &str) -> Result<serde_json::Value, String> {
        self.send(self.client.get(self.url(path)))
    }

    /// A file the api sends: its name (from Content-Disposition) and bytes.
    /// Waits up to an hour, for a class's zip.
    pub fn download(&self, path: &str) -> Result<(String, Vec<u8>), String> {
        let reply = self
            .client
            .get(self.url(path))
            .timeout(Duration::from_secs(3600))
            .bearer_auth(&self.token)
            .send()
            .map_err(|e| format!("cannot reach the api at {}: {e}", self.base))?;
        let status = reply.status();
        if !status.is_success() {
            let text = reply.text().unwrap_or_default();
            return Err(serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| v["error"].as_str().map(str::to_owned))
                .unwrap_or_else(|| format!("the api answered {status}")));
        }
        let name = reply
            .headers()
            .get(reqwest::header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .and_then(file_name)
            .unwrap_or_else(|| "download".to_owned());
        let bytes = reply.bytes().map_err(|e| e.to_string())?.to_vec();
        Ok((name, bytes))
    }

    pub fn post(&self, path: &str, body: &serde_json::Value) -> Result<serde_json::Value, String> {
        self.send(
            self.client
                .post(self.url(path))
                .header("content-type", "application/json")
                .body(body.to_string()),
        )
    }

    pub fn post_text(
        &self,
        path: &str,
        content_type: &str,
        body: String,
    ) -> Result<serde_json::Value, String> {
        self.send(
            self.client
                .post(self.url(path))
                .header("content-type", content_type)
                .body(body),
        )
    }

    pub fn put(&self, path: &str, body: &serde_json::Value) -> Result<serde_json::Value, String> {
        self.send(
            self.client
                .put(self.url(path))
                .header("content-type", "application/json")
                .body(body.to_string()),
        )
    }

    pub fn patch(&self, path: &str, body: &serde_json::Value) -> Result<serde_json::Value, String> {
        self.send(
            self.client
                .patch(self.url(path))
                .header("content-type", "application/json")
                .body(body.to_string()),
        )
    }

    pub fn delete(&self, path: &str) -> Result<serde_json::Value, String> {
        self.send(self.client.delete(self.url(path)))
    }
}

/// `?k=v&...` for the pairs whose value is set, percent-encoded.
/// The file name in `attachment; filename="x.zip"`, without any path.
fn file_name(disposition: &str) -> Option<String> {
    let name = disposition
        .split("filename=")
        .nth(1)?
        .trim()
        .trim_matches('"');
    let name = name.rsplit(['/', '\\']).next()?;
    (!name.is_empty() && name != "." && name != "..").then(|| name.to_owned())
}

pub fn query(pairs: &[(&str, Option<String>)]) -> String {
    let set: Vec<String> = pairs
        .iter()
        .filter_map(|(k, v)| v.as_ref().map(|v| format!("{k}={}", encode(v))))
        .collect();
    if set.is_empty() {
        String::new()
    } else {
        format!("?{}", set.join("&"))
    }
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn str_of(v: &serde_json::Value, key: &str) -> String {
    v[key].as_str().unwrap_or("").to_owned()
}

/// `2026-10-18T21:04:05Z` as `2026-10-18 21:04 UTC`.
fn when(v: &serde_json::Value) -> String {
    match v.as_str() {
        Some(t) if t.len() >= 16 => format!("{} UTC", t[..16].replace('T', " ")),
        Some(t) => t.to_owned(),
        None => "-".to_owned(),
    }
}

/// Just the date of a timestamp.
fn day(v: &serde_json::Value) -> String {
    v.as_str()
        .map(|t| t.chars().take(10).collect())
        .unwrap_or_else(|| "-".to_owned())
}

/// `email (name)`.
fn person(u: &serde_json::Value) -> String {
    let name = str_of(u, "name");
    if name.is_empty() {
        str_of(u, "email")
    } else {
        format!("{} ({name})", str_of(u, "email"))
    }
}

fn or_none(lines: Vec<String>, none: &str) -> Vec<String> {
    if lines.is_empty() {
        vec![none.to_owned()]
    } else {
        lines
    }
}

/// The footer of a paged listing, if there's more than one page.
fn paging(v: &serde_json::Value, what: &str) -> Option<String> {
    let (page, pages) = (v["page"].as_i64()?, v["pages"].as_i64()?);
    (pages > 1).then(|| {
        format!(
            "page {page} of {pages} ({} {what}){}",
            v["total"],
            if page < pages {
                format!("; --page {} for more", page + 1)
            } else {
                String::new()
            }
        )
    })
}

/// `users list`: one line per user, with their role.
pub fn users(v: &serde_json::Value) -> Vec<String> {
    let mut lines: Vec<String> = v["users"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|u| format!("{}: {}", person(u), str_of(u, "role")))
        .collect();
    lines = or_none(lines, "no users");
    lines.extend(paging(v, "users"));
    lines
}

/// What a search in `show` found, when it isn't one: the candidates.
fn matches(v: &serde_json::Value, line: impl Fn(&serde_json::Value) -> String) -> Vec<String> {
    let found = v["matches"].as_array().cloned().unwrap_or_default();
    let mut lines = vec![format!("{} match:", found.len())];
    lines.extend(found.iter().map(|m| format!("  {}", line(m))));
    if v["more"].as_bool() == Some(true) {
        lines.push("  ... and more: narrow the search".to_owned());
    }
    lines
}

/// `users show`.
pub fn user(v: &serde_json::Value) -> Vec<String> {
    if v.get("matches").is_some() {
        return matches(v, |u| format!("{}: {}", person(u), str_of(u, "role")));
    }
    let u = &v["user"];
    let login = match u["last_login_kind"].as_str() {
        Some(kind) => format!("{} ({kind})", when(&u["last_login_at"])),
        None => "never".to_owned(),
    };
    let (web, cli) = (
        u["sessions"]["web"].as_i64().unwrap_or(0),
        u["sessions"]["cli"].as_i64().unwrap_or(0),
    );
    let mut lines = vec![
        person(u),
        format!("role:        {}", str_of(u, "role")),
        format!("since:       {}", day(&u["created_at"])),
        format!("last login:  {login}"),
        format!("sessions:    {} active ({web} web, {cli} cli)", web + cli),
    ];
    let courses: Vec<String> = u["courses"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let dropped = if c["dropped_at"].is_null() {
                String::new()
            } else {
                format!(" (dropped {})", day(&c["dropped_at"]))
            };
            format!("  {}  {}{dropped}", str_of(c, "id"), str_of(c, "role"))
        })
        .collect();
    if courses.is_empty() {
        lines.push("courses:     none".to_owned());
    } else {
        lines.push("courses:".to_owned());
        lines.extend(courses);
    }
    lines
}

/// `users role`.
pub fn role_set(v: &serde_json::Value) -> Vec<String> {
    let u = &v["user"];
    vec![match v["from"].as_str() {
        Some(from) => format!("{}: {from} -> {}", str_of(u, "email"), str_of(u, "role")),
        None => format!(
            "{} is now {} (new user)",
            str_of(u, "email"),
            str_of(u, "role")
        ),
    }]
}

/// `courses list`: yours with your role, or (with --all) every course.
pub fn courses(v: &serde_json::Value) -> Vec<String> {
    let mut lines: Vec<String> = v["courses"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| match c["role"].as_str() {
            Some(role) => format!("{} ({role}): {}", str_of(c, "id"), str_of(c, "name")),
            None => format!("{}: {}", str_of(c, "id"), str_of(c, "name")),
        })
        .collect();
    lines = or_none(lines, "no courses");
    lines.extend(paging(v, "courses"));
    lines
}

/// `courses show`.
pub fn course(c: &serde_json::Value) -> Vec<String> {
    let people = |key: &str| -> Vec<String> {
        c[key]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| format!("  {}", person(u)))
            .collect()
    };
    let mut lines = vec![
        format!("{}: {}", str_of(c, "id"), str_of(c, "name")),
        format!("you: {}", str_of(c, "role")),
        "instructors:".to_owned(),
    ];
    lines.extend(people("instructors"));
    let graders = people("graders");
    if graders.is_empty() {
        lines.push("graders: none".to_owned());
    } else {
        lines.push("graders:".to_owned());
        lines.extend(graders);
    }
    lines.push(format!(
        "students: {} ({} dropped)",
        c["students"], c["dropped"]
    ));
    lines
}

fn member_line(m: &serde_json::Value) -> String {
    let dropped = if m["dropped_at"].is_null() {
        String::new()
    } else {
        format!(" (dropped {})", day(&m["dropped_at"]))
    };
    format!("{}: {}{dropped}", person(m), str_of(m, "role"))
}

/// `members list`.
pub fn members(list: &serde_json::Value) -> Vec<String> {
    or_none(
        list.as_array()
            .into_iter()
            .flatten()
            .map(member_line)
            .collect(),
        "no members",
    )
}

/// `members show`.
pub fn member(v: &serde_json::Value) -> Vec<String> {
    if v.get("matches").is_some() {
        return matches(v, member_line);
    }
    let m = &v["member"];
    let by = match m["added_by"].as_str() {
        Some(by) => format!(", by {by}"),
        None => String::new(),
    };
    vec![
        person(m),
        format!("role:    {}", str_of(m, "role")),
        format!(
            "joined:  {} ({}{by})",
            day(&m["joined_at"]),
            str_of(m, "source")
        ),
        format!("dropped: {}", day(&m["dropped_at"])),
    ]
}

/// `members add`, for one email.
pub fn added(v: &serde_json::Value) -> String {
    let (email, role) = (str_of(v, "email"), str_of(v, "role"));
    match v["change"].as_str() {
        Some("added") => format!("added {email} as {role}"),
        Some("restored") => format!("restored {email} as {role}"),
        Some("changed") => format!("{email}: {} -> {role}", str_of(v, "from")),
        _ => format!("{email} is already {role}"),
    }
}

fn build_line(b: &serde_json::Value) -> String {
    format!(
        "build {}: {}/{}{}{}",
        b["id"],
        str_of(b, "build_status"),
        str_of(b, "validation_status"),
        if b["finished"].as_bool() == Some(false) {
            " (in progress)"
        } else {
            ""
        },
        if b["current"].as_bool() == Some(true) {
            " (current)"
        } else {
            ""
        }
    )
}

/// `assignments list`.
pub fn assignments(list: &serde_json::Value) -> Vec<String> {
    or_none(
        list.as_array()
            .into_iter()
            .flatten()
            .map(|a| {
                let line = format!("{}: {}", str_of(a, "slug"), str_of(a, "name"));
                match a.get("latest_build") {
                    Some(b) if !b.is_null() => format!("{line}  [{}]", build_line(b)),
                    Some(_) => format!("{line}  [no builds]"),
                    None => line,
                }
            })
            .collect(),
        "no assignments",
    )
}

/// `assignments show`.
pub fn assignment(a: &serde_json::Value) -> Vec<String> {
    let mut lines = vec![format!(
        "{}/{}: {}",
        str_of(a, "course"),
        str_of(a, "slug"),
        str_of(a, "name")
    )];
    let builds: Vec<String> = a["builds"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|b| format!("  {}", build_line(b)))
        .collect();
    lines.extend(or_none(builds, "  no builds"));
    lines
}

/// `submissions`: latest first, with when each counts and how it stands.
pub fn submissions(list: &serde_json::Value) -> Vec<String> {
    or_none(
        list.as_array()
            .into_iter()
            .flatten()
            .map(|s| {
                let mut line = format!(
                    "#{}  {}  {}",
                    s["id"],
                    when(&s["counted_at"]),
                    match s["late"].as_str() {
                        Some(late) => format!("late by {late}"),
                        None if s["staff"].as_bool() == Some(true) => "staff".to_owned(),
                        None => "on time".to_owned(),
                    }
                );
                if let Some(status) = s["status"].as_str() {
                    line.push_str(&format!("  {status}"));
                }
                if let (Some(score), Some(total)) = (s["score"].as_f64(), s["total"].as_f64()) {
                    line.push_str(&format!(" {score}/{total}"));
                }
                if let Some(by) = s["submitted_by"].as_str() {
                    line.push_str(&format!("  submitted by {by}"));
                }
                if s["counts"].as_bool() == Some(true) {
                    line.push_str(if s["activated_by"].is_null() {
                        " <- counts"
                    } else {
                        " <- counts (activated)"
                    });
                }
                // As shown: a fraction of a second apart is the same time.
                if s["created_at"].is_string() && when(&s["created_at"]) != when(&s["counted_at"]) {
                    line.push_str(&format!(" (arrived {})", when(&s["created_at"])));
                }
                line
            })
            .collect(),
        "no submissions",
    )
}

/// `policy show|set|clear`: each date and limit, where it comes from, the
/// status, and (for staff) whose time limit won't fit their window.
pub fn policy(v: &serde_json::Value) -> Vec<String> {
    let limits = v["limits"].as_array().cloned().unwrap_or_default();
    let label = |key: &str| format!("{}:", key.replace('_', " "));
    let width = limits
        .iter()
        .map(|s| label(&str_of(s, "key")).len() + 1)
        .chain([10])
        .max()
        .unwrap_or(10);
    let field = |label: &str, key: &str| {
        let f = &v[key];
        match f["value"].as_str() {
            Some(value) => format!("{label:<width$}{value}  ({})", str_of(f, "from")),
            None => format!("{label:<width$}-"),
        }
    };
    let mut lines = vec![
        field("open:", "open"),
        field("due:", "due"),
        field("late due:", "late_due"),
        format!("{:<width$}{}", "status:", str_of(v, "status")),
    ];
    for s in &limits {
        let from = match str_of(s, "from").as_str() {
            "course" => format!("course; file {}", str_of(s, "file")),
            other => other.to_owned(),
        };
        lines.push(format!(
            "{:<width$}{}  ({from})",
            label(&str_of(s, "key")),
            str_of(s, "value")
        ));
    }
    if let Some(r) = v["resources"].as_str() {
        lines.push(format!("{:<width$}{r}  (file)", "resources:"));
    }
    let fit = v["fit"].as_array().cloned().unwrap_or_default();
    if !fit.is_empty() {
        let n = fit.len();
        lines.push(format!(
            "! {n} {} can't finish within their window:",
            if n == 1 { "student" } else { "students" }
        ));
        lines.extend(fit.iter().map(|f| format!("  {}", misfit(f))));
    }
    lines
}

/// Someone whose time limit won't fit their window, in a line.
fn misfit(f: &serde_json::Value) -> String {
    format!(
        "{}: a {} limit in a {} window",
        str_of(f, "email"),
        str_of(f, "limit"),
        str_of(f, "window")
    )
}

/// A number as people write it: `2`, `2.5`.
fn num(v: &serde_json::Value) -> String {
    match v.as_f64() {
        Some(x) => format!("{x}"),
        None => "?".to_owned(),
    }
}

/// `2/3`, with a star where it's what the student sees now.
fn stage_cell(st: &serde_json::Value) -> String {
    format!(
        "{}/{}{}",
        num(&st["score"]),
        num(&st["total"]),
        if st["student_sees"].as_bool() == Some(true) {
            "*"
        } else {
            ""
        }
    )
}

/// Rows of cells as aligned columns.
fn table(rows: &[Vec<String>]) -> Vec<String> {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..width)
        .map(|i| {
            rows.iter()
                .filter_map(|r| r.get(i))
                .map(|c| c.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    rows.iter()
        .map(|r| {
            r.iter()
                .enumerate()
                .map(|(i, c)| format!("{c:<w$}", w = widths[i]))
                .collect::<Vec<_>>()
                .join("  ")
                .trim_end()
                .to_owned()
        })
        .collect()
}

const STAGES: [&str; 4] = ["visible", "after deadline", "after release", "hidden"];

/// Students' own policies, one per line: who, the dates and limits set, the
/// note, and marks when a deadline is now earlier than the course's or their
/// time limit won't fit their window.
/// A policy save's `warnings`, each as its message and its help (after
/// `help: `), for miette.
pub fn saved_warnings(v: &serde_json::Value) -> Vec<(String, String)> {
    v["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| w.as_str())
        .map(split_help)
        .collect()
}

/// A warning's message and its help (after `\n  help: `, else empty).
pub fn split_help(w: &str) -> (String, String) {
    match w.split_once("\n  help: ") {
        Some((message, help)) => (message.to_owned(), help.to_owned()),
        None => (w.to_owned(), String::new()),
    }
}

pub fn student_policies(list: &serde_json::Value) -> Vec<String> {
    let rows = list.as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        return vec!["no students have their own policy".to_owned()];
    }
    rows.iter()
        .map(|d| {
            let limits = d["limits"].as_object().cloned().unwrap_or_default();
            let parts: Vec<String> = ["open", "due", "late_due"]
                .into_iter()
                .filter_map(|f| d[f].as_str().map(|v| format!("{f} {v}")))
                .chain(
                    limits
                        .iter()
                        .filter_map(|(k, v)| v.as_str().map(|v| format!("{k} {v}"))),
                )
                .collect();
            let note = d["note"]
                .as_str()
                .filter(|n| !n.is_empty())
                .map(|n| format!(" ({n})"))
                .unwrap_or_default();
            let mut warn = String::new();
            if d["earlier"] == true {
                warn.push_str("  ! earlier than the course's");
            }
            if d["fit"].is_object() {
                warn.push_str(&format!(
                    "  ! a {} limit in a {} window",
                    str_of(&d["fit"], "limit"),
                    str_of(&d["fit"], "window")
                ));
            }
            format!("{}: {}{note}{warn}", str_of(d, "email"), parts.join(", "))
        })
        .collect()
}

/// What a students' own policy import did (or would do).
pub fn policy_imported(v: &serde_json::Value, dry: bool) -> Vec<String> {
    let (set, replaced) = (
        v["set"].as_u64().unwrap_or(0),
        v["replaced"].as_u64().unwrap_or(0),
    );
    let verb = if dry { "would get" } else { "got" };
    let mut lines = vec![format!(
        "{set} {verb} their own policy; {replaced} {}",
        if dry { "would be replaced" } else { "replaced" }
    )];
    for s in v["skipped"].as_array().into_iter().flatten() {
        lines.push(format!("line {}: {}", s["line"], str_of(s, "why")));
    }
    for f in v["fit"].as_array().into_iter().flatten() {
        lines.push(format!("! {}", misfit(f)));
    }
    lines
}

/// `results list`.
pub fn results_list(v: &serde_json::Value) -> Vec<String> {
    let mut rows = vec![
        ["name", "email", "counts", "late"]
            .iter()
            .chain(STAGES.iter())
            .chain(["passed"].iter())
            .map(|s| s.to_string())
            .collect::<Vec<_>>(),
    ];
    for r in v["rows"].as_array().into_iter().flatten() {
        let Some(submission) = r["submission"].as_i64() else {
            rows.push(vec![
                str_of(r, "name"),
                str_of(r, "email"),
                "-".to_owned(),
                "-".to_owned(),
                "not submitted".to_owned(),
            ]);
            continue;
        };
        let mut row = vec![
            str_of(r, "name"),
            str_of(r, "email"),
            format!(
                "#{submission}{}",
                if r["activated_by"].is_null() {
                    ""
                } else {
                    " (activated)"
                }
            ),
            r["late"].as_str().unwrap_or("-").to_owned(),
        ];
        if r["regrading"].as_bool() == Some(true) {
            row.push(format!(
                "regrading ({})",
                r["status"].as_str().unwrap_or("queued")
            ));
            rows.push(row);
            continue;
        }
        let outdated = (r["outdated"].as_bool() == Some(true))
            .then(|| format!("outdated (build {})", r["build"]));
        match r["stages"].as_array() {
            Some(stages) => {
                row.extend(stages.iter().map(stage_cell));
                let all = &stages[stages.len() - 1];
                row.push(format!("{}/{}", all["passed"], all["tests"]));
            }
            None => row.push(match r["status"].as_str() {
                Some("error") => format!("error ({})", str_of(r, "error_kind")),
                Some(status) => status.to_owned(),
                None => "no run".to_owned(),
            }),
        }
        row.extend(outdated);
        rows.push(row);
    }
    let mut lines = table(&rows);
    lines.push(format!(
        "{} of {} students submitted   * what each student sees now",
        v["submitted"], v["students"]
    ));
    if let Some(n) = v["outdated"].as_i64().filter(|n| *n > 0) {
        lines.push(format!(
            "{} outdated (graded on another build than {}); hammer regrade ASSIGNMENT --outdated",
            results_of(n),
            v["current_build"]
        ));
    }
    lines
}

/// `results export`: where it went, how many rows, how many with empty scores.
pub fn exported(path: &str, csv: &str) -> String {
    let rows: Vec<&str> = csv.lines().skip(1).filter(|l| !l.is_empty()).collect();
    let grading = rows
        .iter()
        .filter(|l| l.split(',').nth(3) == Some("grading"))
        .count();
    let empty = if grading > 0 {
        format!("; {grading} being graded have empty scores")
    } else {
        String::new()
    };
    format!("saved {path} ({} rows{empty})", rows.len())
}

/// `submissions activate`.
pub fn activated(id: i64, clear: bool, reply: &serde_json::Value, tell: &str) -> Vec<String> {
    let owner = reply["for"].as_str().unwrap_or("the student");
    if clear {
        return vec![match reply["cleared"].as_bool() {
            Some(true) if reply["highest"] == true => {
                format!("{owner}'s highest-scoring submission counts again")
            }
            Some(true) => format!("{owner}'s latest submission counts again"),
            _ => format!("nothing was activated for {owner}"),
        }];
    }
    let mut lines = vec![format!(
        "#{id} now counts for {owner} (until they submit again)"
    )];
    if !reply["regrade_run"].is_null() {
        lines.push(format!(
            "its results were outdated, so it's being regraded on the current build ({})",
            told(tell)
        ));
    }
    lines
}

/// `retime`.
pub fn retimed(who: &str, reply: &serde_json::Value) -> String {
    let late = match reply["late"].as_str() {
        Some(l) => format!("late by {l}"),
        None => "on time".to_owned(),
    };
    format!(
        "{who}'s #{} now counts at {} ({late}; was {}){}",
        reply["submission"],
        when(&reply["to"]),
        when(&reply["from"]),
        if reply["activated"].as_bool() == Some(true) {
            "; it counts now (activated)"
        } else {
            ""
        }
    )
}

/// `results history`.
pub fn history(v: &serde_json::Value) -> Vec<String> {
    let lines: Vec<String> = v
        .as_array()
        .into_iter()
        .flatten()
        .map(|h| {
            let who = h["actor"].as_str().unwrap_or("");
            let sub = h["submission"]
                .as_i64()
                .map(|s| format!("#{s}"))
                .unwrap_or_default();
            let d = &h["details"];
            let what = match h["kind"].as_str() {
                Some("arrived") if who.is_empty() => format!("{sub} arrived"),
                Some("arrived") => format!("{sub} sent by {who}"),
                Some("retimed") => format!(
                    "{who} changed {sub}'s counted time {} → {}",
                    when(&d["from"]),
                    when(&d["to"])
                ),
                Some("activated") => match d["via"].as_str() {
                    Some("undo") => format!("{who} undid an activation: {sub} counts again"),
                    Some(via) => format!("{sub} counts (activated by {who}, {via})"),
                    None => format!("{who} made {sub} count"),
                },
                Some("deactivated") => format!("{who} cleared the activation"),
                Some("activation_ended") => {
                    format!("{sub} arrived, so #{} stopped counting", d["ended"])
                }
                Some("regraded") => {
                    let score = |s: &str, t: &str| match (d[s].as_f64(), d[t].as_f64()) {
                        (Some(s), Some(t)) => format!("{s}/{t}"),
                        _ => "-".to_owned(),
                    };
                    let after = if d["error_kind"].is_string() {
                        format!("couldn't be graded ({})", str_of(d, "error_kind"))
                    } else {
                        score("score", "total")
                    };
                    format!(
                        "{sub} regraded on build {}: {} → {after}{}{}",
                        d["build"],
                        score("before_score", "before_total"),
                        if who.is_empty() {
                            String::new()
                        } else {
                            format!(", asked by {who}")
                        },
                        d["tell"]
                            .as_str()
                            .map(|t| format!(" ({})", told(t)))
                            .unwrap_or_default()
                    )
                }
                Some(other) => other.to_owned(),
                None => String::new(),
            };
            format!("{}  {what}", when(&h["at"]))
        })
        .collect();
    or_none(lines, "nothing yet")
}

/// "1 student's results", "12 students' results".
pub fn results_of(n: i64) -> String {
    if n == 1 {
        "1 student's results".to_owned()
    } else {
        format!("{n} students' results")
    }
}

/// When students are told, as a phrase.
fn told(tell: &str) -> &'static str {
    match tell {
        "never" => "students won't be told",
        "always" => "students will be told",
        _ => "students are told if their results change",
    }
}

/// `regrade --outdated`.
pub fn regrades_queued(reply: &serde_json::Value, tell: &str) -> String {
    match reply["runs"].as_i64() {
        Some(0) => "nothing is outdated".to_owned(),
        Some(n) => format!(
            "queued {} on build {} ({})",
            if n == 1 {
                "1 regrade".to_owned()
            } else {
                format!("{n} regrades")
            },
            reply["build"],
            told(tell)
        ),
        None => "queued".to_owned(),
    }
}

/// `regrade --for/--submission`.
pub fn regrade_queued(submission: i64, reply: &serde_json::Value, tell: &str) -> String {
    let replaced = if reply["replaced"].is_null() {
        ""
    } else {
        ", in place of its queued run"
    };
    format!(
        "queued a regrade of #{submission} on build {}{replaced} ({})",
        reply["build"],
        told(tell)
    )
}

/// A run's score over every test, "35/60".
pub fn everything(run: &serde_json::Value) -> Option<String> {
    let all = run["stages"].as_array()?.last()?;
    Some(format!("{}/{}", num(&all["score"]), num(&all["total"])))
}

/// `regrade --wait`: how it ended.
pub fn regraded(before: Option<&str>, v: &serde_json::Value) -> String {
    let run = &v["run"];
    if run["status"] == "error" {
        return format!("couldn't be graded ({})", str_of(run, "error_kind"));
    }
    let after = v["stages"]
        .as_array()
        .and_then(|s| s.last())
        .map(|all| format!("{}/{}", num(&all["score"]), num(&all["total"])))
        .unwrap_or_else(|| "?".to_owned());
    match before {
        Some(b) => format!("{b} → {after} (build {})", run["build"]),
        None => format!("{after} (build {})", run["build"]),
    }
}

fn steps_lines(steps: &serde_json::Value, indent: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for st in steps.as_array().into_iter().flatten() {
        let reason = st["reason"]
            .as_str()
            .map(|r| format!(" {r}"))
            .unwrap_or_default();
        lines.push(match st["result"].as_str() {
            Some("pass") => format!("{indent}✓ +{}{reason}", num(&st["points"])),
            Some(_) => format!("{indent}✗ +0{reason} (worth {})", num(&st["worth"])),
            None => {
                let p = st["points"].as_f64().unwrap_or(0.0);
                format!(
                    "{indent}{}{}{reason}",
                    if p >= 0.0 { "+" } else { "" },
                    num(&st["points"])
                )
            }
        });
        if let Some(m) = st["message"].as_str() {
            lines.push(format!("{indent}    {m}"));
        }
    }
    lines
}

/// How many levels of parts indent; deeper ones say their path instead.
const INDENT_LEVELS: usize = 4;

/// An item (level 1) and its parts as nested lines after `lead` (the staff's
/// raw items, or what a student sees): indented up to [`INDENT_LEVELS`], then
/// each says its path, as the web page does.
fn part_lines(
    item: &serde_json::Value,
    level: usize,
    lead: &str,
    path: &[String],
    out: &mut Vec<String>,
) {
    let name = str_of(item, "name");
    let indent = format!("{lead}{}", "  ".repeat(level.min(INDENT_LEVELS)));
    if level > INDENT_LEVELS {
        out.push(format!("{indent}[{}]", path.join(" › ")));
    }
    out.push(format!(
        "{indent}{name}  {}/{}",
        num(&item["score"]),
        num(&item["max"])
    ));
    out.extend(steps_lines(&item["steps"], &format!("{indent}  ")));
    for key in ["text", "feedback"] {
        if let Some(text) = item[key].as_str().filter(|x| !x.is_empty()) {
            out.extend(text.lines().map(|l| format!("{indent}  {l}")));
        }
    }
    let below: Vec<String> = [path, &[name]].concat();
    for p in item["parts"].as_array().into_iter().flatten() {
        part_lines(p, level + 1, lead, &below, out);
    }
}

fn indented(label: &str, text: &str) -> Vec<String> {
    let mut lines = vec![format!("  {label}:")];
    lines.extend(text.lines().map(|l| format!("    {l}")));
    lines
}

/// `results show` for staff: everything, and what the student sees of it.
pub fn results_staff(v: &serde_json::Value) -> Vec<String> {
    if v.get("matches").is_some() {
        return matches(v, |m| format!("{}: {}", person(m), str_of(m, "role")));
    }
    let counts = match (v["counts"].as_bool(), v["activated_by"].as_str()) {
        (Some(true), Some(by)) => format!("counts (activated by {by})"),
        (Some(true), None) => "counts".to_owned(),
        _ => "doesn't count".to_owned(),
    };
    let mut lines = vec![format!(
        "{}  #{} {counts}, {}",
        person(v),
        v["submission"],
        v["late"]
            .as_str()
            .map(|l| format!("late by {l}"))
            .unwrap_or_else(|| "on time".to_owned())
    )];
    if let Some(by) = v["submitted_by"].as_str() {
        lines.push(format!(
            "submitted by {by}, counted at {}",
            when(&v["counted_at"])
        ));
    }
    let run = &v["run"];
    if run["regrade"].as_bool() == Some(true)
        && matches!(run["status"].as_str(), Some("queued" | "grading"))
    {
        lines.push(format!(
            "regrading on build {} ({}); no score until it finishes",
            run["build"],
            str_of(run, "status")
        ));
        if let Some(e) = v["earlier"].as_object() {
            let e = serde_json::Value::Object(e.clone());
            lines.push(format!(
                "earlier results: {} (build {}{})",
                everything(&e).unwrap_or_else(|| str_of(&e, "status")),
                e["build"],
                if e["outdated"].as_bool() == Some(true) {
                    ", outdated"
                } else {
                    ""
                }
            ));
        }
        return lines;
    }
    if run["outdated"].as_bool() == Some(true) {
        lines.push(format!(
            "outdated: graded on build {}, current is {} (it still counts until regraded)",
            run["build"], v["current_build"]
        ));
    }
    if run["status"] == "error" {
        lines.push(format!(
            "couldn't be graded ({})",
            str_of(run, "error_kind")
        ));
        lines.extend(
            run["problems"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p.as_str())
                .map(|p| format!("  {p}")),
        );
        if let Some(out) = v["run_output"].as_str().filter(|o| !o.is_empty()) {
            lines.extend(indented("run output", out));
        }
        lines.extend(notes(v).map(|n| format!("{n} (the student sees it)")));
        return lines;
    }
    if !run.is_object() || run["status"] != "graded" {
        lines.push(format!(
            "run: {}",
            run["status"].as_str().unwrap_or("none yet")
        ));
        return lines;
    }
    let sees = |p: &serde_json::Value| -> String {
        if p["shown"].as_bool() == Some(true) {
            return "yes".to_owned();
        }
        match p["value"].as_str() {
            Some("after_end") => "after deadline",
            Some("after_publish") => "after release",
            _ => "never",
        }
        .to_owned()
    };
    let mut rows = vec![
        [
            "test",
            "result",
            "score",
            "student sees: score",
            "feedback",
            "stdout",
            "error",
            "name",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect::<Vec<_>>(),
    ];
    let tests = v["tests"].as_array().cloned().unwrap_or_default();
    for t in &tests {
        let vis = &t["visibility"];
        rows.push(vec![
            str_of(t, "name"),
            str_of(t, "status"),
            format!("{}/{}", num(&t["score"]), num(&t["max"])),
            sees(&vis["score"]),
            sees(&vis["feedback"]),
            sees(&vis["stdout"]),
            sees(&vis["error"]),
            sees(&vis["name"]),
        ]);
    }
    lines.extend(table(&rows));
    lines.extend(notes(v).map(|n| format!("{n} (the student sees it)")));
    if let Some(stages) = v["stages"].as_array() {
        let mut rows = vec![
            std::iter::once(String::new())
                .chain(STAGES.iter().map(|s| s.to_string()))
                .collect::<Vec<_>>(),
        ];
        rows.push(
            std::iter::once("score".to_owned())
                .chain(stages.iter().map(stage_cell))
                .collect(),
        );
        rows.push(
            std::iter::once("passed".to_owned())
                .chain(stages.iter().map(|st| {
                    format!(
                        "{}/{}{}",
                        st["passed"],
                        st["tests"],
                        if st["student_sees"].as_bool() == Some(true) {
                            "*"
                        } else {
                            ""
                        }
                    )
                }))
                .collect(),
        );
        lines.push(String::new());
        lines.extend(table(&rows));
    }
    if let Some(told) = v["student_is_told"].as_array().filter(|t| !t.is_empty()) {
        let when: Vec<&str> = told.iter().filter_map(|w| w.as_str()).collect();
        lines.push(format!(
            "student is told: some tests are hidden until {}",
            when.join(", others until ")
        ));
    }
    for t in &tests {
        let mut detail = Vec::new();
        let items = t["items"].as_array().cloned().unwrap_or_default();
        if !items.is_empty() {
            detail.push("  feedback:".to_owned());
            for item in &items {
                part_lines(item, 1, "  ", &[], &mut detail);
            }
        }
        for (label, key) in [("stdout", "stdout"), ("error", "error"), ("trace", "trace")] {
            if let Some(text) = t[key].as_str().filter(|x| !x.is_empty()) {
                detail.extend(indented(label, text));
            }
        }
        if !detail.is_empty() {
            lines.push(format!("--- {} ---", str_of(t, "name")));
            lines.extend(detail);
        }
    }
    lines
}

/// What the tests noted about the run, a line each.
fn notes(v: &serde_json::Value) -> impl Iterator<Item = String> + '_ {
    v["notes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n.as_str())
        .map(|n| format!("note: {n}"))
}

/// `results show` for a student: what they may see now.
pub fn results_mine(v: &serde_json::Value) -> Vec<String> {
    // No hover in a terminal: the deadline's date goes inline.
    let dated = |text: &str| match v["deadline"].as_str() {
        Some(_) => text.replacen(
            "the deadline",
            &format!("the deadline ({})", when(&v["deadline"])),
            1,
        ),
        None => text.to_owned(),
    };
    let mut head = format!("#{}", v["submission"]);
    if v["counts"].as_bool() == Some(true) {
        head.push_str(" (counts)");
    }
    head.push_str(&match v["late"].as_str() {
        Some(l) => format!(", late by {l}"),
        None => ", on time".to_owned(),
    });
    if let Some(by) = v["submitted_by"].as_str() {
        head.push_str(&format!(", submitted by {by} on your behalf"));
    }
    match v["status"].as_str() {
        Some("error") => {
            let mut lines = vec![format!("{head}: couldn't be graded: {}", str_of(v, "why"))];
            lines.extend(v["next"].as_str().map(|n| format!("  {n}")));
            lines.extend(notes(v));
            return lines;
        }
        Some("graded") => {}
        Some(other) => return vec![format!("{head}: {other}")],
        None => return vec![head],
    }
    let r = &v["results"];
    let mut lines = vec![format!(
        "{head}: {}",
        pedagog_core::view::score_said(
            r["score"].as_f64().unwrap_or_default(),
            r["total"].as_f64().unwrap_or_default(),
            r["points_total"].as_f64(),
        )
    )];
    let tests = r["tests"].as_array().cloned().unwrap_or_default();
    let rows: Vec<Vec<String>> = tests
        .iter()
        .map(|t| {
            let withheld: Option<pedagog_core::view::Withheld> =
                serde_json::from_value(t["withheld"].clone()).ok();
            let mut row = vec![
                str_of(t, "name"),
                str_of(t, "status"),
                format!("{}/{}", num(&t["score"]), num(&t["max"])),
            ];
            row.extend(withheld.map(|w| dated(w.said())));
            row
        })
        .collect();
    lines.extend(notes(v));
    lines.extend(table(&rows));
    let hidden: Vec<pedagog_core::view::HiddenGroup> =
        serde_json::from_value(r["hidden"].clone()).unwrap_or_default();
    lines.extend(hidden.iter().flat_map(|g| g.lines()).map(|l| dated(&l)));
    for t in &tests {
        let mut detail = Vec::new();
        for item in t["feedback"].as_array().into_iter().flatten() {
            part_lines(item, 1, "", &[], &mut detail);
        }
        for key in ["stdout", "error"] {
            if let Some(text) = t[key].as_str().filter(|x| !x.is_empty()) {
                detail.extend(indented(key, text));
            }
        }
        if !detail.is_empty() {
            lines.push(format!("--- {} ---", str_of(t, "name")));
            lines.extend(detail);
        }
    }
    lines
}

/// Who a sync would drop.
pub fn would_drop(v: &serde_json::Value) -> Vec<String> {
    v["would_drop"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e.as_str().map(str::to_owned))
        .collect()
}

/// What a roster import did.
pub fn imported(r: &serde_json::Value) -> Vec<String> {
    let list = |key: &str| -> Vec<String> {
        r[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e.as_str().map(str::to_owned))
            .collect()
    };
    let mut lines = vec![format!(
        "{} added, {} restored, {} already enrolled; {} students now",
        r["added"], r["restored"], r["already"], r["students"]
    )];
    let staff = list("staff");
    if !staff.is_empty() {
        lines.push(format!("left as staff: {}", staff.join(", ")));
    }
    let dropped = list("dropped");
    if !dropped.is_empty() {
        lines.push(format!("dropped {}: {}", dropped.len(), dropped.join(", ")));
    }
    if let Some(skipped) = r["skipped"].as_array()
        && !skipped.is_empty()
    {
        lines.push(format!("skipped {} row(s):", skipped.len()));
        lines.extend(
            skipped
                .iter()
                .map(|s| format!("  line {}: {}", s["line"], str_of(s, "why"))),
        );
    }
    lines
}

/// What `results release` did.
pub fn released(assignment: &str, reply: &serde_json::Value) -> String {
    if reply["already"].as_bool() == Some(true) {
        return format!("results of {assignment} were already released");
    }
    match reply["told"].as_u64().unwrap_or(0) {
        0 => format!("results of {assignment} are released"),
        n => format!(
            "results of {assignment} are released; emailing {}",
            students(n)
        ),
    }
}

/// What `results notify` queued.
pub fn queued(reply: &serde_json::Value) -> String {
    format!(
        "emailing {}",
        students(reply["queued"].as_u64().unwrap_or(0))
    )
}

fn students(n: u64) -> String {
    if n == 1 {
        "1 student".into()
    } else {
        format!("{n} students")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn students_policies_read_a_line_each() {
        let list = serde_json::json!([
            {"email": "linh@ufl.edu", "due": "2026-10-22T23:59:00Z", "late_due": null, "open": null,
             "note": "DRC", "earlier": false},
            {"email": "ade@ufl.edu", "due": "none", "open": null, "late_due": null, "note": "", "earlier": true}
        ]);
        assert_eq!(
            student_policies(&list),
            [
                "linh@ufl.edu: due 2026-10-22T23:59:00Z (DRC)",
                "ade@ufl.edu: due none  ! earlier than the course's"
            ]
        );
        assert_eq!(
            student_policies(&serde_json::json!([])),
            ["no students have their own policy"]
        );
        let dry = serde_json::json!({"set": 2, "replaced": 1, "skipped": [{"line": 4, "why": "zed@ufl.edu isn't in c"}]});
        assert_eq!(
            policy_imported(&dry, true),
            [
                "2 would get their own policy; 1 would be replaced",
                "line 4: zed@ufl.edu isn't in c"
            ]
        );
    }

    use serde_json::json;

    #[test]
    fn release_and_notify_say_who_is_emailed() {
        assert_eq!(
            released("ll", &json!({"already": true, "told": 0})),
            "results of ll were already released"
        );
        assert_eq!(
            released("ll", &json!({"already": false, "told": 0})),
            "results of ll are released"
        );
        assert_eq!(
            released("ll", &json!({"already": false, "told": 1})),
            "results of ll are released; emailing 1 student"
        );
        assert_eq!(queued(&json!({"queued": 600})), "emailing 600 students");
    }

    #[test]
    fn queries_encode_what_they_carry() {
        assert_eq!(
            query(&[
                ("role", Some("staff".into())),
                ("search", Some("albert gator&x".into())),
                ("page", None)
            ]),
            "?role=staff&search=albert%20gator%26x"
        );
        assert_eq!(query(&[("page", None)]), "");
    }

    #[test]
    fn user_listings_page() {
        let v = json!({"users": [{"email": "a@ufl.edu", "name": "A", "role": "staff"}], "total": 120, "page": 1, "pages": 3});
        assert_eq!(
            users(&v),
            [
                "a@ufl.edu (A): staff",
                "page 1 of 3 (120 users); --page 2 for more"
            ]
        );
        let last = json!({"users": [], "total": 0, "page": 1, "pages": 1});
        assert_eq!(users(&last), ["no users"]);
    }

    #[test]
    fn a_profile_reads_well() {
        let v = json!({"user": {
            "email": "albert.gator@ufl.edu", "name": "Albert Gator", "role": "student",
            "created_at": "2026-08-20T13:00:00Z", "last_login_at": "2026-10-18T21:04:05Z",
            "last_login_kind": "cli", "sessions": {"web": 1, "cli": 1},
            "courses": [
                {"id": "cop3502-f26", "role": "student", "dropped_at": null},
                {"id": "cop3502-f25", "role": "student", "dropped_at": "2025-09-02T10:00:00Z"}
            ]
        }});
        assert_eq!(
            user(&v),
            [
                "albert.gator@ufl.edu (Albert Gator)",
                "role:        student",
                "since:       2026-08-20",
                "last login:  2026-10-18 21:04 UTC (cli)",
                "sessions:    2 active (1 web, 1 cli)",
                "courses:",
                "  cop3502-f26  student",
                "  cop3502-f25  student (dropped 2025-09-02)",
            ]
        );
        let many = json!({"matches": [{"email": "a@ufl.edu", "name": "", "role": "student"}], "more": true});
        assert_eq!(
            user(&many),
            [
                "1 match:",
                "  a@ufl.edu: student",
                "  ... and more: narrow the search"
            ]
        );
    }

    #[test]
    fn courses_and_members_read_well() {
        let mine = json!({"courses": [{"id": "cop3502-f26", "name": "Programming 1", "role": "instructor"}]});
        assert_eq!(courses(&mine), ["cop3502-f26 (instructor): Programming 1"]);
        assert_eq!(courses(&json!({"courses": []})), ["no courses"]);
        let c = json!({"id": "c", "name": "C", "role": "admin", "instructors": [{"email": "p@ufl.edu", "name": "P"}], "graders": [], "students": 3, "dropped": 1});
        assert_eq!(
            course(&c),
            [
                "c: C",
                "you: admin",
                "instructors:",
                "  p@ufl.edu (P)",
                "graders: none",
                "students: 3 (1 dropped)"
            ]
        );
        let m = json!({"member": {"email": "a@ufl.edu", "name": "A", "role": "student", "source": "import", "added_by": "p@ufl.edu", "joined_at": "2026-08-20T00:00:00Z", "dropped_at": null}});
        assert_eq!(
            member(&m),
            [
                "a@ufl.edu (A)",
                "role:    student",
                "joined:  2026-08-20 (import, by p@ufl.edu)",
                "dropped: -"
            ]
        );
        let list = json!([{"email": "b@ufl.edu", "name": "", "role": "grader", "dropped_at": "2026-09-01T00:00:00Z"}]);
        assert_eq!(members(&list), ["b@ufl.edu: grader (dropped 2026-09-01)"]);
        assert_eq!(
            added(
                &json!({"email": "b@ufl.edu", "role": "grader", "change": "changed", "from": "student"})
            ),
            "b@ufl.edu: student -> grader"
        );
    }

    #[test]
    fn assignments_read_well() {
        let list = json!([
            {"slug": "linked-list", "name": "Linked List", "current_build": 3,
             "latest_build": {"id": 4, "build_status": "running", "validation_status": "pending", "finished": false, "current": false}},
            {"slug": "maps", "name": "Maps", "latest_build": null},
            {"slug": "graphs", "name": "Graphs"}
        ]);
        assert_eq!(
            assignments(&list),
            [
                "linked-list: Linked List  [build 4: running/pending (in progress)]",
                "maps: Maps  [no builds]",
                "graphs: Graphs"
            ]
        );
        let shown = json!({"course": "c", "slug": "ll", "name": "LL", "builds": [
            {"id": 3, "build_status": "succeeded", "validation_status": "passed", "finished": true, "current": true}
        ]});
        assert_eq!(
            assignment(&shown),
            ["c/ll: LL", "  build 3: succeeded/passed (current)"]
        );
    }

    #[test]
    fn submissions_read_well() {
        let list = json!([
            {"id": 14, "counted_at": "2026-09-09T03:41:00Z", "late": null, "staff": false,
             "status": "graded", "submitted_by": "prof@ufl.edu", "created_at": "2026-09-12T15:00:00Z",
             "score": 10.0, "total": 10.0},
            {"id": 13, "counted_at": "2026-09-09T06:13:00.123456Z", "late": "2 hours 14 minutes",
             "staff": false, "status": "error", "submitted_by": null, "created_at": "2026-09-09T06:13:00Z"}
        ]);
        assert_eq!(
            submissions(&list),
            [
                "#14  2026-09-09 03:41 UTC  on time  graded 10/10  submitted by prof@ufl.edu (arrived 2026-09-12 15:00 UTC)",
                "#13  2026-09-09 06:13 UTC  late by 2 hours 14 minutes  error"
            ]
        );
        assert_eq!(submissions(&json!([])), ["no submissions"]);
    }

    #[test]
    fn a_saves_warnings_split_off_their_help() {
        let v = serde_json::json!({"warnings": [
            "the course's policy turns Web preview on, so …\n  help: leave `web_preview` off for exams",
            "no help here",
        ]});
        assert_eq!(
            saved_warnings(&v),
            [
                (
                    "the course's policy turns Web preview on, so …".to_owned(),
                    "leave `web_preview` off for exams".to_owned()
                ),
                ("no help here".to_owned(), String::new()),
            ]
        );
        assert!(saved_warnings(&serde_json::json!({"due": null})).is_empty());
    }

    #[test]
    fn the_policy_reads_well() {
        let d = json!({"open": {"value": "always", "from": "course"},
                       "due": {"value": "2026-09-08T23:59:00-04:00", "from": "file"},
                       "late_due": null, "status": "open"});
        assert_eq!(
            policy(&d),
            [
                "open:     always  (course)",
                "due:      2026-09-08T23:59:00-04:00  (file)",
                "late due: -",
                "status:   open"
            ]
        );
    }

    #[test]
    fn limits_and_misfits_read_well() {
        let d = json!({"open": null, "due": {"value": "D", "from": "file"}, "late_due": null,
                       "status": "open",
                       "limits": [
                           {"key": "attempts", "value": "2", "from": "file", "file": "2"},
                           {"key": "time_limit", "value": "90m", "from": "course", "file": "60m"},
                           {"key": "which_submission_counts", "value": "latest", "from": "default", "file": "latest"}],
                       "resources": "cpu 2",
                       "fit": [{"email": "a@x", "name": "", "limit": "2 hours", "window": "1 hour"}]});
        assert_eq!(
            policy(&d),
            [
                "open:                    -",
                "due:                     D  (file)",
                "late due:                -",
                "status:                  open",
                "attempts:                2  (file)",
                "time limit:              90m  (course; file 60m)",
                "which submission counts: latest  (default)",
                "resources:               cpu 2  (file)",
                "! 1 student can't finish within their window:",
                "  a@x: a 2 hours limit in a 1 hour window"
            ]
        );
        let own = json!([{"email": "a@x", "due": null, "open": null, "late_due": null, "note": "DRC",
                          "earlier": false, "limits": {"attempts": "3", "time_limit": "1.5x"},
                          "fit": {"email": "a@x", "name": "", "limit": "2 hours", "window": "1 hour"}}]);
        assert_eq!(
            student_policies(&own),
            ["a@x: attempts 3, time_limit 1.5x (DRC)  ! a 2 hours limit in a 1 hour window"]
        );
        let imported = json!({"set": 1, "replaced": 0, "skipped": [],
                              "fit": [{"email": "a@x", "name": "", "limit": "2 hours", "window": "1 hour"}]});
        assert_eq!(
            policy_imported(&imported, false)[1],
            "! a@x: a 2 hours limit in a 1 hour window"
        );
    }

    #[test]
    fn nested_parts_read_as_a_tree() {
        let leaf = |name: &str, steps: serde_json::Value| json!({"name": name, "score": 1.0, "max": 2.0, "steps": steps});
        let mut deepest = leaf(
            "Column 2",
            json!([{"result": "fail", "points": 0, "worth": 0.67, "reason": "is a pivot column", "message": "column 2 isn't"}]),
        );
        for name in [
            "Each column",
            "C spans col(A)",
            "Column space",
            "A4",
            "Part B",
        ] {
            deepest =
                json!({"name": name, "score": 1.0, "max": 2.0, "steps": [], "parts": [deepest]});
        }
        let mut out = Vec::new();
        part_lines(&deepest, 1, "", &[], &mut out);
        assert_eq!(out[0], "  Part B  1/2");
        assert_eq!(out[1], "    A4  1/2");
        assert_eq!(
            out[3], "        C spans col(A)  1/2",
            "level 4 still indents"
        );
        assert_eq!(
            out[4], "        [Part B › A4 › Column space › C spans col(A)]",
            "level 5 says its path"
        );
        assert_eq!(out[5], "        Each column  1/2");
        assert_eq!(
            out[6],
            "        [Part B › A4 › Column space › C spans col(A) › Each column]"
        );
        assert_eq!(out[7], "        Column 2  1/2");
        assert_eq!(out[8], "          ✗ +0 is a pivot column (worth 0.67)");
        assert_eq!(out[9], "              column 2 isn't");
        // Staff's lines sit under "feedback:", one step further in.
        let mut staff = Vec::new();
        part_lines(&deepest, 1, "  ", &[], &mut staff);
        assert_eq!(staff[0], "    Part B  1/2");
        assert!(staff[4].starts_with("          [Part B › "), "{}", staff[4]);
    }

    #[test]
    fn exports_and_downloads_say_what_they_saved() {
        let csv =
            "email,name,kind,status\na@ufl.edu,A,student,graded\nb@ufl.edu,B,student,grading\n";
        assert_eq!(
            exported("linked-list-results-2026-12-12.csv", csv),
            "saved linked-list-results-2026-12-12.csv (2 rows; 1 being graded have empty scores)"
        );
        assert_eq!(
            file_name(r#"attachment; filename="linked-list-a-2026-10-20-2352.zip""#).as_deref(),
            Some("linked-list-a-2026-10-20-2352.zip")
        );
        assert_eq!(
            file_name(r#"attachment; filename="../../x.zip""#).as_deref(),
            Some("x.zip")
        );
        assert_eq!(file_name(r#"attachment; filename="..""#), None);
    }

    #[test]
    fn counted_times_activations_and_history_read_well() {
        assert_eq!(
            retimed(
                "linh@ufl.edu",
                &json!({"submission": 4812, "from": "2026-10-21T14:02:00Z", "to": "2026-10-20T23:30:00Z",
                        "activated": true, "late": null})
            ),
            "linh@ufl.edu's #4812 now counts at 2026-10-20 23:30 UTC (on time; was 2026-10-21 14:02 UTC); it counts now (activated)"
        );
        assert_eq!(
            activated(
                4790,
                false,
                &json!({"for": "linh@ufl.edu", "regrade_run": 9}),
                "never"
            ),
            [
                "#4790 now counts for linh@ufl.edu (until they submit again)",
                "its results were outdated, so it's being regraded on the current build (students won't be told)"
            ]
        );
        let cleared = |highest| {
            activated(
                4790,
                true,
                &json!({"for": "linh@ufl.edu", "cleared": true, "highest": highest}),
                "never",
            )
        };
        assert_eq!(
            cleared(false),
            ["linh@ufl.edu's latest submission counts again"]
        );
        assert_eq!(
            cleared(true),
            ["linh@ufl.edu's highest-scoring submission counts again"]
        );
        let h = json!([
            {"at": "2026-10-22T15:10:00Z", "actor": null, "kind": "activation_ended", "submission": 9, "details": {"ended": 7}},
            {"at": "2026-10-21T09:02:00Z", "actor": "sam@ufl.edu", "kind": "regraded", "submission": 8,
             "details": {"build": 14, "before_score": 35.0, "before_total": 60.0, "score": 38.0, "total": 60.0,
                         "error_kind": null, "tell": "changed"}},
            {"at": "2026-10-20T18:10:00Z", "actor": "ruiz@ufl.edu", "kind": "retimed", "submission": 8,
             "details": {"from": "2026-10-21T01:15:00Z", "to": "2026-10-20T18:10:00Z"}},
            {"at": "2026-10-17T18:30:00Z", "actor": "ta@ufl.edu", "kind": "arrived", "submission": 7, "details": {}}
        ]);
        assert_eq!(
            history(&h),
            [
                "2026-10-22 15:10 UTC  #9 arrived, so #7 stopped counting",
                "2026-10-21 09:02 UTC  #8 regraded on build 14: 35/60 → 38/60, asked by sam@ufl.edu (students are told if their results change)",
                "2026-10-20 18:10 UTC  ruiz@ufl.edu changed #8's counted time 2026-10-21 01:15 UTC → 2026-10-20 18:10 UTC",
                "2026-10-17 18:30 UTC  #7 sent by ta@ufl.edu"
            ]
        );
        assert_eq!(history(&json!([])), ["nothing yet"]);
    }

    #[test]
    fn outdated_regrading_and_missing_rows_say_so() {
        let st = |score: f64, total: f64| json!({"score": score, "total": total, "passed": 1, "tests": 2, "student_sees": false});
        let list = json!({"rows": [
            {"name": "Ann", "email": "ann@ufl.edu", "submission": 7, "activated_by": null, "late": null,
             "status": "graded", "regrading": false, "outdated": true, "build": 12,
             "stages": [st(1.0, 2.0), st(1.0, 2.0), st(1.0, 2.0), st(1.0, 2.0)]},
            {"name": "Ben", "email": "ben@ufl.edu", "submission": 8, "activated_by": null, "late": null,
             "status": "queued", "regrading": true, "outdated": false, "build": 14, "stages": null},
            {"name": "Cy", "email": "cy@ufl.edu", "submission": null, "activated_by": null, "late": null,
             "status": null, "regrading": false, "outdated": false, "build": null, "stages": null}
        ], "submitted": 2, "students": 3, "outdated": 1, "current_build": 14});
        let lines = results_list(&list);
        assert!(lines[1].ends_with("outdated (build 12)"), "{}", lines[1]);
        assert!(lines[2].ends_with("regrading (queued)"), "{}", lines[2]);
        assert!(lines[3].ends_with("not submitted"), "{}", lines[3]);
        assert_eq!(
            lines[5],
            "1 student's results outdated (graded on another build than 14); hammer regrade ASSIGNMENT --outdated"
        );

        assert_eq!(
            regrades_queued(&json!({"runs": 38, "build": 14}), "changed"),
            "queued 38 regrades on build 14 (students are told if their results change)"
        );
        assert_eq!(
            regrades_queued(&json!({"runs": 0, "build": 14}), "never"),
            "nothing is outdated"
        );
        assert_eq!(
            regrade_queued(
                4812,
                &json!({"run": 9, "replaced": 5, "build": 14}),
                "never"
            ),
            "queued a regrade of #4812 on build 14, in place of its queued run (students won't be told)"
        );
        let done = json!({"run": {"status": "graded", "build": 14},
            "stages": [st(1.0, 2.0), st(1.0, 2.0), st(1.0, 2.0), st(38.0, 60.0)]});
        assert_eq!(regraded(Some("35/60"), &done), "35/60 → 38/60 (build 14)");
        let staff = json!({"email": "ann@ufl.edu", "name": "Ann", "submission": 7, "counts": true,
            "late": null, "current_build": 14,
            "run": {"status": "queued", "regrade": true, "build": 14},
            "earlier": {"status": "graded", "build": 12, "outdated": true,
                        "stages": [st(1.0, 2.0), st(1.0, 2.0), st(1.0, 2.0), st(35.0, 60.0)]}});
        let lines = results_staff(&staff);
        assert_eq!(
            lines[1],
            "regrading on build 14 (queued); no score until it finishes"
        );
        assert_eq!(lines[2], "earlier results: 35/60 (build 12, outdated)");
    }

    #[test]
    fn staff_see_whether_each_tests_name_reaches_the_student() {
        let part = |shown: bool, value: &str| json!({"shown": shown, "value": value, "why": ""});
        let staff = json!({"email": "ann@ufl.edu", "name": "Ann", "submission": 7, "counts": true,
            "late": null, "current_build": 14, "run": {"status": "graded", "build": 14},
            "tests": [{"name": "find", "status": "pass", "score": 2.0, "max": 2.0,
                "visibility": {"score": part(true, "visible"), "feedback": part(false, "hidden"),
                    "stdout": part(false, "hidden"), "error": part(false, "after_end"),
                    "name": part(false, "hidden")}}]});
        let lines = results_staff(&staff);
        let head = lines
            .iter()
            .find(|l| l.starts_with("test"))
            .expect("the table");
        assert!(head.trim_end().ends_with("error           name"), "{head}");
        let row = lines.iter().find(|l| l.starts_with("find")).expect("a row");
        assert!(row.ends_with("after deadline  never"), "{row}");
    }

    #[test]
    fn results_read_well() {
        let st = |score: f64, total: f64, passed: u32, tests: u32, sees: bool| json!({"score": score, "total": total, "passed": passed, "tests": tests, "student_sees": sees});
        let list = json!({"rows": [
            {"name": "Albert Gator", "email": "albert@ufl.edu", "submission": 133, "activated_by": null,
             "late": null, "status": "graded",
             "stages": [st(5.0, 5.0, 2, 2, false), st(5.0, 5.0, 2, 2, true), st(7.0, 8.0, 2, 3, false), st(7.0, 9.0, 2, 4, false)]},
            {"name": "Zed", "email": "zz@ufl.edu", "submission": 120, "activated_by": "ta@ufl.edu",
             "late": "2 hours", "status": "error", "error_kind": "load", "stages": null}
        ], "submitted": 2, "students": 143});
        let lines = results_list(&list);
        assert!(
            lines[0].starts_with("name          email           counts"),
            "{lines:?}"
        );
        assert!(
            lines[1].contains("5/5*") && lines[1].ends_with("2/4"),
            "{}",
            lines[1]
        );
        assert!(
            lines[2].contains("#120 (activated)") && lines[2].contains("error (load)"),
            "{}",
            lines[2]
        );
        assert_eq!(
            lines[3],
            "2 of 143 students submitted   * what each student sees now"
        );

        let mine = json!({"submission": 133, "counts": true, "late": "2 hours", "status": "graded",
            "deadline": "2026-10-24T03:59:00Z",
            "results": {"score": 2.0, "total": 2.0, "hidden_until": ["release"], "hidden_never": true,
              "points_total": 11.0,
              "hidden": [{"until": "release", "tests": 2, "parts": 1, "points": 6.0, "extra_credit": 2.0,
                          "named": [{"name": "handles empty list", "points": 2.0}]},
                         {"until": "never", "tests": 1, "parts": 0, "points": 3.0, "extra_credit": 0.0}],
              "tests": [{"name": "Test 4", "status": "fail", "score": 0.0, "max": 2.0, "withheld": {"kind": "score_only"}},
                        {"name": "pop", "status": "pass", "score": 1.0, "max": 1.0,
                         "withheld": {"kind": "details", "until": "deadline"}},
                        {"name": "push", "status": "pass", "score": 2.0, "max": 2.0,
                         "feedback": [{"name": "push", "score": 2.0, "max": 3.0, "steps": [
                             {"result": "pass", "points": 2.0, "worth": 2.0, "reason": "pushes"},
                             {"result": "fail", "points": 0.0, "worth": 1.0, "reason": "pops", "message": "pop() lost it"}]}],
                         "stdout": "pushed 3\n"}]}});
        assert_eq!(
            results_mine(&mine),
            [
                "#133 (counts), late by 2 hours: 2 / 2 now · 11 points total",
                "Test 4  fail  0/2  score only",
                "pop     pass  1/1  details after the deadline (2026-10-24 03:59 UTC)",
                "push    pass  2/2",
                "handles empty list · 2 points · results when released",
                "2 hidden tests and 1 hidden part · 6 points, plus up to 2 extra credit · results when released",
                "1 hidden test · 3 points · results not shown",
                "--- push ---",
                "  push  2/3",
                "    ✓ +2 pushes",
                "    ✗ +0 pops (worth 1)",
                "        pop() lost it",
                "  stdout:",
                "    pushed 3",
            ]
        );
        let err = json!({"submission": 140, "counts": true, "late": null, "status": "error",
                         "why": "the tests couldn't run with your code",
                         "next": "check your files and submit again; if problems persist, contact course staff"});
        assert_eq!(
            results_mine(&err),
            [
                "#140 (counts), on time: couldn't be graded: the tests couldn't run with your code",
                "  check your files and submit again; if problems persist, contact course staff"
            ]
        );
    }

    #[test]
    fn the_runs_notes_follow_the_score_or_the_error() {
        const NOTE: &str = "Your module _golden was ignored because a test helper has that name.";
        let graded = json!({"submission": 133, "counts": true, "late": null, "status": "graded",
            "notes": [NOTE],
            "results": {"score": 2.0, "total": 2.0, "hidden": [],
              "tests": [{"name": "push", "status": "pass", "score": 2.0, "max": 2.0}]}});
        assert_eq!(
            results_mine(&graded),
            [
                "#133 (counts), on time: 2 / 2",
                &format!("note: {NOTE}"),
                "push  pass  2/2"
            ]
        );
        let err = json!({"submission": 140, "counts": true, "late": null, "status": "error",
                         "why": "the tests couldn't run with your code", "notes": [NOTE]});
        assert_eq!(results_mine(&err)[1], format!("note: {NOTE}"));

        let staff = json!({"email": "ann@ufl.edu", "name": "Ann", "submission": 7, "counts": true,
            "late": null, "current_build": 14, "run": {"status": "graded", "build": 14},
            "notes": [NOTE], "tests": []});
        assert!(
            results_staff(&staff).contains(&format!("note: {NOTE} (the student sees it)")),
            "{:?}",
            results_staff(&staff)
        );
    }

    #[test]
    fn imports_report_what_changed() {
        let r = json!({"added": 2, "restored": 0, "already": 1, "students": 3, "staff": ["ta@ufl.edu"], "dropped": ["bob@ufl.edu"], "skipped": [{"line": 4, "why": "\"nope\" isn't an email address"}]});
        assert_eq!(
            imported(&r),
            [
                "2 added, 0 restored, 1 already enrolled; 3 students now",
                "left as staff: ta@ufl.edu",
                "dropped 1: bob@ufl.edu",
                "skipped 1 row(s):",
                "  line 4: \"nope\" isn't an email address"
            ]
        );
    }
}
