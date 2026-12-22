//! The values of the policy's limits: lengths (`90m`, `1h30m`), multipliers
//! (`1.5x`), counts (`2`, `unlimited`), the counting rules and the other
//! words. Each reads from, and writes as, the text people type.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A length of time, written in days, hours, minutes and seconds
/// (`90m`, `1h30m`, `45s`): whole seconds, more than none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Length(i64);

/// The longest length anyone writes: a year.
const MOST_SECONDS: i64 = 366 * 86_400;

impl Length {
    pub fn seconds(self) -> i64 {
        self.0
    }

    pub fn minutes(m: i64) -> Self {
        Length(m * 60)
    }

    pub fn duration(self) -> time::Duration {
        time::Duration::seconds(self.0)
    }

    /// This length times `f`, to the second.
    pub fn times(self, f: Factor) -> Length {
        Length((self.0 * i64::from(f.0) + 50) / 100)
    }
}

impl FromStr for Length {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bad = || format!("{s:?} isn't a length: write e.g. 90m, 1h30m or 45s");
        let text: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        if text.is_empty() {
            return Err(bad());
        }
        let (mut total, mut digits, mut seen) = (0i64, String::new(), String::new());
        for c in text.chars() {
            if c.is_ascii_digit() {
                digits.push(c);
                continue;
            }
            let unit = match c {
                'd' => 86_400,
                'h' => 3_600,
                'm' => 60,
                's' => 1,
                _ => return Err(bad()),
            };
            if digits.is_empty() || seen.contains(c) {
                return Err(bad());
            }
            seen.push(c);
            let n: i64 = digits.parse().map_err(|_| bad())?;
            digits.clear();
            total = n
                .checked_mul(unit)
                .and_then(|x| total.checked_add(x))
                .filter(|t| *t <= MOST_SECONDS)
                .ok_or_else(|| format!("{s:?} is longer than a year"))?;
        }
        if !digits.is_empty() {
            return Err(format!(
                "{s:?} needs a unit: e.g. {digits}m for {digits} minutes"
            ));
        }
        if total == 0 {
            return Err(format!("{s:?} is no time at all"));
        }
        Ok(Length(total))
    }
}

impl fmt::Display for Length {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (h, m, s) = (self.0 / 3_600, self.0 / 60 % 60, self.0 % 60);
        // Under two hours reads best in minutes alone (90m, as people say it).
        if s == 0 && self.0 < 7_200 {
            return write!(f, "{}m", self.0 / 60);
        }
        for (n, unit) in [(h, 'h'), (m, 'm'), (s, 's')] {
            if n > 0 {
                write!(f, "{n}{unit}")?;
            }
        }
        Ok(())
    }
}

/// A multiplier of a time limit (`1.5x`, `2x`), in hundredths: more than
/// none, at most ten times.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Factor(u32);

impl Factor {
    pub fn hundredths(self) -> u32 {
        self.0
    }
}

impl FromStr for Factor {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bad = || format!("{s:?} isn't a multiplier: write e.g. 1.5x or 2x");
        let t = s.trim();
        let n = t
            .strip_suffix('x')
            .or_else(|| t.strip_suffix('×'))
            .ok_or_else(bad)?
            .trim();
        let (whole, frac) = n.split_once('.').unwrap_or((n, ""));
        if whole.is_empty()
            || frac.len() > 2
            || !whole
                .chars()
                .chain(frac.chars())
                .all(|c| c.is_ascii_digit())
        {
            return Err(bad());
        }
        let whole: u32 = whole.parse().map_err(|_| bad())?;
        let frac: u32 = format!("{frac:0<2}").parse().map_err(|_| bad())?;
        let h = whole.saturating_mul(100).saturating_add(frac);
        if h == 0 || h > 1_000 {
            return Err(format!(
                "{s:?}: a multiplier is more than 0x and at most 10x"
            ));
        }
        Ok(Factor(h))
    }
}

