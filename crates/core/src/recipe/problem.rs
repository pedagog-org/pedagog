//! Messages for a file that doesn't parse, written like rustc's: what's wrong,
//! where, and how to fix it. Deserializers return [`problem`] text; serde_yaml
//! adds the path and location, and [`ParseError`] lays them out.

use std::fmt::Write;

/// Separates a problem from its fix inside one serde error message.
const HELP: &str = "\nhelp: ";

/// A deserializer's error: the problem, and the fix shown as `help:`.
pub(crate) fn problem(message: &str, help: &str) -> String {
    format!("{message}{HELP}{help}")
}

/// The candidate a mistyped `word` most likely meant, if any is close.
pub(crate) fn closest<'a>(word: &str, candidates: &[&'a str]) -> Option<&'a str> {
    candidates
        .iter()
        .map(|c| (distance(word, c), *c))
        .filter(|(d, c)| *d <= (c.len() / 3).max(1))
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let here = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != *cb))
                .min(row[j] + 1)
                .min(here + 1);
            prev = here;
        }
    }
    row[b.len()]
}

/// Deserializes any YAML value and hands it to `check`. Its error is raised
/// inside the value's own visitor, so serde_yaml reports that value's path and
/// location rather than its parent's.
pub(crate) fn checked<'de, D, T, F>(deserializer: D, check: F) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    F: FnOnce(serde_yaml::Value) -> Result<T, String>,
{
    use serde::Deserialize;
    use serde::de::{self, value::MapAccessDeserializer, value::SeqAccessDeserializer};
    use serde_yaml::Value;

    struct Checked<F>(F);

    impl<'de, T, F: FnOnce(Value) -> Result<T, String>> de::Visitor<'de> for Checked<F> {
        type Value = T;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a YAML value")
        }

        fn visit_bool<E: de::Error>(self, v: bool) -> Result<T, E> {
            (self.0)(Value::Bool(v)).map_err(E::custom)
        }

        fn visit_i64<E: de::Error>(self, v: i64) -> Result<T, E> {
            (self.0)(Value::Number(v.into())).map_err(E::custom)
        }

        fn visit_u64<E: de::Error>(self, v: u64) -> Result<T, E> {
            (self.0)(Value::Number(v.into())).map_err(E::custom)
        }

        fn visit_f64<E: de::Error>(self, v: f64) -> Result<T, E> {
            (self.0)(Value::Number(v.into())).map_err(E::custom)
        }

        fn visit_str<E: de::Error>(self, v: &str) -> Result<T, E> {
            (self.0)(Value::String(v.to_owned())).map_err(E::custom)
        }

        fn visit_unit<E: de::Error>(self) -> Result<T, E> {
            (self.0)(Value::Null).map_err(E::custom)
        }

        fn visit_none<E: de::Error>(self) -> Result<T, E> {
            (self.0)(Value::Null).map_err(E::custom)
        }

        fn visit_seq<A: de::SeqAccess<'de>>(self, seq: A) -> Result<T, A::Error> {
            let items = Vec::<Value>::deserialize(SeqAccessDeserializer::new(seq))?;
            (self.0)(Value::Sequence(items)).map_err(de::Error::custom)
        }

        fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            let map = serde_yaml::Mapping::deserialize(MapAccessDeserializer::new(map))?;
            (self.0)(Value::Mapping(map)).map_err(de::Error::custom)
        }
    }

    deserializer.deserialize_any(Checked(check))
}

/// A YAML value as the author wrote it, for quoting back in a message.
pub(crate) fn scalar(value: &serde_yaml::Value) -> String {
    match value {
        serde_yaml::Value::String(s) => s.clone(),
        other => serde_yaml::to_string(other)
            .unwrap_or_default()
            .trim_end()
            .to_owned(),
    }
}

/// serde's and the YAML parser's own words (`missing field`, `invalid type`,
/// `unknown variant`, `mapping values are not allowed`) in the author's terms,
/// with a fix. A path in front (`environment.toolchains: …`) is kept; text
/// that isn't serde's comes back as it is, with no fix.
pub fn reworded(text: &str) -> (String, Option<String>) {
    let (path, said) = match text.split_once(": ") {
        Some((path, rest)) if is_path(path) => (Some(path), rest),
        _ => (None, text),
    };
    let (message, help) = match reword(said, path.is_some()) {
        Some((message, help)) => (message, Some(help)),
        None => (said.to_owned(), None),
    };
    match path {
        Some(path) => (format!("{path}: {message}"), help),
        None => (message, help),
    }
}

