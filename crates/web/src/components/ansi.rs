//! Terminal colours in tool output (Kaniko, pip, apt, pytest…): SGR codes
//! (colours, bold, dim, italic, underline, reset) become styled spans, drawn
//! with the theme's tokens; every other escape sequence is dropped, never
//! shown. The text itself is kept as is, so selecting and copying gives it
//! without the codes.

use leptos::prelude::*;

const ESC: char = '\u{1b}';
/// The 8-bit form of `ESC [`.
const CSI: char = '\u{9b}';
const BEL: char = '\u{7}';
/// Longer parameters than this aren't a code anyone writes: dropped unread.
const MOST_PARAMS: usize = 64;

/// A colour as a tool asked for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Colour {
    /// One of the 16 named colours (bright ones are 8–15), drawn with the
    /// theme's tokens so they read in light and dark.
    Named(u8),
    /// A 256-colour palette entry past the named ones, or a truecolour.
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub fg: Option<Colour>,
    pub bg: Option<Colour>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
}

impl Style {
    /// pedagog.css's classes for the named colours and the attributes.
    fn class(&self) -> Option<String> {
        let mut c = Vec::new();
        if let Some(Colour::Named(n)) = self.fg {
            c.push(format!("a-fg{n}"));
        }
        if let Some(Colour::Named(n)) = self.bg {
            c.push(format!("a-bg{n}"));
        }
        for (on, name) in [
            (self.bold, "a-b"),
            (self.dim, "a-d"),
            (self.italic, "a-i"),
            (self.underline, "a-u"),
        ] {
            if on {
                c.push(name.to_owned());
            }
        }
        (!c.is_empty()).then(|| c.join(" "))
    }

    /// Exact colours, which no token stands for.
    fn inline(&self) -> Option<String> {
        let mut s = String::new();
        if let Some(Colour::Rgb(r, g, b)) = self.fg {
            s.push_str(&format!("color: rgb({r}, {g}, {b});"));
        }
        if let Some(Colour::Rgb(r, g, b)) = self.bg {
            s.push_str(&format!("background-color: rgb({r}, {g}, {b});"));
        }
        (!s.is_empty()).then_some(s)
    }
}

/// Text in one style.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub style: Style,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum State {
    #[default]
    Text,
    /// After `ESC`.
    Esc,
    /// In `ESC` intermediates (`ESC ( B`): dropped at their final byte.
    EscMore,
    /// In `ESC [`: its parameters, and whether it can still be an SGR code.
    Csi { params: String, sgr: bool },
    /// In a string (`ESC ]` OSC, `ESC P` DCS, …) until `BEL` or `ESC \`;
    /// `esc` after its `ESC`.
    Str { esc: bool },
}

/// Text with escape codes in, styled spans out. Keeps a style, and a code cut
/// short, from one `feed` to the next.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parser {
    style: Style,
    state: State,
}

impl Parser {
    /// `text`'s spans, appended to `out` (joined to its last span when the
    /// style is the same).
    pub fn feed(&mut self, text: &str, out: &mut Vec<Span>) {
        for c in text.chars() {
            self.step(c, out);
        }
    }

    fn step(&mut self, c: char, out: &mut Vec<Span>) {
        match &mut self.state {
            State::Text => match c {
                ESC => self.state = State::Esc,
                CSI => self.csi(),
                _ => push(out, self.style, c),
            },
            State::Esc => match c {
                '[' => self.csi(),
                ']' | 'P' | 'X' | '^' | '_' => self.state = State::Str { esc: false },
                ESC => {}
                ' '..='/' => self.state = State::EscMore,
                '0'..='~' => self.state = State::Text,
                _ => self.abort(c, out),
            },
            State::EscMore => match c {
                ' '..='/' => {}
                '0'..='~' => self.state = State::Text,
                _ => self.abort(c, out),
            },
            State::Csi { params, sgr } => match c {
                '0'..='9' | ';' | ':' if params.len() < MOST_PARAMS => params.push(c),
                // Private markers (`ESC [ ? 25 l`), intermediates, or too long.
                '0'..='?' | ' '..='/' => *sgr = false,
                '@'..='~' => {
                    if c == 'm' && *sgr {
                        let params = std::mem::take(params);
                        self.sgr(&params);
                    }
                    self.state = State::Text;
                }
                ESC => self.state = State::Esc,
                _ => self.abort(c, out),
            },
            State::Str { esc } => match c {
                BEL => self.state = State::Text,
                '\\' if *esc => self.state = State::Text,
                ESC => *esc = true,
                '\n' => self.abort(c, out),
                _ if *esc => {
                    // `ESC` ended the string and starts another sequence.
                    self.state = State::Esc;
                    self.step(c, out);
                }
                _ => {}
            },
        }
    }

