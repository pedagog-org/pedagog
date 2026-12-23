//! Terminal records: an attempt's terminals (each opened through `pedagog
//! shell`), the commands typed in them and their output, and the programs run
//! outside a terminal (the daemon's samples of the process list). It's a
//! best-effort record, not proctoring.
//!
//! Output past the attempt's `terminal_output_limit` keeps its first and
//! last [`EDGE`] bytes, with the gap marked; commands and programs are always
//! kept.

use serde::{Deserialize, Serialize};

/// The output kept at each end past the limit (at most half the limit).
pub const EDGE: u64 = 1_000_000;

/// The most distinct programs run outside a terminal a record lists.
pub const MOST_OUTSIDE: usize = 5_000;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalRecord {
    pub terminals: Vec<Terminal>,
    /// In the order they ran.
    pub commands: Vec<TypedCommand>,
    /// In the order it came; past the limit, the head, then the tail.
    pub output: Vec<Chunk>,
    #[serde(default)]
    pub gap: Option<Gap>,
    /// All the output seen, kept or not.
    pub output_bytes: u64,
    /// Programs run outside a terminal, one entry per command line.
    #[serde(default)]
    pub outside: Vec<Outside>,
    /// Command lines left out past [`MOST_OUTSIDE`].
    #[serde(default)]
    pub outside_left_out: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Terminal {
    pub id: u32,
    /// `Terminal 3`.
    pub label: String,
    /// What it was started to run (`-c`: a task's, a debugger's); `None`
    /// for a shell the student types in.
    #[serde(default)]
    pub command: Option<String>,
    /// RFC 3339, the server's time.
    pub opened_at: String,
    #[serde(default)]
    pub closed_at: Option<String>,
    #[serde(default)]
    pub exit: Option<i32>,
}

/// A command line typed in a terminal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypedCommand {
    pub terminal: u32,
    pub at: String,
    pub line: String,
}

/// Output from one terminal, as it came.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chunk {
    pub terminal: u32,
    pub at: String,
    pub text: String,
}

/// The output left out past the limit: it goes before `output[at]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gap {
    pub at: usize,
    pub bytes: u64,
    /// When the first and last output left out came.
    pub from: String,
    pub to: String,
}

/// A program run outside any recorded terminal: its command line, when it
/// first and last started, and how many times.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outside {
    pub command: String,
    pub first_at: String,
    pub last_at: String,
    pub runs: u32,
}

fn bytes(chunks: &[Chunk]) -> u64 {
    chunks.iter().map(|c| c.text.len() as u64).sum()
}

