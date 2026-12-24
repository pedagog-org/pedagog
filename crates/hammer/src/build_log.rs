//! `hammer builds log` and `hammer upload --wait --logs`: a build phase's log,
//! stored, or followed line by line while the phase runs (the api's
//! server-sent events).

use std::io::BufRead;

use serde::Deserialize;

use crate::upload::Endpoint;

/// `…/builds/<build>/log?phase=<phase>` for an assignment.
pub fn path(course: &str, assignment: &str, build: i64, phase: &str) -> String {
    format!("/courses/{course}/assignments/{assignment}/builds/{build}/log?phase={phase}")
}

/// The stored log, or a running phase's output so far.
pub fn stored(to: &Endpoint, path: &str) -> Result<String, String> {
    let url = to.url(path);
    let reply = to
        .authorized(reqwest::blocking::Client::new().get(&url))
        .send()
        .map_err(|e| format!("cannot reach {} at {url}: {e}", to.name()))?;
    let status = reply.status();
    let text = reply.text().map_err(|e| e.to_string())?;
    if status.is_success() {
        Ok(text)
    } else {
        Err(refusal(&text, status))
    }
}

fn refusal(text: &str, status: reqwest::StatusCode) -> String {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("the api answered {status}"))
}

/// Where a log is printed: colour codes kept for a terminal, stripped for a
/// file or pipe (or with `NO_COLOR`), as `anstream` decides from `raw`.
pub fn printed<S: anstream::stream::RawStream>(raw: S) -> anstream::AutoStream<S> {
    anstream::AutoStream::auto(raw)
}

/// `text` (a whole log) to `out`, ending in a newline unless empty.
pub fn print_text(out: &mut impl std::io::Write, text: &str) -> std::io::Result<()> {
    out.write_all(text.as_bytes())?;
    if !text.is_empty() && !text.ends_with('\n') {
        out.write_all(b"\n")?;
    }
    out.flush()
}

/// How following a phase ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Followed {
    /// The phase ran, and its pod has ended.
    Ended,
    /// The phase wasn't running.
    NotRunning,
}

/// Follow a running phase's log, giving `line` each line as it's written,
/// until the phase ends.
pub fn follow(to: &Endpoint, path: &str, mut line: impl FnMut(&str)) -> Result<Followed, String> {
    let url = to.url(&format!("{path}&follow"));
    let client = reqwest::blocking::Client::builder()
        .timeout(None)
        .build()
        .map_err(|e| e.to_string())?;
    let reply = to
        .authorized(client.get(&url))
        .send()
        .map_err(|e| format!("cannot reach {} at {url}: {e}", to.name()))?;
    let status = reply.status();
    if !status.is_success() {
        let text = reply.text().unwrap_or_default();
        return Err(refusal(&text, status));
    }
    let mut events = Events::default();
    for read in std::io::BufReader::new(reply).lines() {
        let read = read.map_err(|e| format!("the log stream broke off: {e}"))?;
        match events.feed(&read).map(|(name, data)| parse(&name, &data)) {
            Some(Some(Event::Lines(lines))) => lines.iter().for_each(|l| line(l)),
            Some(Some(Event::End { running })) => {
                return Ok(if running {
                    Followed::Ended
                } else {
                    Followed::NotRunning
                });
            }
            _ => {}
        }
    }
    Err("the log stream ended before the phase did".into())
}

/// Server-sent events, a line at a time: `event:` and `data:` fields, sent at
/// a blank line; comments (`:`, the keep-alives) are skipped.
#[derive(Default)]
pub struct Events {
    name: String,
    data: Vec<String>,
}

impl Events {
    /// The event this line completes, as its name and data.
    pub fn feed(&mut self, line: &str) -> Option<(String, String)> {
        if line.is_empty() {
            if self.data.is_empty() {
                self.name.clear();
                return None;
            }
            let name = std::mem::take(&mut self.name);
            let data = std::mem::take(&mut self.data).join("\n");
            return Some((
                if name.is_empty() {
                    "message".into()
                } else {
                    name
                },
                data,
            ));
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => self.name = value.to_owned(),
            "data" => self.data.push(value.to_owned()),
            _ => {}
        }
        None
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Lines(Vec<String>),
    End { running: bool },
}

#[derive(Deserialize)]
struct LinesData {
    lines: Vec<String>,
}

#[derive(Deserialize)]
struct EndData {
    running: bool,
}

pub fn parse(name: &str, data: &str) -> Option<Event> {
    match name {
        "lines" => serde_json::from_str::<LinesData>(data)
            .ok()
            .map(|d| Event::Lines(d.lines)),
        "end" => serde_json::from_str::<EndData>(data)
            .ok()
            .map(|d| Event::End { running: d.running }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KANIKO: &str =
        "\x1b[36mINFO\x1b[0m[0001] Retrieving image\n\x1b[31mERRO\x1b[0m[0002] failed";

    #[test]
    fn a_log_to_a_file_or_pipe_loses_its_colour_codes() {
        // A `Vec` isn't a terminal, as a file or pipe isn't.
        let mut out = printed(Vec::new());
        print_text(&mut out, KANIKO).unwrap();
        let got = String::from_utf8(out.into_inner()).unwrap();
        if std::env::var_os("CLICOLOR_FORCE").is_none() {
            assert_eq!(got, "INFO[0001] Retrieving image\nERRO[0002] failed\n");
        }
    }

    #[test]
    fn a_log_to_a_terminal_keeps_them() {
        let mut out = anstream::AutoStream::always_ansi(Vec::new());
        print_text(&mut out, KANIKO).unwrap();
        assert_eq!(
            String::from_utf8(out.into_inner()).unwrap(),
            format!("{KANIKO}\n")
        );

        let mut out = anstream::AutoStream::never(Vec::new());
        print_text(&mut out, "").unwrap();
        assert!(out.into_inner().is_empty(), "nothing for an empty log");
    }

    fn events(text: &str) -> Vec<Option<Event>> {
        let mut e = Events::default();
        text.lines()
            .filter_map(|l| e.feed(l))
            .map(|(name, data)| parse(&name, &data))
            .collect()
    }

    #[test]
    fn the_streams_events_parse() {
        let text = ": keep-alive\n\nevent: lines\ndata: {\"lines\":[\"Step 1/3\",\"a\\rb\"]}\n\n\
                    event: lines\ndata:{\"lines\":[]}\n\nevent: end\ndata: {\"running\":true}\n\n";
        assert_eq!(
            events(text),
            [
                Some(Event::Lines(vec!["Step 1/3".into(), "a\rb".into()])),
                Some(Event::Lines(vec![])),
                Some(Event::End { running: true })
            ]
        );
        assert_eq!(
            events("event: end\ndata: {\"running\":false}\n\n"),
            [Some(Event::End { running: false })]
        );
        assert_eq!(events("event: other\ndata: x\n\n"), [None]);
    }

    #[test]
    fn data_over_several_lines_is_joined() {
        let mut e = Events::default();
        assert_eq!(e.feed("data: a"), None);
        assert_eq!(e.feed("data: b"), None);
        assert_eq!(e.feed(""), Some(("message".into(), "a\nb".into())));
    }

    #[test]
    fn a_log_path_names_its_phase() {
        assert_eq!(
            path("c", "ll", 7, "validation"),
            "/courses/c/assignments/ll/builds/7/log?phase=validation"
        );
    }
}