impl fmt::Display for Factor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (whole, frac) = (self.0 / 100, self.0 % 100);
        match frac {
            0 => write!(f, "{whole}x"),
            n if n % 10 == 0 => write!(f, "{whole}.{}x", n / 10),
            n => write!(f, "{whole}.{n:02}x"),
        }
    }
}

/// An edit of a time limit: a length, a multiplier of the limit below it (a
/// student's own, which follows the course's), or `none` (no limit).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeLimitEdit {
    None,
    Fixed(Length),
    Times(Factor),
}

impl TimeLimitEdit {
    /// The limit this edit makes of the one below it.
    pub fn over(self, below: Option<Length>) -> Option<Length> {
        match self {
            TimeLimitEdit::None => None,
            TimeLimitEdit::Fixed(l) => Some(l),
            TimeLimitEdit::Times(f) => below.map(|l| l.times(f)),
        }
    }
}

impl FromStr for TimeLimitEdit {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let t = s.trim();
        if t == "none" {
            Ok(TimeLimitEdit::None)
        } else if t.ends_with('x') || t.ends_with('×') {
            t.parse().map(TimeLimitEdit::Times)
        } else {
            t.parse().map(TimeLimitEdit::Fixed)
        }
    }
}

impl fmt::Display for TimeLimitEdit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TimeLimitEdit::None => f.write_str("none"),
            TimeLimitEdit::Fixed(l) => l.fmt(f),
            TimeLimitEdit::Times(x) => x.fmt(f),
        }
    }
}

/// How many (attempts, submissions in an attempt): a number, at least one,
/// or `unlimited`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Limit {
    #[default]
    Unlimited,
    Max(u32),
}

impl FromStr for Limit {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "unlimited" => Ok(Limit::Unlimited),
            t => match t.parse::<u32>() {
                Ok(n) if n >= 1 => Ok(Limit::Max(n)),
                _ => Err(format!(
                    "{s:?} isn't a count: write a number (1 or more) or unlimited"
                )),
            },
        }
    }
}

impl fmt::Display for Limit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Limit::Unlimited => f.write_str("unlimited"),
            Limit::Max(n) => n.fmt(f),
        }
    }
}

impl Serialize for Limit {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Limit::Unlimited => s.serialize_str("unlimited"),
            Limit::Max(n) => s.serialize_u32(*n),
        }
    }
}

impl<'de> Deserialize<'de> for Limit {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Text::deserialize(d)?
            .0
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// A scalar as text: a string, a number or a boolean.
struct Text(String);

impl<'de> Deserialize<'de> for Text {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Scalar {
            S(String),
            U(u64),
            I(i64),
            F(f64),
            B(bool),
        }
        Ok(Text(match Scalar::deserialize(d)? {
            Scalar::S(s) => s,
            Scalar::U(n) => n.to_string(),
            Scalar::I(n) => n.to_string(),
            Scalar::F(n) => n.to_string(),
            Scalar::B(b) => b.to_string(),
        }))
    }
}

/// Text in, text out, for types read from what people type.
macro_rules! as_text {
    ($($t:ty),*) => {$(
        impl Serialize for $t {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.collect_str(self)
            }
        }

        impl<'de> Deserialize<'de> for $t {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                Text::deserialize(d)?.0.parse().map_err(serde::de::Error::custom)
            }
        }
    )*};
}

as_text!(Length, Factor, TimeLimitEdit);