/// What was wrong with a JSON body, in words for a message, without serde's
/// position (`at line 1 column 9`, of a body nobody wrote by hand).
pub fn json_said(e: &serde_json::Error) -> String {
    if e.is_syntax() || e.is_eof() {
        return "it isn't JSON".into();
    }
    let text = e.to_string();
    let suffix = format!(" at line {} column {}", e.line(), e.column());
    reworded(text.strip_suffix(&suffix).unwrap_or(&text)).0
}

/// `environment.toolchains[0]`, as serde_yaml writes where a value is.
fn is_path(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-.[]".contains(c))
}

/// `nested`: the value is under a key, not the whole file.
fn reword(said: &str, nested: bool) -> Option<(String, String)> {
    if let Some(field) = between(said, "missing field `", "`") {
        return Some((
            format!("`{field}` is missing"),
            format!("add `{field}:` with its value"),
        ));
    }
    if let Some(field) = between(said, "duplicate field `", "`") {
        return Some((
            format!("`{field}` is set twice"),
            format!("keep one `{field}:` and delete the other"),
        ));
    }
    if let Some(rest) = said.strip_prefix("unknown field `") {
        let (key, expected) = rest.split_once('`')?;
        let keys = names(expected);
        let takes = match keys.as_slice() {
            [] => {
                return Some((
                    format!("unknown key `{key}`"),
                    "remove it: this map takes no keys".into(),
                ));
            }
            _ => format!("this map takes {}", listed(&keys, "and")),
        };
        let help = match closest(key, &keys) {
            Some(near) => format!("did you mean `{near}`? ({takes})"),
            None => takes,
        };
        return Some((format!("unknown key `{key}`"), help));
    }
    if let Some(rest) = said.strip_prefix("unknown variant `") {
        let (value, expected) = rest.split_once('`')?;
        let values = names(expected);
        let help = match (closest(value, &values), values.as_slice()) {
            // A near miss is never steered to the insecure mode: list both.
            (_, ["isolated", "in-process"]) => {
                "the modes are `isolated` (the default) and `in-process`".to_owned()
            }
            (_, []) => "remove it".to_owned(),
            (Some(near), _) => format!("did you mean `{near}`? (it's {})", listed(&values, "or")),
            (None, _) => format!("write {}", listed(&values, "or")),
        };
        return Some((format!("`{value}` isn't one of the values here"), help));
    }
    if let Some(rest) = said
        .strip_prefix("invalid type: ")
        .or_else(|| said.strip_prefix("invalid value: "))
    {
        let (found, expected) = rest.rsplit_once(", expected ")?;
        let expected = expectation(expected);
        let help = match (expected.as_str(), found.strip_prefix("string ")) {
            ("a list", Some(text)) => format!("write it as a list: `[{}]`", text.trim_matches('"')),
            ("a list", None) => "write a list: `[a, b]`, or one `- item` per line".into(),
            ("text", _) => {
                "write it as text, in quotes if it could be read as something else: `\"…\"`".into()
            }
            ("a map", _) if nested => "write `key: value` lines, indented under this key".into(),
            ("a map", _) => "write the file as `key: value` lines".into(),
            ("a whole number", _) => "write a whole number, e.g. `3`".into(),
            ("`true` or `false`", _) => "write `true` or `false`".into(),
            (other, _) => format!("write {other} here"),
        };
        return Some((
            format!("expected {expected}, found {}", found_as(found)),
            help,
        ));
    }
    if let Some(rest) = said.strip_prefix("invalid length ") {
        let (n, expected) = rest.split_once(", expected ")?;
        return Some((
            format!("this list has {n} items; expected {expected}"),
            format!("give it {expected}"),
        ));
    }
    if said.starts_with("data did not match any variant of untagged enum") {
        return Some((
            "this value isn't in any of the forms this key takes".into(),
            "compare it with this key's documented forms (docs/ARCHITECTURE.md)".into(),
        ));
    }
    if said.contains("mapping values are not allowed in this context") {
        return Some((
            "a `:` that YAML can't place here".into(),
            "check this line's indentation against the lines above; if the value itself has `: ` in it, quote it: `name: \"Part 1: Lists\"`".into(),
        ));
    }
    if said.contains("found character that cannot start any token") {
        return Some((
            "YAML can't read this character here".into(),
            "indent with spaces, not tabs; quote a value that starts with `@`, `` ` `` or `%`"
                .into(),
        ));
    }
    if said.contains("did not find expected key")
        || said.contains("did not find expected '-' indicator")
    {
        return Some((
            "this line isn't indented like the lines around it".into(),
            "line it up with the other keys of its map (spaces only)".into(),
        ));
    }
    if said.contains("did not find expected ',' or ']'")
        || said.contains("did not find expected ',' or '}'")
    {
        return Some((
            "this `[` or `{` isn't closed".into(),
            "close it with `]` or `}`, or quote the value if the bracket is part of it".into(),
        ));
    }
    None
}

