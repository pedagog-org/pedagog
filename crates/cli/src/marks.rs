//! A recorded terminal's output as it comes from bash: the command lines its
//! PS0 hook marks (a private escape code, taken out before anyone sees it),
//! and the rest as text, never cut inside a character.

use std::collections::HashMap;

/// `ESC ] 6973 ;` then the shell's pid, `;`, the line's history number, `;`,
/// the line, and `BEL`: a shell started in the terminal marks its own.
pub const MARK: &[u8] = b"\x1b]6973;";
const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
/// Longer than this, it isn't one of ours: it goes out as it came.
const MAX_MARK: usize = 64 * 1024;

/// What a piece of output held.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Split {
    /// The output without the marks.
    pub output: Vec<u8>,
    /// The command lines marked, each once.
    pub commands: Vec<String>,
}

/// Takes the marks out of a terminal's output, across reads.
#[derive(Debug, Default)]
pub struct Marks {
    /// Bytes that may begin a mark.
    pending: Vec<u8>,
    /// A mark's body so far.
    inside: Option<Vec<u8>>,
    /// Each shell's last line's history number: bash marks the last line
    /// again when it doesn't save one (an empty line, history off).
    last: HashMap<u32, u64>,
}

impl Marks {
    pub fn feed(&mut self, bytes: &[u8]) -> Split {
        let mut out = Split::default();
        for &b in bytes {
            if let Some(body) = &mut self.inside {
                if b == BEL {
                    let body = std::mem::take(body);
                    self.inside = None;
                    if let Some(line) = self.command(&body) {
                        out.commands.push(line);
                    }
                } else if body.len() >= MAX_MARK {
                    out.output.extend_from_slice(MARK);
                    out.output.append(body);
                    out.output.push(b);
                    self.inside = None;
                } else {
                    body.push(b);
                }
                continue;
            }
            if self.pending.is_empty() && b != ESC {
                out.output.push(b);
                continue;
            }
            self.pending.push(b);
            if self.pending == MARK {
                self.pending.clear();
                self.inside = Some(Vec::new());
            } else if !MARK.starts_with(&self.pending) {
                // Not a mark: all of it goes out, but an ESC may begin one.
                let keep = usize::from(b == ESC);
                let n = self.pending.len() - keep;
                out.output.extend(self.pending.drain(..n));
            }
        }
        out
    }

    /// Nothing more came for a while: what was held in case it began a mark.
    pub fn idle(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pending)
    }

    fn command(&mut self, body: &[u8]) -> Option<String> {
        let text = String::from_utf8_lossy(body).replace("\r\n", "\n");
        let (shell, rest) = text.split_once(';')?;
        let (number, line) = rest.split_once(';')?;
        let number = number.parse::<u64>().ok()?;
        if self.last.insert(shell.parse().ok()?, number) == Some(number) {
            return None;
        }
        Some(line.trim_end_matches('\n').to_owned())
    }
}

/// Output bytes as text: a character cut between reads waits for its rest.
#[derive(Debug, Default)]
pub struct Utf8 {
    carry: Vec<u8>,
}

impl Utf8 {
    pub fn text(&mut self, bytes: &[u8]) -> String {
        let mut all = std::mem::take(&mut self.carry);
        all.extend_from_slice(bytes);
        let cut = incomplete_from(&all);
        self.carry = all.split_off(cut);
        String::from_utf8_lossy(&all).into_owned()
    }
}

