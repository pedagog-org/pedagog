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
            None => (text, None),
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
    fn a_serde_error_is_laid_out_with_its_location_and_fix() {
        let src = "a:\n  b: [1]\n";
        let err = serde_yaml::from_str::<std::collections::BTreeMap<String, u8>>(src)
            .map_err(|e| ParseError::from_yaml(src, &e))
            .unwrap_err();
        assert_eq!(err.help, None);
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