/// Words with a fixed set of values (`latest | highest`).
macro_rules! words {
    ($(#[$doc:meta])* $name:ident { $($(#[$vdoc:meta])* $variant:ident = $word:literal),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name { $($(#[$vdoc])* $variant),+ }

        impl $name {
            pub const WORDS: &[&str] = &[$($word),+];

            pub fn as_str(self) -> &'static str {
                match self { $($name::$variant => $word),+ }
            }
        }

        impl FromStr for $name {
            type Err = String;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s.trim() {
                    $($word => Ok($name::$variant),)+
                    _ => Err(format!("{s:?} isn't one of {}", Self::WORDS.join(", "))),
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        as_text!($name);
    };
}

words!(
    /// Which counts, of several: the latest, or the highest-scoring.
    Counting {
        Latest = "latest",
        Highest = "highest",
    }
);

words!(
    /// What a new attempt starts from: the starter files, or a copy of the
    /// previous attempt's final files.
    NewAttempt {
        Fresh = "fresh",
        Continue = "continue",
    }
);

words!(
    /// When students see their own files of earlier attempts and submissions.
    ViewFiles {
        Visible = "visible",
        AfterAttempt = "after_attempt",
        AfterEnd = "after_end",
        AfterPublish = "after_publish",
        Hidden = "hidden",
    }
);

/// When warnings come before an attempt's end, longest first (`15m,5m,1m`);
/// `none` for none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warnings(Vec<Length>);

impl Warnings {
    pub fn new(mut each: Vec<Length>) -> Self {
        each.sort_by(|a, b| b.cmp(a));
        each.dedup();
        Warnings(each)
    }

    pub fn each(&self) -> &[Length] {
        &self.0
    }
}

impl Default for Warnings {
    fn default() -> Self {
        Warnings::new(vec![
            Length::minutes(15),
            Length::minutes(5),
            Length::minutes(1),
        ])
    }
}

impl FromStr for Warnings {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let t = s.trim();
        if t == "none" {
            return Ok(Warnings(Vec::new()));
        }
        t.trim_start_matches('[')
            .trim_end_matches(']')
            .split([',', ';', ' '])
            .filter(|p| !p.trim().is_empty())
            .map(str::parse)
            .collect::<Result<Vec<Length>, _>>()
            .map(Warnings::new)
    }
}

impl fmt::Display for Warnings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            return f.write_str("none");
        }
        let each: Vec<String> = self.0.iter().map(ToString::to_string).collect();
        f.write_str(&each.join(","))
    }
}

impl Serialize for Warnings {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(s)
    }
}

impl<'de> Deserialize<'de> for Warnings {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            List(Vec<Length>),
            Text(String),
        }
        match Raw::deserialize(d)? {
            Raw::List(each) => Ok(Warnings::new(each)),
            Raw::Text(t) => t.parse().map_err(serde::de::Error::custom),
        }
    }
}

/// What a session's workspace may use, over the installation's defaults
/// (up to its caps): CPUs (`2`, `0.5`, `500m`) and memory (`2Gi`, `512Mi`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Resources {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<Cpu>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<Memory>,
}

impl fmt::Display for Resources {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parts: Vec<String> = [
            self.cpu.as_ref().map(|c| format!("cpu {c}")),
            self.memory.as_ref().map(|m| format!("memory {m}")),
        ]
        .into_iter()
        .flatten()
        .collect();
        f.write_str(&parts.join(", "))
    }
}

/// A quantity of CPU as Kubernetes writes it: cores (`2`, `0.5`) or
/// millicores (`500m`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cpu(String);

/// A quantity of memory as Kubernetes writes it: `2Gi`, `512Mi`, `1G`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Memory(String);

/// Whether `s` is a positive decimal followed by one of `units` (or none).
fn quantity(s: &str, units: &[&str]) -> bool {
    let number = units.iter().find_map(|u| s.strip_suffix(u)).unwrap_or(s);
    let (whole, frac) = number.split_once('.').unwrap_or((number, ""));
    !whole.is_empty()
        && whole
            .chars()
            .chain(frac.chars())
            .all(|c| c.is_ascii_digit())
        && number.parse::<f64>().is_ok_and(|n| n > 0.0)
}

impl FromStr for Cpu {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let t = s.trim();
        if quantity(t, &["m"]) {
            Ok(Cpu(t.to_owned()))
        } else {
            Err(format!(
                "{s:?} isn't a CPU quantity: write e.g. 2, 0.5 or 500m"
            ))
        }
    }
}