    fn csi(&mut self) {
        self.state = State::Csi {
            params: String::new(),
            sgr: true,
        };
    }

    /// A sequence broken off by `c` (a newline, say): what was read of it is
    /// dropped and `c` is read as text.
    fn abort(&mut self, c: char, out: &mut Vec<Span>) {
        self.state = State::Text;
        self.step(c, out);
    }

    /// Apply `ESC [ params m`. Unknown codes are skipped; a malformed colour
    /// ends the sequence.
    fn sgr(&mut self, params: &str) {
        let codes: Vec<&str> = params.split(';').collect();
        let mut i = 0;
        while i < codes.len() {
            let code = codes[i];
            i += 1;
            if code.contains(':') {
                // ITU T.416's form: `38:5:n`, `38:2:r:g:b` or `38:2:space:r:g:b`.
                let parts: Vec<&str> = code.split(':').collect();
                let colour = match parts.as_slice() {
                    [_, "5", n] => num(n).map(indexed),
                    [_, "2", r, g, b] | [_, "2", _, r, g, b] => rgb(r, g, b),
                    _ => None,
                };
                match (parts[0], colour) {
                    ("38", Some(c)) => self.style.fg = Some(c),
                    ("48", Some(c)) => self.style.bg = Some(c),
                    _ => {}
                }
                continue;
            }
            let Some(n) = (if code.is_empty() { Some(0) } else { num(code) }) else {
                continue;
            };
            let s = &mut self.style;
            match n {
                0 => *s = Style::default(),
                1 => s.bold = true,
                2 => s.dim = true,
                3 => s.italic = true,
                4 => s.underline = true,
                22 => (s.bold, s.dim) = (false, false),
                23 => s.italic = false,
                24 => s.underline = false,
                30..=37 => s.fg = Some(Colour::Named(n - 30)),
                39 => s.fg = None,
                40..=47 => s.bg = Some(Colour::Named(n - 40)),
                49 => s.bg = None,
                90..=97 => s.fg = Some(Colour::Named(n - 90 + 8)),
                100..=107 => s.bg = Some(Colour::Named(n - 100 + 8)),
                38 | 48 => {
                    // `38;5;n` or `38;2;r;g;b`.
                    let colour = match codes.get(i).copied() {
                        Some("5") => {
                            i += 2;
                            codes.get(i - 1).and_then(|n| num(n)).map(indexed)
                        }
                        Some("2") => {
                            i += 4;
                            codes.get(i - 3..i).and_then(|c| rgb(c[0], c[1], c[2]))
                        }
                        _ => None,
                    };
                    let Some(c) = colour else { return };
                    if n == 38 {
                        s.fg = Some(c);
                    } else {
                        s.bg = Some(c);
                    }
                }
                _ => {}
            }
        }
    }
}

fn push(out: &mut Vec<Span>, style: Style, c: char) {
    match out.last_mut() {
        Some(last) if last.style == style => last.text.push(c),
        _ => out.push(Span {
            style,
            text: c.to_string(),
        }),
    }
}

fn num(s: &str) -> Option<u8> {
    s.parse().ok()
}

fn rgb(r: &str, g: &str, b: &str) -> Option<Colour> {
    Some(Colour::Rgb(num(r)?, num(g)?, num(b)?))
}

/// A 256-colour palette entry: the 16 named, a 6×6×6 cube, then 24 greys
/// (xterm's values).
fn indexed(n: u8) -> Colour {
    match n {
        0..=15 => Colour::Named(n),
        16..=231 => {
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            let n = n - 16;
            Colour::Rgb(level(n / 36), level(n / 6 % 6), level(n % 6))
        }
        _ => {
            let v = 8 + (n - 232) * 10;
            Colour::Rgb(v, v, v)
        }
    }
}

/// All of `text`, styled.
pub fn spans(text: &str) -> Vec<Span> {
    let mut out = Vec::new();
    Parser::default().feed(text, &mut out);
    out
}