fn between<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let rest = s.strip_prefix(start)?;
    let (word, after) = rest.split_once(end)?;
    after.is_empty().then_some(word)
}

/// The backticked names in serde's `expected one of `a`, `b``.
fn names(expected: &str) -> Vec<&str> {
    expected.split('`').skip(1).step_by(2).collect()
}

/// `a`, `b` and `c`.
fn listed(names: &[&str], last: &str) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    match quoted.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., end] => format!("{} {last} {end}", init.join(", ")),
    }
}

/// What serde expected, in the author's words.
fn expectation(expected: &str) -> String {
    let e = expected.trim();
    match e {
        "a sequence" | "sequence" => "a list".into(),
        "a string" | "string" | "a borrowed string" => "text".into(),
        "a map" | "map" => "a map".into(),
        "a boolean" | "bool" => "`true` or `false`".into(),
        "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64" | "i128"
        | "isize" | "an integer" => "a whole number".into(),
        "f32" | "f64" | "a number" => "a number".into(),
        _ if e.starts_with("struct ") => "a map".into(),
        _ => e.to_owned(),
    }
}

/// What serde found, as the author wrote it.
fn found_as(found: &str) -> String {
    match found {
        "sequence" => "a list".into(),
        "map" => "a map".into(),
        "unit value" => "nothing".into(),
        _ => match found.split_once(' ') {
            Some(("string", text)) => format!("the text {text}"),
            Some(("integer" | "floating", n)) => {
                format!(
                    "the number {}",
                    n.trim_start_matches("point ").trim_matches('`')
                )
            }
            Some(("boolean", b)) => b.to_owned(),
            _ => found.to_owned(),
        },
    }
}

/// Why a file didn't parse, ready to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// What's wrong, after where in the document (`environment.toolchains[0]: …`).
    pub message: String,
    pub help: Option<String>,
    /// Line and column (from 1), and that line of the file.
    pub location: Option<(usize, usize, String)>,
}

impl ParseError {
    pub fn from_yaml(src: &str, err: &serde_yaml::Error) -> Self {
        let mut text = err.to_string();
        let location = err.location().map(|l| (l.line(), l.column()));
        if let Some((line, column)) = location
            && let Some(rest) = text.strip_suffix(&format!(" at line {line} column {column}"))
        {
            text = rest.to_owned();
        }
        let (message, help) = match text.split_once(HELP) {
            Some((message, help)) => (message.to_owned(), Some(help.to_owned())),
            None => reworded(&text),
        };
        let location = location.map(|(line, column)| {
            let source = src.lines().nth(line.saturating_sub(1)).unwrap_or_default();
            (line, column, source.to_owned())
        });
        ParseError {
            message,
            help,
            location,
        }
    }

    /// The problem and where it is in `file`, without the fix.
    pub fn body(&self, file: &str) -> String {
        let mut out = self.message.clone();
        if let Some((line, column, source)) = &self.location {
            let gutter = " ".repeat(line.to_string().len());
            let _ = write!(
                out,
                "\n{gutter}--> {file}:{line}:{column}\n{gutter} |\n{line} | {source}\n{gutter} | {}^",
                " ".repeat(column.saturating_sub(1))
            );
        }
        out
    }