impl FromStr for Memory {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let t = s.trim();
        if quantity(t, &["Ki", "Mi", "Gi", "Ti", "K", "M", "G", "T"]) {
            Ok(Memory(t.to_owned()))
        } else {
            Err(format!(
                "{s:?} isn't a memory quantity: write e.g. 2Gi or 512Mi"
            ))
        }
    }
}

impl fmt::Display for Cpu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Display for Memory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

as_text!(Cpu, Memory);

/// A size in bytes, written with a unit (`200MB`, `1GiB`) or as bytes;
/// more than none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Size(u64);

impl Size {
    pub const fn bytes(n: u64) -> Self {
        Size(n)
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

impl FromStr for Size {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match super::submission::parse_size(s) {
            Some(n) if n > 0 => Ok(Size(n)),
            _ => Err(format!(
                "{s:?} isn't a size: write a number with a unit, e.g. 200MB or 1GiB"
            )),
        }
    }
}

impl fmt::Display for Size {
    /// The largest unit that writes it whole.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const UNITS: [(u64, &str); 6] = [
            (1 << 30, "GiB"),
            (1_000_000_000, "GB"),
            (1 << 20, "MiB"),
            (1_000_000, "MB"),
            (1 << 10, "KiB"),
            (1_000, "KB"),
        ];
        match UNITS.iter().find(|(unit, _)| self.0.is_multiple_of(*unit)) {
            Some((unit, name)) => write!(f, "{}{name}", self.0 / unit),
            None => write!(f, "{}B", self.0),
        }
    }
}