/// The largest char boundary at or below `i`.
fn floor(text: &str, mut i: usize) -> usize {
    i = i.min(text.len());
    while !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

impl TerminalRecord {
    /// The output kept.
    pub fn kept_bytes(&self) -> u64 {
        bytes(&self.output)
    }

    /// The next terminal's id.
    pub fn next_id(&self) -> u32 {
        self.terminals.iter().map(|t| t.id).max().unwrap_or(0) + 1
    }

    /// Add `text` from `terminal` at `at`, keeping at most `limit` bytes of
    /// output (past it, the first and last [`EDGE`]).
    pub fn add_output(&mut self, terminal: u32, at: &str, text: &str, limit: u64) {
        if text.is_empty() {
            return;
        }
        self.output_bytes += text.len() as u64;
        match self.output.last_mut() {
            Some(last) if last.terminal == terminal && last.at == at => last.text.push_str(text),
            _ => self.output.push(Chunk {
                terminal,
                at: at.to_owned(),
                text: text.to_owned(),
            }),
        }
        let edge = EDGE.min(limit / 2);
        if self.gap.is_none() && self.kept_bytes() > limit {
            let head = self.head(edge);
            self.gap = Some(Gap {
                at: head,
                bytes: 0,
                from: self.output[head].at.clone(),
                to: self.output[head].at.clone(),
            });
        }
        if let Some(at) = self.gap.as_ref().map(|g| g.at) {
            self.trim_tail(at, edge);
        }
    }

    /// Cut the output to its first `edge` bytes and what follows: the index
    /// of the first chunk past the head.
    fn head(&mut self, edge: u64) -> usize {
        let mut kept = 0u64;
        for i in 0..self.output.len() {
            let len = self.output[i].text.len() as u64;
            if kept + len <= edge {
                kept += len;
                continue;
            }
            let cut = floor(&self.output[i].text, (edge - kept) as usize);
            if cut == 0 {
                return i;
            }
            let rest = self.output[i].text.split_off(cut);
            let chunk = Chunk {
                text: rest,
                ..self.output[i].clone()
            };
            self.output.insert(i + 1, chunk);
            return i + 1;
        }
        self.output.len()
    }

    /// Drop output after the head (from `at`) until the tail is `edge` bytes.
    fn trim_tail(&mut self, at: usize, edge: u64) {
        let mut over = bytes(&self.output[at..]).saturating_sub(edge);
        while over > 0 && at < self.output.len() {
            let first = &mut self.output[at];
            let len = first.text.len() as u64;
            let dropped = if len <= over {
                let gone = self.output.remove(at);
                self.note_dropped(&gone.at, len);
                len
            } else {
                let cut = floor(&first.text, over as usize);
                let cut = if cut == 0 {
                    // Never leave half a character: drop it whole.
                    first.text.chars().next().map_or(0, char::len_utf8)
                } else {
                    cut
                };
                first.text.drain(..cut);
                let when = first.at.clone();
                self.note_dropped(&when, cut as u64);
                cut as u64
            };
            over = over.saturating_sub(dropped);
        }
    }

    fn note_dropped(&mut self, when: &str, bytes: u64) {
        if let Some(g) = self.gap.as_mut() {
            if g.bytes == 0 {
                g.from = when.to_owned();
            }
            g.bytes += bytes;
            g.to = when.to_owned();
        }
    }

    /// A program run outside a terminal, started at `at`.
    pub fn add_outside(&mut self, command: &str, at: &str) {
        if let Some(o) = self.outside.iter_mut().find(|o| o.command == command) {
            o.runs = o.runs.saturating_add(1);
            o.last_at = at.to_owned();
            return;
        }
        if self.outside.len() >= MOST_OUTSIDE {
            self.outside_left_out += 1;
            return;
        }
        self.outside.push(Outside {
            command: command.to_owned(),
            first_at: at.to_owned(),
            last_at: at.to_owned(),
            runs: 1,
        });
    }

    /// `other`'s terminals, commands, output and programs after this
    /// record's, its terminals renumbered after these; the new ids by old.
    pub fn append(&mut self, other: TerminalRecord, limit: u64) -> Vec<(u32, u32)> {
        let offset = self.next_id() - 1;
        let renumbered: Vec<(u32, u32)> = other
            .terminals
            .iter()
            .map(|t| (t.id, t.id + offset))
            .collect();
        self.terminals
            .extend(other.terminals.into_iter().map(|t| Terminal {
                id: t.id + offset,
                ..t
            }));
        self.commands
            .extend(other.commands.into_iter().map(|c| TypedCommand {
                terminal: c.terminal + offset,
                ..c
            }));
        let other_outside_left_out = other.outside_left_out;
        let cut = other.gap.as_ref().map_or(other.output.len(), |g| g.at);
        let mut output = other.output;
        let tail = output.split_off(cut.min(output.len()));
        for c in output {
            self.add_output(c.terminal + offset, &c.at, &c.text, limit);
        }
        // Output the other record left out stays left out, where it was.
        if let Some(g) = other.gap {
            self.output_bytes += g.bytes;
            match self.gap.as_mut() {
                Some(mine) => {
                    mine.bytes += g.bytes;
                    mine.to = g.to;
                }
                None => {
                    // The head past this limit's edge goes in the gap too.
                    let at = self.head(EDGE.min(limit / 2));
                    let over: Vec<Chunk> = self.output.drain(at..).collect();
                    self.gap = Some(Gap {
                        at,
                        bytes: g.bytes + bytes(&over),
                        from: over.first().map_or(g.from, |c| c.at.clone()),
                        to: g.to,
                    });
                }
            }
        }
        for c in tail {
            self.add_output(c.terminal + offset, &c.at, &c.text, limit);
        }
        for o in other.outside {
            let full = self.outside.len() >= MOST_OUTSIDE;
            match self.outside.iter_mut().find(|m| m.command == o.command) {
                Some(m) => {
                    m.runs = m.runs.saturating_add(o.runs);
                    m.last_at = o.last_at;
                }
                None if full => self.outside_left_out += 1,
                None => self.outside.push(o),
            }
        }
        self.outside_left_out += other_outside_left_out;
        renumbered
    }

    /// The record as text for people: terminals, commands, output (escape
    /// codes removed) and programs outside a terminal.
    pub fn text(&self) -> String {
        let mut out = String::from(
            "Terminal record: every terminal's commands and output, and programs run \
             outside a terminal.\nIt's a best-effort record, not proctoring. Times are UTC.\n",
        );
        out.push_str("\nTerminals\n");
        if self.terminals.is_empty() {
            out.push_str("  none\n");
        }
        for t in &self.terminals {
            out.push_str(&format!("  {}, opened {}", t.label, when(&t.opened_at)));
            if let Some(c) = &t.closed_at {
                out.push_str(&format!(", closed {}", when(c)));
            }
            if let Some(e) = t.exit {
                out.push_str(&format!(" (exit {e})"));
            }
            if let Some(c) = &t.command {
                out.push_str(&format!(": ran {c}"));
            }
            out.push('\n');
        }
        out.push_str("\nCommands\n");
        if self.commands.is_empty() {
            out.push_str("  none\n");
        }
        for c in &self.commands {
            out.push_str(&format!(
                "  {}  {}  $ {}\n",
                when(&c.at),
                self.label(c.terminal),
                c.line.replace('\n', "\n      ")
            ));
        }
        out.push_str("\nOutput\n");
        let mut i = 0;
        while i <= self.output.len() {
            if let Some(g) = self.gap.as_ref().filter(|g| g.at == i) {
                out.push_str(&format!(
                    "\n--- {} of output left out (past the limit){} ---\n",
                    crate::snapshot::spoken_size(g.bytes),
                    if g.from.is_empty() {
                        String::new()
                    } else {
                        format!(", {} to {}", when(&g.from), when(&g.to))
                    }
                ));
            }
            let Some(first) = self.output.get(i) else {
                break;
            };
            let mut j = i;
            let mut text = String::new();
            while let Some(c) = self.output.get(j) {
                let gap_here = self.gap.as_ref().is_some_and(|g| g.at == j && j > i);
                if c.terminal != first.terminal || gap_here {
                    break;
                }
                text.push_str(&c.text);
                j += 1;
            }
            out.push_str(&format!(
                "\n--- {}, {} ---\n",
                self.label(first.terminal),
                when(&first.at)
            ));
            let plain = plain(&text);
            out.push_str(&plain);
            if !plain.ends_with('\n') {
                out.push('\n');
            }
            i = j;
        }
        out.push_str("\nPrograms run outside a terminal\n");
        if self.outside.is_empty() {
            out.push_str("  none\n");
        }
        for o in &self.outside {
            out.push_str(&format!("  {}  {}", when(&o.first_at), o.command));
            if o.runs > 1 {
                out.push_str(&format!(" ({} runs, last {})", o.runs, when(&o.last_at)));
            }
            out.push('\n');
        }
        if self.outside_left_out > 0 {
            out.push_str(&format!("  and {} more left out\n", self.outside_left_out));
        }
        out
    }

    fn label(&self, id: u32) -> String {
        self.terminals
            .iter()
            .find(|t| t.id == id)
            .map_or_else(|| format!("Terminal {id}"), |t| t.label.clone())
    }
}

/// `2026-12-21T10:00:05.123Z` as `2026-12-21 10:00:05`.
fn when(at: &str) -> String {
    at.chars()
        .take(19)
        .map(|c| if c == 'T' { ' ' } else { c })
        .collect()
}

/// Terminal output without its escape codes: colours, cursor moves and
/// titles go, a backspace takes back a character, and a carriage return
/// that isn't before a newline starts a new line.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('\x40'..='\x7e').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']' | 'P' | '_' | '^') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some('(' | ')' | '#' | '%') => {
                    chars.next();
                }
                _ => {}
            },
            '\r' => {
                if chars.peek() != Some(&'\n') && !out.ends_with('\n') && !out.is_empty() {
                    out.push('\n');
                }
            }
            '\x08' => {
                if !out.ends_with('\n') {
                    out.pop();
                }
            }
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: u32) -> String {
        format!("2026-12-21T10:{:02}:{:02}Z", s / 60, s % 60)
    }

    #[test]
    fn output_under_the_limit_is_kept_whole_and_merged_by_terminal_and_time() {
        let mut r = TerminalRecord::default();
        r.add_output(1, &at(1), "a", 100);
        r.add_output(1, &at(1), "b", 100);
        r.add_output(2, &at(1), "c", 100);
        r.add_output(1, &at(2), "d", 100);
        let texts: Vec<_> = r.output.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["ab", "c", "d"]);
        assert_eq!((r.output_bytes, r.kept_bytes()), (4, 4));
        assert_eq!(r.gap, None);
    }

    #[test]
    fn past_the_limit_the_head_and_tail_are_kept_and_the_gap_marked() {
        let limit = 10 * EDGE;
        let mut r = TerminalRecord::default();
        let line = "x".repeat(999) + "\n";
        let mut sent = 0u64;
        let mut s = 0;
        while sent <= 15 * EDGE {
            // Two terminals at once, each line its own time.
            r.add_output(1 + s % 2, &at(s), &line, limit);
            sent += line.len() as u64;
            s += 1;
        }
        r.add_output(1, &at(s), "the end\n", limit);
        sent += 8;
        let gap = r.gap.clone().unwrap();
        assert_eq!(r.output_bytes, sent);
        assert_eq!(bytes(&r.output[..gap.at]), EDGE, "the first megabyte");
        assert_eq!(bytes(&r.output[gap.at..]), EDGE, "the last megabyte");
        assert_eq!(gap.bytes + 2 * EDGE, sent, "the gap is all the rest");
        assert_eq!(r.output[0].at, at(0), "the head starts at the start");
        assert_eq!(r.output.last().unwrap().text, "the end\n");
        assert_eq!(gap.from, at(1_000), "right after the head");
        let text = r.text();
        assert!(
            text.contains("of output left out (past the limit)"),
            "{}",
            &text[..300]
        );
    }

    #[test]
    fn a_small_limit_keeps_half_at_each_end() {
        let mut r = TerminalRecord::default();
        for s in 0..10 {
            r.add_output(1, &at(s), "0123456789", 40);
        }
        let gap = r.gap.clone().unwrap();
        assert_eq!(bytes(&r.output[..gap.at]), 20);
        assert_eq!(bytes(&r.output[gap.at..]), 20);
        assert_eq!(gap.bytes, 60);
    }

    #[test]
    fn the_cut_never_splits_a_character() {
        let mut r = TerminalRecord::default();
        for s in 0..20 {
            r.add_output(1, &at(s), "ééééé", 30);
        }
        assert!(r.kept_bytes() <= 30);
        assert_eq!(r.gap.as_ref().unwrap().bytes + r.kept_bytes(), 200);
    }

    #[test]
    fn programs_outside_are_listed_once_per_command_line() {
        let mut r = TerminalRecord::default();
        r.add_outside("python -m pytest", &at(1));
        r.add_outside("git status", &at(2));
        r.add_outside("python -m pytest", &at(3));
        assert_eq!(r.outside.len(), 2);
        assert_eq!(
            (r.outside[0].runs, r.outside[0].last_at.as_str()),
            (2, at(3).as_str())
        );
    }

    #[test]
    fn a_later_pods_record_follows_the_earlier_with_its_terminals_renumbered() {
        let mut earlier = TerminalRecord::default();
        earlier.terminals.push(Terminal {
            id: 1,
            label: "Terminal 1".into(),
            command: None,
            opened_at: at(0),
            closed_at: None,
            exit: None,
        });
        earlier.add_output(1, &at(1), "before\n", 100);
        let mut later = TerminalRecord::default();
        later.terminals.push(Terminal {
            id: 1,
            label: "Terminal 1".into(),
            command: None,
            opened_at: at(5),
            closed_at: None,
            exit: None,
        });
        later.commands.push(TypedCommand {
            terminal: 1,
            at: at(6),
            line: "ls".into(),
        });
        later.add_output(1, &at(6), "after\n", 100);
        let moved = earlier.append(later, 100);
        assert_eq!(moved, [(1, 2)]);
        assert_eq!(earlier.terminals[1].id, 2);
        assert_eq!(earlier.commands[0].terminal, 2);
        assert_eq!(earlier.output[1].terminal, 2);
        assert_eq!(earlier.output_bytes, 13);
    }

    #[test]
    fn a_record_capped_again_keeps_its_gap_where_it_was() {
        let mut r = TerminalRecord::default();
        for s in 0..10 {
            r.add_output(1, &at(s), "0123456789", 40);
        }
        let mut again = TerminalRecord::default();
        again.append(r.clone(), 40);
        assert_eq!(again, r, "the same limit: the same record");
        let mut bigger = TerminalRecord::default();
        bigger.append(r.clone(), 1000);
        assert_eq!(bigger, r, "a bigger limit can't bring the gap back");
        let mut smaller = TerminalRecord::default();
        smaller.append(r.clone(), 20);
        let gap = smaller.gap.clone().unwrap();
        assert!(smaller.kept_bytes() <= 20);
        assert_eq!(gap.bytes + smaller.kept_bytes(), 100);
        assert_eq!(smaller.output_bytes, 100);
    }

    #[test]
    fn escape_codes_are_removed_for_people() {
        let raw = "\x1b[1;32mok\x1b[0m\r\n\x1b]0;title\x07abc\x08d\rprogress\r\n";
        assert_eq!(plain(raw), "ok\nabd\nprogress\n");
    }

    #[test]
    fn the_text_has_each_part() {
        let mut r = TerminalRecord::default();
        r.terminals.push(Terminal {
            id: 1,
            label: "Terminal 1".into(),
            command: Some("pytest -q".into()),
            opened_at: "2026-12-21T10:00:00.500Z".into(),
            closed_at: Some(at(9)),
            exit: Some(1),
        });
        r.commands.push(TypedCommand {
            terminal: 1,
            at: at(1),
            line: "echo hi".into(),
        });
        r.add_output(1, &at(1), "hi\r\n", 100);
        r.add_outside("python -m pytest", &at(2));
        let text = r.text();
        for want in [
            "Terminal 1, opened 2026-12-21 10:00:00, closed 2026-12-21 10:00:09 (exit 1): ran pytest -q",
            "2026-12-21 10:00:01  Terminal 1  $ echo hi",
            "--- Terminal 1, 2026-12-21 10:00:01 ---\nhi\n",
            "2026-12-21 10:00:02  python -m pytest",
        ] {
            assert!(text.contains(want), "{want:?} in\n{text}");
        }
    }
}
