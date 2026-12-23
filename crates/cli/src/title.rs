//! The wrapper's own command line, renamed to what runs in its terminal
//! (`bash`, `python3`), as PostgreSQL and nginx rename theirs. VS Code takes
//! a terminal's tab title and shell type from the command line of the
//! foreground process in the terminal it opened: node-pty reads
//! `/proc/<tcgetpgrp>/cmdline` up to its first NUL. In a recorded terminal
//! that's the wrapper, so it shows what bash's terminal has in front.
//!
//! The command line is the process's own memory, between `arg_start` and
//! `arg_end` in `/proc/self/stat`; it's written through `/proc/self/mem`,
//! which needs no `unsafe` (Rust doesn't expose `argv`'s memory) and can't
//! write past it. Its last byte stays NUL, so the kernel reads no further.

use std::fs::OpenOptions;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::OwnedFd;

/// The command line's place in memory, and what it shows.
#[derive(Debug)]
pub struct Title {
    at: u64,
    room: usize,
    original: Vec<u8>,
    shown: Vec<u8>,
}

impl Title {
    /// This process's, on Linux.
    pub fn mine() -> Option<Self> {
        let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
        let (at, room) = place(&stat)?;
        let mut original = vec![0; room];
        let mut mem = std::fs::File::open("/proc/self/mem").ok()?;
        mem.seek(SeekFrom::Start(at)).ok()?;
        mem.read_exact(&mut original).ok()?;
        Some(Title {
            at,
            room,
            original,
            shown: Vec::new(),
        })
    }

    /// Show `name`, if it isn't already.
    pub fn show(&mut self, name: &[u8]) -> io::Result<()> {
        let name = fit(name, self.room);
        if name == self.shown {
            return Ok(());
        }
        let mut all = name.clone();
        all.resize(self.room, 0);
        self.write(&all)?;
        self.shown = name;
        Ok(())
    }

    fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let mut mem = OpenOptions::new().write(true).open("/proc/self/mem")?;
        mem.seek(SeekFrom::Start(self.at))?;
        mem.write_all(bytes)
    }
}

impl Drop for Title {
    fn drop(&mut self) {
        let _ = self.write(&self.original);
    }
}

/// Where the command line is (`arg_start`, fields 48 and 49 of
/// `/proc/<pid>/stat`) and how long.
fn place(stat: &str) -> Option<(u64, usize)> {
    let after = stat.get(stat.rfind(')')? + 1..)?;
    let fields: Vec<&str> = after.split_whitespace().collect();
    let start: u64 = fields.get(45)?.parse().ok()?;
    let end: u64 = fields.get(46)?.parse().ok()?;
    let room = usize::try_from(end.checked_sub(start)?).ok()?;
    (room > 1).then_some((start, room))
}

/// `name` in `room` bytes with a NUL after it. A path too long shows its
/// last part, which is all VS Code shows of a path.
fn fit(name: &[u8], room: usize) -> Vec<u8> {
    let most = room.saturating_sub(1);
    if name.len() <= most {
        return name.to_vec();
    }
    let last = name.rsplit(|b| *b == b'/').next().unwrap_or(name);
    last[..last.len().min(most)].to_vec()
}

/// The program in front in terminal `main` (its foreground process group's
/// leader): its command line's first part.
pub fn foreground(main: &OwnedFd) -> Option<Vec<u8>> {
    let group = rustix::termios::tcgetpgrp(main).ok()?;
    let cmdline = std::fs::read(format!("/proc/{}/cmdline", group.as_raw_nonzero())).ok()?;
    let first = cmdline.split(|b| *b == 0).next()?;
    (!first.is_empty()).then(|| first.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_s_place_is_read_from_stat() {
        let mut stat = "42 (pedagog (x)) S".to_owned();
        for n in 4..=52 {
            stat.push_str(&format!(
                " {}",
                if n == 48 {
                    1000
                } else if n == 49 {
                    1031
                } else {
                    n
                }
            ));
        }
        assert_eq!(place(&stat), Some((1000, 31)));
        assert_eq!(place("42 (x) S 1 2"), None);
    }

    #[test]
    fn a_name_too_long_shows_its_last_part() {
        assert_eq!(fit(b"bash", 31), b"bash");
        assert_eq!(fit(b"/bin/bash", 10), b"/bin/bash");
        assert_eq!(
            fit(b"/home/student/workspace/.venv/bin/python", 31),
            b"python"
        );
        assert_eq!(fit(b"a-very-long-program-name", 8), b"a-very-");
    }
}