/// `spans` without their first `n` lines.
pub fn drop_lines(spans: &[Span], n: usize) -> Vec<Span> {
    let mut left = n;
    let mut out = Vec::new();
    for (i, s) in spans.iter().enumerate() {
        if left == 0 {
            out.extend_from_slice(&spans[i..]);
            break;
        }
        let mut cut = None;
        for (at, _) in s.text.match_indices('\n') {
            left -= 1;
            if left == 0 {
                cut = Some(at + 1);
                break;
            }
        }
        if let Some(at) = cut
            && at < s.text.len()
        {
            out.push(Span {
                style: s.style,
                text: s.text[at..].to_owned(),
            });
        }
    }
    out
}

/// The spans' text, without styles.
#[cfg(test)]
pub fn plain(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

/// Spans as text, in `<span>`s where styled.
pub fn styled(spans: &[Span]) -> impl IntoView + use<> {
    spans
        .iter()
        .map(|s| {
            if s.style == Style::default() {
                s.text.clone().into_any()
            } else {
                view! { <span class=s.style.class() style=s.style.inline()>{s.text.clone()}</span> }
                    .into_any()
            }
        })
        .collect_view()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(style: Style, text: &str) -> Span {
        Span {
            style,
            text: text.to_owned(),
        }
    }

    fn fg(n: u8) -> Style {
        Style {
            fg: Some(Colour::Named(n)),
            ..Style::default()
        }
    }

    #[test]
    fn kaniko_s_level_is_coloured_and_the_rest_plain() {
        assert_eq!(
            spans("\x1b[36mINFO\x1b[0m[0001] Retrieving image manifest python:3.12\n"),
            [
                span(fg(6), "INFO"),
                span(
                    Style::default(),
                    "[0001] Retrieving image manifest python:3.12\n"
                ),
            ]
        );
        assert_eq!(spans("\x1b[37mDEBU\x1b[0m[0000] x")[0], span(fg(7), "DEBU"));
    }

    #[test]
    fn attributes_set_and_clear() {
        let bold_red = Style {
            fg: Some(Colour::Named(1)),
            bold: true,
            ..Style::default()
        };
        assert_eq!(
            spans("\x1b[1;31mFAILED\x1b[22m x\x1b[39m y\x1b[m z"),
            [
                span(bold_red, "FAILED"),
                span(fg(1), " x"),
                span(Style::default(), " y z"),
            ]
        );
        assert_eq!(spans("\x1b[92mok\x1b[0m")[0], span(fg(10), "ok"));
        assert_eq!(
            spans("\x1b[2;3;4;44mx")[0].style,
            Style {
                bg: Some(Colour::Named(4)),
                dim: true,
                italic: true,
                underline: true,
                ..Style::default()
            }
        );
    }

    #[test]
    fn extended_colours() {
        let style = |t: &str| spans(t)[0].style;
        assert_eq!(style("\x1b[38;5;196mx").fg, Some(Colour::Rgb(255, 0, 0)));
        assert_eq!(style("\x1b[38;5;9mx").fg, Some(Colour::Named(9)));
        assert_eq!(
            style("\x1b[48;5;244mx").bg,
            Some(Colour::Rgb(128, 128, 128))
        );
        assert_eq!(
            style("\x1b[38;2;10;20;30;1mx"),
            Style {
                fg: Some(Colour::Rgb(10, 20, 30)),
                bold: true,
                ..Style::default()
            }
        );
        assert_eq!(style("\x1b[38:2::1:2:3mx").fg, Some(Colour::Rgb(1, 2, 3)));
        assert_eq!(style("\x1b[38:2:1:2:3mx").fg, Some(Colour::Rgb(1, 2, 3)));
        assert_eq!(style("\x1b[48:5:16mx").bg, Some(Colour::Rgb(0, 0, 0)));
        // Malformed: what came before stays, nothing after applies.
        assert_eq!(
            style("\x1b[1;38;2;300;0;0;4mx"),
            Style {
                bold: true,
                ..Style::default()
            }
        );
        assert_eq!(spans("\x1b[38;5mx"), [span(Style::default(), "x")]);
    }

    #[test]
    fn a_code_cut_between_feeds_is_kept_for_the_next() {
        let mut p = Parser::default();
        let mut out = Vec::new();
        p.feed("a\x1b", &mut out);
        p.feed("[3", &mut out);
        p.feed("6mINFO\x1b[", &mut out);
        p.feed("0m b", &mut out);
        assert_eq!(
            out,
            [
                span(Style::default(), "a"),
                span(fg(6), "INFO"),
                span(Style::default(), " b"),
            ]
        );
    }

    #[test]
    fn other_sequences_are_dropped() {
        let text = |t: &str| plain(&spans(t));
        // Erase line, cursor moves, private modes (pip's and apt's progress).
        assert_eq!(text("\x1b[2K\x1b[1A\x1b[?25lprogress\x1b[?25h"), "progress");
        // A hyperlink (OSC 8) keeps its text; a title (OSC 0) ends with BEL.
        assert_eq!(
            text("\x1b]8;;https://x.org\x1b\\link\x1b]8;;\x1b\\ \x1b]0;title\x07done"),
            "link done"
        );
        // Charset and keypad selection, the 8-bit CSI, a DCS string.
        assert_eq!(text("\x1b(Ba\x1b=b\u{9b}31mc\x1bPq#0\x1b\\d"), "abcd");
        assert_eq!(spans("\u{9b}31mc")[0].style, fg(1));
        // A private-marked or intermediate `m` isn't SGR.
        assert_eq!(spans("\x1b[>4;2mx")[0].style, Style::default());
        // Cut short by a line's end: the newline is kept, nothing else.
        assert_eq!(text("a\x1b[31\nb\x1b]0;t\nc\x1b\nd"), "a\nb\nc\nd");
        // Too long to be real: dropped, the text after it kept.
        let long = format!("\x1b[{}mx", "1;".repeat(100));
        assert_eq!(spans(&long), [span(Style::default(), "x")]);
        assert!(!text("\x1b[31;9;5;7mx\x1b[0m").contains('\x1b'));
    }

    #[test]
    fn a_reset_at_the_end_of_a_line_leaves_the_next_plain() {
        let mut p = Parser::default();
        let mut out = Vec::new();
        p.feed("\x1b[32mPASSED\x1b[0m", &mut out);
        p.feed("\n", &mut out);
        p.feed("next", &mut out);
        assert_eq!(
            out,
            [span(fg(2), "PASSED"), span(Style::default(), "\nnext")]
        );
        // Without one, the colour goes on, as in a terminal.
        assert_eq!(spans("\x1b[33mwarn\nstill"), [span(fg(3), "warn\nstill")]);
    }

    #[test]
    fn lines_are_dropped_from_the_start() {
        let all = spans("\x1b[31ma\nb\x1b[0m\nc\nd");
        assert_eq!(drop_lines(&all, 0), all);
        assert_eq!(
            drop_lines(&all, 1),
            [span(fg(1), "b"), span(Style::default(), "\nc\nd")]
        );
        assert_eq!(drop_lines(&all, 2), [span(Style::default(), "c\nd")]);
        assert_eq!(drop_lines(&all, 4), Vec::<Span>::new());
    }

    #[test]
    fn classes_and_inline_colours() {
        let s = Style {
            fg: Some(Colour::Named(6)),
            bg: Some(Colour::Rgb(1, 2, 3)),
            bold: true,
            ..Style::default()
        };
        assert_eq!(s.class().as_deref(), Some("a-fg6 a-b"));
        assert_eq!(
            s.inline().as_deref(),
            Some("background-color: rgb(1, 2, 3);")
        );
        assert_eq!(Style::default().class(), None);
    }
}

#[cfg(all(test, target_arch = "wasm32"))]
mod browser {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    use super::*;
    use crate::testing::{all, mount, text};

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    fn colours_become_spans_and_the_text_stays_plain() {
        // Two chunks, the second code cut between them.
        let mut p = Parser::default();
        let mut s = Vec::new();
        p.feed(
            "\x1b[36mINFO\x1b[0m[0001] Retrieving image\n\x1b[38;5;1",
            &mut s,
        );
        p.feed(
            "96mred\x1b[0m \x1b[38;2;1;2;3mrgb\x1b[0m\x1b[2K\x1b]0;title\x07\x1b[?25l\n\
             \x1b[1;32mok\x1b[0m\nplain\n",
            &mut s,
        );
        let root = mount(move || view! { <pre class="code">{styled(&s)}</pre> });
        let shown = "INFO[0001] Retrieving image\nred rgb\nok\nplain\n";
        assert_eq!(text(&root, "pre.code"), shown, "no escape text");
        let coloured = all(&root, "pre.code span");
        assert_eq!(coloured.len(), 4);
        assert_eq!(coloured[0].class_name(), "a-fg6");
        assert_eq!(coloured[0].text_content().as_deref(), Some("INFO"));
        assert_eq!(
            coloured[1].get_attribute("style").as_deref(),
            Some("color: rgb(255, 0, 0);")
        );
        assert_eq!(coloured[1].text_content().as_deref(), Some("red"));
        assert_eq!(
            coloured[2].get_attribute("style").as_deref(),
            Some("color: rgb(1, 2, 3);")
        );
        assert_eq!(coloured[3].class_name(), "a-fg2 a-b");
        // Reset at the end of its line: the next is plain text, in no span.
        assert_eq!(coloured[3].text_content().as_deref(), Some("ok"));
    }

    /// `rgb(r, g, b)` or `rgba(…)`, as computed, in 0–1.
    fn channels(css: &str) -> [f64; 3] {
        let inner = css.trim_start_matches("rgba(").trim_start_matches("rgb(");
        let v: Vec<f64> = inner
            .trim_end_matches(')')
            .split(',')
            .map(|c| c.trim().parse::<f64>().expect(css) / 255.0)
            .collect();
        [v[0], v[1], v[2]]
    }

    /// WCAG's contrast ratio between two colours.
    fn contrast(a: &str, b: &str) -> f64 {
        let lum = |c: &str| {
            let [r, g, b] = channels(c).map(|v| {
                if v <= 0.039_28 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// Every named colour, in pedagog.css's light and dark themes, reads on a
    /// code box (WCAG AA, 4.5:1), and isn't the box's plain text colour
    /// (except the ones that stand for it).
    #[wasm_bindgen_test]
    async fn named_colours_read_in_light_and_dark() {
        let document = web_sys::window()
            .and_then(|w| w.document())
            .expect("a document");
        let line: String = (0..16)
            .map(|n| format!("<span class=\"a-fg{n}\">{n}</span>"))
            .collect();
        let frame = document.create_element("iframe").expect("an iframe");
        frame
            .set_attribute(
                "srcdoc",
                &format!(
                    "<style>{}</style><pre class=\"code\" id=\"light\">{line}</pre>\
                     <div class=\"dark\"><pre class=\"code\" id=\"dark\">{line}</pre></div>",
                    include_str!("../../style/pedagog.css")
                ),
            )
            .expect("the page");
        document
            .body()
            .expect("a body")
            .append_child(&frame)
            .expect("appended");
        let inner = || -> web_sys::Document {
            js_sys::Reflect::get(&frame, &"contentDocument".into())
                .expect("its document")
                .unchecked_into()
        };
        crate::testing::until("the frame's page", || {
            inner().ready_state() == "complete"
                && inner()
                    .query_selector("#dark span")
                    .ok()
                    .flatten()
                    .is_some()
        })
        .await;
        let inner = inner();
        let view = inner.default_view().expect("a window");
        let computed = |e: &web_sys::Element, p: &str| {
            view.get_computed_style(e)
                .ok()
                .flatten()
                .and_then(|s| s.get_property_value(p).ok())
                .unwrap_or_default()
        };
        for theme in ["light", "dark"] {
            let pre = inner
                .query_selector(&format!("#{theme}"))
                .ok()
                .flatten()
                .expect("the box");
            let (bg, plain) = (computed(&pre, "background-color"), computed(&pre, "color"));
            let spans = inner
                .query_selector_all(&format!("#{theme} span"))
                .expect("spans");
            for n in 0..spans.length() {
                let span: web_sys::Element = spans.item(n).unwrap().unchecked_into();
                let colour = computed(&span, "color");
                let ratio = contrast(&colour, &bg);
                assert!(
                    ratio >= 4.5,
                    "{theme} a-fg{n}: {colour} on {bg} is {ratio:.2}:1"
                );
                if ![0, 15].contains(&n) {
                    assert_ne!(colour, plain, "{theme} a-fg{n} is coloured");
                }
            }
        }
        frame.remove();
    }
}