/// Where a character still missing bytes begins at the end, else the length.
fn incomplete_from(bytes: &[u8]) -> usize {
    let len = bytes.len();
    for i in (len.saturating_sub(3)..len).rev() {
        let b = bytes[i];
        if b & 0xc0 == 0x80 {
            continue;
        }
        let needs = match b {
            0xf8.. => 1,
            0xf0.. => 4,
            0xe0.. => 3,
            0xc0.. => 2,
            _ => 1,
        };
        return if len - i < needs { i } else { len };
    }
    len
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(n: u64, line: &str) -> Vec<u8> {
        mark_from(40, n, line)
    }

    fn mark_from(shell: u32, n: u64, line: &str) -> Vec<u8> {
        let mut m = MARK.to_vec();
        m.extend_from_slice(format!("{shell};{n};{line}").as_bytes());
        m.push(BEL);
        m
    }

    #[test]
    fn marks_are_taken_out_and_their_lines_kept() {
        let mut m = Marks::default();
        let mut bytes = b"$ ls\r\n".to_vec();
        bytes.extend(mark(7, "ls"));
        bytes.extend_from_slice(b"a.py\r\n");
        let split = m.feed(&bytes);
        assert_eq!(split.output, b"$ ls\r\na.py\r\n");
        assert_eq!(split.commands, ["ls"]);
    }

    #[test]
    fn a_mark_cut_between_reads_is_still_found() {
        let mut m = Marks::default();
        let bytes = [b"x".to_vec(), mark(1, "echo hi"), b"hi\r\n".to_vec()].concat();
        let mut output = Vec::new();
        let mut commands = Vec::new();
        for piece in bytes.chunks(3) {
            let split = m.feed(piece);
            output.extend(split.output);
            commands.extend(split.commands);
        }
        assert_eq!(output, b"xhi\r\n");
        assert_eq!(commands, ["echo hi"]);
    }

    #[test]
    fn other_escape_codes_go_through() {
        let mut m = Marks::default();
        // Colours, VS Code's own marks, a lone ESC before a mark.
        let codes = b"\x1b[31mred\x1b[0m \x1b]633;A\x07\x1b\x1b]69x".to_vec();
        let split = m.feed(&codes);
        assert_eq!(split.output, codes);
        assert!(split.commands.is_empty());
        let split = m.feed(b"\x1b]697");
        assert!(split.output.is_empty(), "held: it may be a mark");
        assert_eq!(m.idle(), b"\x1b]697");
    }

    #[test]
    fn a_line_marked_again_counts_once_and_multiline_lines_keep_their_newlines() {
        let mut m = Marks::default();
        let bytes = [
            mark(3, "make"),
            mark(3, "make"),
            mark(4, "for f in *\r\ndo echo $f\r\ndone"),
            mark(5, "make"),
        ]
        .concat();
        assert_eq!(
            m.feed(&bytes).commands,
            ["make", "for f in *\ndo echo $f\ndone", "make"]
        );
    }

    #[test]
    fn a_shell_started_in_the_terminal_numbers_its_own_lines() {
        let mut m = Marks::default();
        let bytes = [
            mark_from(40, 12, "bash"),
            mark_from(41, 12, "ls"),
            mark_from(41, 12, "ls"),
            mark_from(41, 13, "exit"),
            mark_from(40, 12, "bash"),
            mark_from(40, 13, "date"),
        ]
        .concat();
        assert_eq!(m.feed(&bytes).commands, ["bash", "ls", "exit", "date"]);
    }

    #[test]
    fn something_too_long_to_be_a_mark_goes_out_as_it_came() {
        let mut m = Marks::default();
        let mut bytes = MARK.to_vec();
        bytes.extend(std::iter::repeat_n(b'x', MAX_MARK + 10));
        let split = m.feed(&bytes);
        assert_eq!(split.output, bytes);
        assert!(split.commands.is_empty());
    }

    #[test]
    fn a_character_cut_between_reads_waits_for_its_rest() {
        let mut u = Utf8::default();
        let text = "é→😀";
        let bytes = text.as_bytes();
        let mut out = String::new();
        for piece in bytes.chunks(1) {
            out.push_str(&u.text(piece));
        }
        assert_eq!(out, text);
        assert_eq!(u.text(b"ok\xff"), "ok\u{fffd}", "a bad byte isn't held");
    }
}