    /// The whole message, the fix last.
    pub fn render(&self, file: &str) -> String {
        match &self.help {
            Some(help) => format!("{}\nhelp: {help}", self.body(file)),
            None => self.body(file),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closest_suggests_only_near_misses() {
        let keys = ["id", "allow_coexist", "addons"];
        assert_eq!(closest("adons", &keys), Some("addons"));
        assert_eq!(closest("allow-coexist", &keys), Some("allow_coexist"));
        assert_eq!(closest("ids", &keys), Some("id"));
        assert_eq!(closest("name", &keys), None);
        assert_eq!(closest("options", &keys), None);
    }

    #[test]
    fn serdes_words_are_put_in_the_authors() {
        let cases = [
            (
                "missing field `name`",
                "`name` is missing",
                "add `name:` with its value",
            ),
            (
                "files: unknown field `startr`, expected one of `starter`, `tests`, `solution`",
                "files: unknown key `startr`",
                "did you mean `starter`? (this map takes `starter`, `tests` and `solution`)",
            ),
            (
                "session: unknown field `bogus`, expected `network`",
                "session: unknown key `bogus`",
                "this map takes `network`",
            ),
            (
                "x: unknown field `y`, there are no fields",
                "x: unknown key `y`",
                "remove it: this map takes no keys",
            ),
            (
                "testing.isolation: unknown variant `loose`, expected `isolated` or `in-process`",
                "testing.isolation: `loose` isn't one of the values here",
                "the modes are `isolated` (the default) and `in-process`",
            ),
            (
                "testing.isolation: unknown variant `isolate`, expected `isolated` or `in-process`",
                "testing.isolation: `isolate` isn't one of the values here",
                "the modes are `isolated` (the default) and `in-process`",
            ),
            (
                "testing.isolation: unknown variant `process`, expected `isolated` or `in-process`",
                "testing.isolation: `process` isn't one of the values here",
                "the modes are `isolated` (the default) and `in-process`",
            ),
            (
                "testing.isolation: unknown variant `in_process`, expected `isolated` or `in-process`",
                "testing.isolation: `in_process` isn't one of the values here",
                "the modes are `isolated` (the default) and `in-process`",
            ),
            (
                "environment.toolchains: invalid type: string \"python:3.12\", expected a sequence",
                "environment.toolchains: expected a list, found the text \"python:3.12\"",
                "write it as a list: `[python:3.12]`",
            ),
            (
                "environment.platform: invalid type: string \"workspace\", expected struct PlatformSpec",
                "environment.platform: expected a map, found the text \"workspace\"",
                "write `key: value` lines, indented under this key",
            ),
            (
                "invalid type: sequence, expected struct AssignmentYaml",
                "expected a map, found a list",
                "write the file as `key: value` lines",
            ),
            (
                "name: invalid type: sequence, expected a string",
                "name: expected text, found a list",
                "write it as text, in quotes if it could be read as something else: `\"…\"`",
            ),
            (
                "a: invalid type: string \"x\", expected u32",
                "a: expected a whole number, found the text \"x\"",
                "write a whole number, e.g. `3`",
            ),
            (
                "a: invalid value: integer `-1`, expected u32",
                "a: expected a whole number, found the number -1",
                "write a whole number, e.g. `3`",
            ),
            (
                "a: invalid type: integer `5`, expected a boolean",
                "a: expected `true` or `false`, found the number 5",
                "write `true` or `false`",
            ),
            (
                "duplicate field `id`",
                "`id` is set twice",
                "keep one `id:` and delete the other",
            ),
            (
                "a: invalid length 3, expected 2 elements",
                "a: this list has 3 items; expected 2 elements",
                "give it 2 elements",
            ),
            (
                "a: data did not match any variant of untagged enum Raw",
                "a: this value isn't in any of the forms this key takes",
                "compare it with this key's documented forms (docs/ARCHITECTURE.md)",
            ),
            (
                "mapping values are not allowed in this context",
                "a `:` that YAML can't place here",
                "check this line's indentation against the lines above; if the value itself has `: ` in it, quote it: `name: \"Part 1: Lists\"`",
            ),
            (
                "found character that cannot start any token",
                "YAML can't read this character here",
                "indent with spaces, not tabs; quote a value that starts with `@`, `` ` `` or `%`",
            ),
            (
                "while parsing a block mapping, did not find expected key",
                "this line isn't indented like the lines around it",
                "line it up with the other keys of its map (spaces only)",
            ),
            (
                "while parsing a flow sequence, did not find expected ',' or ']'",
                "this `[` or `{` isn't closed",
                "close it with `]` or `}`, or quote the value if the bracket is part of it",
            ),
        ];
        for (said, message, help) in cases {
            assert_eq!(
                reworded(said),
                (message.to_owned(), Some(help.to_owned())),
                "{said}"
            );
        }
        assert_eq!(
            reworded("policy: \"lots\" isn't a count: write a number"),
            (
                "policy: \"lots\" isn't a count: write a number".to_owned(),
                None
            ),
            "our own words stay as they are"
        );
    }

    #[test]
    fn a_json_body_says_whats_wrong_without_its_position() {
        #[derive(Debug, serde::Deserialize)]
        #[allow(dead_code)]
        struct Reply {
            id: u32,
        }
        let said = |body: &str| json_said(&serde_json::from_str::<Reply>(body).unwrap_err());
        assert_eq!(said("{}"), "`id` is missing");
        assert_eq!(
            said(r#"{"id": "x"}"#),
            "expected a whole number, found the text \"x\""
        );
        assert_eq!(said("<html>"), "it isn't JSON");
        assert_eq!(said(r#"{"id": 1"#), "it isn't JSON");
    }

    #[test]
    fn an_assignment_with_serdes_mistakes_gets_rustcs_layout() {
        let src = "id: x\nname: X\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: workspace\n  toolchains: python:3.12\n";
        let err = crate::recipe::assignment::AssignmentYaml::parse(src).unwrap_err();
        assert_eq!(
            err.render("assignment.yml"),
            "environment.toolchains: expected a list, found the text \"python:3.12\"\n --> assignment.yml:7:15\n  |\n7 |   toolchains: python:3.12\n  |               ^\nhelp: write it as a list: `[python:3.12]`"
        );
        let src = "id: Lab 3\nname: X\n";
        let err = crate::recipe::assignment::AssignmentYaml::parse(src).unwrap_err();
        assert_eq!(err.message, "\"Lab 3\" isn't a valid id");
        assert_eq!(
            err.help.as_deref(),
            Some(
                "use lowercase letters, digits and `-`, starting with a letter and ending with a letter or digit, at most 40 characters (e.g. `lab-3`)"
            )
        );
        let src = "id: x\nname: X\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: workspac\n  toolchains: [python:3.12]\nfiles:\n  starter: ../up\n";
        let err = crate::recipe::assignment::AssignmentYaml::parse(src).unwrap_err();
        assert_eq!(
            err.message,
            "environment.platform: unknown platform kind \"workspac\""
        );
        assert_eq!(
            err.help.as_deref(),
            Some("did you mean `workspace`? (the kinds are `workspace` and `upload`)")
        );
        let src = "id: x\nname: X\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: upload\n  toolchains: [python:3.12]\nfiles:\n  starter: ../up\n";
        let err = crate::recipe::assignment::AssignmentYaml::parse(src).unwrap_err();
        assert_eq!(
            err.message,
            "files: \"../up\" isn't a folder inside the archive"
        );
        assert_eq!(
            err.help.as_deref(),
            Some(
                "write a relative path of letters, digits, `_`, `.`, `-` and `/`, without `..` (e.g. `starter`)"
            )
        );
    }

    #[test]
    fn a_serde_error_is_laid_out_with_its_location_and_fix() {
        let src = "a:\n  b: [1]\n";
        let err = serde_yaml::from_str::<std::collections::BTreeMap<String, u8>>(src)
            .map_err(|e| ParseError::from_yaml(src, &e))
            .unwrap_err();
        assert_eq!(err.message, "a: expected a whole number, found a map");
        assert_eq!(err.help.as_deref(), Some("write a whole number, e.g. `3`"));
        assert_eq!(err.location.as_ref().map(|l| (l.0, l.1)), Some((2, 3)));

        #[derive(Debug)]
        struct Fussy;
        impl<'de> serde::Deserialize<'de> for Fussy {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                checked(d, |_| Err(problem("this is wrong", "do that")))
            }
        }
        #[derive(Debug, serde::Deserialize)]
        #[allow(dead_code)]
        struct Doc {
            list: Vec<Fussy>,
        }
        let src = "list:\n  - { x: 1 }\n";
        let err = serde_yaml::from_str::<Doc>(src)
            .map_err(|e| ParseError::from_yaml(src, &e))
            .unwrap_err();
        assert_eq!(
            err.render("f.yml"),
            "list[0]: this is wrong\n --> f.yml:2:5\n  |\n2 |   - { x: 1 }\n  |     ^\nhelp: do that"
        );
    }
}