as_text!(Size);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_in_units_and_write_back_whole() {
        for (text, bytes, shown) in [
            ("200MB", 200_000_000, "200MB"),
            ("1GiB", 1 << 30, "1GiB"),
            ("1500MB", 1_500_000_000, "1500MB"),
            ("2000000000", 2_000_000_000, "2GB"),
            ("512KiB", 512 << 10, "512KiB"),
            ("1001", 1001, "1001B"),
        ] {
            let s: Size = text.parse().unwrap();
            assert_eq!((s.get(), s.to_string().as_str()), (bytes, shown), "{text}");
            assert_eq!(shown.parse::<Size>().unwrap(), s, "{shown} reads back");
        }
        for bad in ["0", "200 parsecs", "MB", "-1MB"] {
            assert!(bad.parse::<Size>().is_err(), "{bad}");
        }
        let json: Size = serde_json::from_str("\"200MB\"").unwrap();
        assert_eq!(serde_json::to_string(&json).unwrap(), "\"200MB\"");
    }

    fn len(s: &str) -> Result<Length, String> {
        s.parse()
    }

    #[test]
    fn lengths_read_in_units_and_write_back_the_same() {
        assert_eq!(len("90m").unwrap().seconds(), 5_400);
        assert_eq!(len("1h30m").unwrap(), len("90m").unwrap());
        assert_eq!(
            len("1h 30m").unwrap().seconds(),
            5_400,
            "spaces between parts"
        );
        assert_eq!(len("45s").unwrap().seconds(), 45);
        assert_eq!(len("1d").unwrap().seconds(), 86_400);
        for (s, shown) in [
            ("90m", "90m"),
            ("1h30m", "90m"),
            ("2h", "2h"),
            ("2h15m", "2h15m"),
            ("1m30s", "1m30s"),
            ("150m", "2h30m"),
        ] {
            assert_eq!(len(s).unwrap().to_string(), shown, "{s}");
            assert_eq!(len(shown).unwrap(), len(s).unwrap(), "{shown} reads back");
        }
    }

    #[test]
    fn lengths_need_units_and_some_time() {
        assert!(len("90").unwrap_err().contains("90m for 90 minutes"));
        assert!(len("0m").unwrap_err().contains("no time"));
        for bad in ["", "m", "1x", "1h1h", "-5m", "1.5h", "400d"] {
            assert!(len(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn multipliers_read_and_scale_a_length() {
        let f = |s: &str| s.parse::<Factor>();
        assert_eq!(f("1.5x").unwrap().hundredths(), 150);
        assert_eq!(f("2×").unwrap().hundredths(), 200);
        assert_eq!(f("1.25x").unwrap().to_string(), "1.25x");
        assert_eq!(f("1.50x").unwrap().to_string(), "1.5x");
        for bad in ["1.5", "x", "0x", "11x", "1.333x", "-1x"] {
            assert!(f(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            Length::minutes(75).times(f("1.5x").unwrap()),
            len("112m30s").unwrap()
        );
    }

    #[test]
    fn a_time_limit_edit_is_a_length_a_multiplier_or_none() {
        let e = |s: &str| s.parse::<TimeLimitEdit>().unwrap();
        let hour = Some(Length::minutes(60));
        assert_eq!(e("none").over(hour), None);
        assert_eq!(e("45m").over(hour), Some(Length::minutes(45)));
        assert_eq!(e("1.5x").over(hour), Some(Length::minutes(90)));
        assert_eq!(e("2x").over(None), None, "a multiple of no limit is none");
        assert_eq!(e("1.5x").to_string(), "1.5x");
        let json = serde_json::to_string(&e("1h30m")).unwrap();
        assert_eq!(json, r#""90m""#);
    }

    #[test]
    fn counts_are_numbers_or_unlimited() {
        let yaml = |s: &str| serde_yaml::from_str::<Limit>(s);
        assert_eq!(yaml("2").unwrap(), Limit::Max(2));
        assert_eq!(yaml("unlimited").unwrap(), Limit::Unlimited);
        assert_eq!(yaml("\"3\"").unwrap(), Limit::Max(3), "a number as text");
        assert!(yaml("0").is_err());
        assert!(yaml("lots").is_err());
        assert_eq!(serde_json::to_string(&Limit::Max(2)).unwrap(), "2");
        assert_eq!(
            serde_json::to_string(&Limit::Unlimited).unwrap(),
            r#""unlimited""#
        );
    }

    #[test]
    fn words_say_what_they_take() {
        assert_eq!("highest".parse::<Counting>().unwrap(), Counting::Highest);
        let err = "best".parse::<Counting>().unwrap_err();
        assert!(err.contains("latest, highest"), "{err}");
        assert_eq!(
            serde_yaml::from_str::<ViewFiles>("after_attempt").unwrap(),
            ViewFiles::AfterAttempt
        );
        assert_eq!(
            serde_json::to_string(&NewAttempt::Continue).unwrap(),
            r#""continue""#
        );
    }

    #[test]
    fn warnings_come_longest_first() {
        let w: Warnings = serde_yaml::from_str("[1m, 15m, 5m]").unwrap();
        assert_eq!(w, Warnings::default());
        assert_eq!(w.to_string(), "15m,5m,1m");
        assert_eq!("15m,5m,1m".parse::<Warnings>().unwrap(), w);
        assert_eq!("5m; 1m".parse::<Warnings>().unwrap().each().len(), 2);
        assert_eq!("none".parse::<Warnings>().unwrap().to_string(), "none");
        assert!("15m,soon".parse::<Warnings>().is_err());
        assert_eq!(serde_json::to_string(&w).unwrap(), r#"["15m","5m","1m"]"#);
    }

    #[test]
    fn resources_are_kubernetes_quantities() {
        let r: Resources = serde_yaml::from_str("cpu: 2\nmemory: 2Gi\n").unwrap();
        assert_eq!(r.to_string(), "cpu 2, memory 2Gi");
        assert!(serde_yaml::from_str::<Resources>("cpu: 500m\n").is_ok());
        assert!(serde_yaml::from_str::<Resources>("cpu: 0.5\n").is_ok());
        assert!(serde_yaml::from_str::<Resources>("memory: lots\n").is_err());
        assert!(serde_yaml::from_str::<Resources>("cpu: 0\n").is_err());
        assert!(serde_yaml::from_str::<Resources>("gpu: 1\n").is_err());
    }
}
