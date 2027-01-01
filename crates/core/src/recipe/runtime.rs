//! Runtime params: a platform's params marked `runtime: true`, resolved when
//! a session starts instead of at build. Layers: the recipe's default, the
//! assignment file's (`environment.platform.params`), the course's edit, then
//! a student's own. The session's pod gets each as an environment variable
//! (`PEDAGOG_PARAM_<NAME>`) that the recipe's start-up script reads. Values
//! are typed (a bool, an int, one of a fixed list), so a start-up script
//! never handles free text.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use serde::{Deserialize, Serialize};

use super::primitives::{HookParam, HookParams, ParamDef, ParamVal, Step};
use super::resolve::params::token_roots;

/// The prefix of a runtime param's environment variable.
pub const ENV_PREFIX: &str = "PEDAGOG_PARAM_";

/// What a runtime param holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum RuntimeKind {
    Bool,
    Int,
    /// One of a fixed list of words.
    Choice {
        values: Vec<String>,
    },
}

/// A runtime param's value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RuntimeValue {
    Bool(bool),
    Int(i64),
    Word(String),
}

impl fmt::Display for RuntimeValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RuntimeValue::Bool(b) => write!(f, "{b}"),
            RuntimeValue::Int(n) => write!(f, "{n}"),
            RuntimeValue::Word(w) => f.write_str(w),
        }
    }
}

impl RuntimeKind {
    /// A value from its text (`true`, `3`, a listed word).
    pub fn parse(&self, text: &str) -> Result<RuntimeValue, String> {
        let t = text.trim();
        match self {
            RuntimeKind::Bool => match t {
                "true" | "yes" | "on" => Ok(RuntimeValue::Bool(true)),
                "false" | "no" | "off" => Ok(RuntimeValue::Bool(false)),
                _ => Err(format!("{t:?} isn't true or false")),
            },
            RuntimeKind::Int => t
                .parse()
                .map(RuntimeValue::Int)
                .map_err(|_| format!("{t:?} isn't a whole number")),
            RuntimeKind::Choice { values } => values
                .iter()
                .find(|v| *v == t)
                .map(|v| RuntimeValue::Word(v.clone()))
                .ok_or_else(|| format!("{t:?} isn't one of {}", values.join(", "))),
        }
    }

    /// Whether `v` is a value of this kind (an edit saved before the recipe
    /// changed may not be).
    pub fn fits(&self, v: &RuntimeValue) -> bool {
        match (self, v) {
            (RuntimeKind::Bool, RuntimeValue::Bool(_))
            | (RuntimeKind::Int, RuntimeValue::Int(_)) => true,
            (RuntimeKind::Choice { values }, RuntimeValue::Word(w)) => values.contains(w),
            _ => false,
        }
    }

    /// An assignment file's value, if it's of this kind.
    fn typed(&self, v: &ParamVal) -> Result<RuntimeValue, String> {
        match (self, v) {
            (RuntimeKind::Bool, ParamVal::Bool(b)) => Ok(RuntimeValue::Bool(*b)),
            (RuntimeKind::Int, ParamVal::Int(n)) => Ok(RuntimeValue::Int(*n)),
            (RuntimeKind::Choice { .. }, ParamVal::Str(s)) => self.parse(s),
            (RuntimeKind::Bool, _) => Err("expected true or false".to_owned()),
            (RuntimeKind::Int, _) => Err("expected a whole number".to_owned()),
            (RuntimeKind::Choice { values }, _) => {
                Err(format!("expected one of {}", values.join(", ")))
            }
        }
    }
}

/// A platform's runtime param as a build records it: the recipe's
/// declaration and the assignment file's value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeParam {
    pub name: String,
    #[serde(flatten)]
    pub kind: RuntimeKind,
    /// Its name on the Policies tab.
    pub label: String,
    /// Params sharing a group show on one line, named by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info: Option<String>,
    /// The recipe's.
    pub default: RuntimeValue,
    /// The assignment file's, if it sets one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<RuntimeValue>,
}

impl RuntimeParam {
    /// The value below the course's: the file's, else the recipe's.
    pub fn file_value(&self) -> &RuntimeValue {
        self.file.as_ref().unwrap_or(&self.default)
    }

    /// The environment variable a session's start-up script reads it from.
    pub fn env(&self) -> String {
        env_name(&self.name)
    }
}

/// `file_uploads` → `PEDAGOG_PARAM_FILE_UPLOADS`.
pub fn env_name(name: &str) -> String {
    format!("{ENV_PREFIX}{}", name.to_ascii_uppercase())
}

/// Edits of runtime params by name: the course's, or a student's own.
pub type ParamEdits = BTreeMap<String, RuntimeValue>;

/// Where a value in effect comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Own,
    Course,
    File,
    Default,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Own => "own",
            Source::Course => "course",
            Source::File => "file",
            Source::Default => "default",
        }
    }
}

/// Each param's value in effect, and where it comes from: `own` (a
/// student's) over `course` over the file's over the recipe's. An edit that
/// no longer fits its param (the recipe changed) is passed over.
pub fn layered<'a>(
    params: &'a [RuntimeParam],
    course: &ParamEdits,
    own: Option<&ParamEdits>,
) -> Vec<(&'a RuntimeParam, RuntimeValue, Source)> {
    params
        .iter()
        .map(|p| {
            let edit = |edits: Option<&ParamEdits>| {
                edits
                    .and_then(|e| e.get(&p.name))
                    .filter(|v| p.kind.fits(v))
                    .cloned()
            };
            let (value, from) = if let Some(v) = edit(own) {
                (v, Source::Own)
            } else if let Some(v) = edit(Some(course)) {
                (v, Source::Course)
            } else if let Some(v) = p.file.clone().filter(|v| p.kind.fits(v)) {
                (v, Source::File)
            } else {
                (p.default.clone(), Source::Default)
            };
            (p, value, from)
        })
        .collect()
}

/// A session's environment: each runtime param's variable and value.
pub fn session_env(
    params: &[RuntimeParam],
    course: &ParamEdits,
    own: Option<&ParamEdits>,
) -> Vec<(String, String)> {
    layered(params, course, own)
        .into_iter()
        .map(|(p, v, _)| (p.env(), v.to_string()))
        .collect()
}

/// The workspace param that opens code-server's port proxy.
pub const WEB_PREVIEW: &str = "web_preview";

/// The workspace's limits a page served through the port proxy gets around:
/// each param, the value that's the limit, and how.
const PREVIEW_BYPASSES: [(&str, bool, &str); 4] = [
    (
        "file_downloads",
        false,
        "a file server the student starts, e.g. `python3 -m http.server 8000`, lets \
         their browser download any file in the workspace",
    ),
    (
        "file_uploads",
        false,
        "a page with an upload form saves whatever their browser sends, even files \
         it fetched from the internet, so files get in when the workspace has no \
         internet access",
    ),
    (
        "terminal",
        false,
        "a program they run some other way, from a notebook or in the debug \
         console, can serve a terminal as a web page, which gives them a shell",
    ),
    (
        "record_terminals",
        true,
        "what they type in a terminal served as a web page isn't recorded; the \
         programs it starts are still sampled, so staff see what ran but not what \
         was typed",
    ),
];

/// A warning when `web_preview` is on while a limit it gets around is in
/// effect, naming only those limits. `values` are [`layered`]'s.
pub fn web_preview_note(values: &[(&RuntimeParam, RuntimeValue, Source)]) -> Option<String> {
    let find = |name: &str| values.iter().find(|(p, _, _)| p.name == name);
    let (preview, on, from) = find(WEB_PREVIEW)?;
    if *on != RuntimeValue::Bool(true) {
        return None;
    }
    let got_around: Vec<String> = PREVIEW_BYPASSES
        .iter()
        .filter_map(|&(name, limit, how)| {
            let (p, v, _) = find(name)?;
            (*v == RuntimeValue::Bool(limit)).then(|| {
                let state = if limit { "on" } else { "off" };
                format!("- {} {state} (`{name}`): {how}", p.label)
            })
        })
        .collect();
    if got_around.is_empty() {
        return None;
    }
    let set = match from {
        Source::File => {
            format!("assignment.yml turns `{WEB_PREVIEW}` on (`environment.platform.params`)")
        }
        Source::Default => format!("the workspace recipe turns `{WEB_PREVIEW}` on by default"),
        Source::Course => format!("the course's policy turns {} on", preview.label),
        Source::Own => format!("this student's own policy turns {} on", preview.label),
    };
    Some(format!(
        "{set}, so students can open web servers they run in the workspace in their \
         browser (`/proxy/<port>/`). Those pages run outside code-server's controls, so \
         they get around these limits:\n{}\n  help: leave `{WEB_PREVIEW}` off for exams \
         and any assignment that relies on these limits",
        got_around.join("\n")
    ))
}

/// A platform's runtime params, with the assignment file's values
/// (`environment.platform.params`) checked against their kinds.
pub fn of_platform(
    params: &HookParams,
    file: &HashMap<String, ParamVal>,
) -> Result<Vec<RuntimeParam>, String> {
    params
        .iter()
        .filter(|(_, p)| p.runtime)
        .map(|(name, p)| {
            let decl = declared(name, p)?;
            let file = file
                .get(name)
                .map(|v| decl.kind.typed(v))
                .transpose()
                .map_err(|e| format!("param {name:?}: {e}"))?;
            Ok(RuntimeParam { file, ..decl })
        })
        .collect()
}

/// A runtime param's declaration, or why it can't be one.
fn declared(name: &str, p: &HookParam) -> Result<RuntimeParam, String> {
    let bad = |why: &str| format!("runtime param {name:?}: {why}");
    if !word(name, false) {
        return Err(bad(
            "its name must be lowercase letters, digits and _ (it names an environment variable)",
        ));
    }
    let (kind, default) = match &p.def {
        ParamDef::Bool { default, .. } => (RuntimeKind::Bool, default.map(RuntimeValue::Bool)),
        ParamDef::Int { default, .. } => (RuntimeKind::Int, default.map(RuntimeValue::Int)),
        ParamDef::Str {
            default,
            values: Some(values),
            ..
        } => {
            if values.is_empty() {
                return Err(bad("`values` is empty"));
            }
            if let Some(v) = values.iter().find(|v| !word(v, true)) {
                return Err(bad(&format!(
                    "value {v:?} must be lowercase letters, digits, _ and -"
                )));
            }
            (
                RuntimeKind::Choice {
                    values: values.clone(),
                },
                default.clone().map(RuntimeValue::Word),
            )
        }
        ParamDef::Str { .. } => {
            return Err(bad(
                "a runtime str needs `values` (a fixed list), so a start-up script never \
                 handles free text",
            ));
        }
        ParamDef::List { .. } | ParamDef::Map { .. } => {
            return Err(bad("runtime params are bool, int, or str with `values`"));
        }
    };
    let default = default.ok_or_else(|| bad("needs a default"))?;
    if !kind.fits(&default) {
        return Err(bad("its default isn't one of its values"));
    }
    let label = p
        .label
        .clone()
        .filter(|l| !l.trim().is_empty())
        .ok_or_else(|| bad("needs a label (the Policies tab shows it)"))?;
    Ok(RuntimeParam {
        name: name.to_owned(),
        kind,
        label,
        group: p.group.clone(),
        info: p.info().map(str::to_owned),
        default,
        file: None,
    })
}

/// Lowercase letters, digits and `_` (and `-` for values), starting with a
/// letter or digit.
fn word(s: &str, dash: bool) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || (dash && c.is_ascii_digit()))
        && chars
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || (dash && c == '-'))
}

/// What's wrong with a platform's runtime params: each must declare well,
/// only a platform with a session may have them, and nothing built may use
/// one (its value isn't known until a session starts).
pub fn problems(
    params: &HookParams,
    has_session: bool,
    steps: &[Step],
    entrypoint: &[String],
    ports: &[String],
) -> Vec<String> {
    let runtime: Vec<&String> = params
        .iter()
        .filter(|(_, p)| p.runtime)
        .map(|(n, _)| n)
        .collect();
    let mut out = Vec::new();
    if runtime.is_empty() {
        return out;
    }
    if !has_session {
        out.push("runtime params need a session, and this platform has none".to_owned());
    }
    for (name, p) in params.iter().filter(|(_, p)| p.runtime) {
        if let Err(e) = declared(name, p) {
            out.push(e);
        }
    }
    let built = steps
        .iter()
        .filter_map(|s| match s {
            Step::Run { run, .. } => Some(run.iter()),
            Step::Install { .. } => None,
        })
        .flatten()
        .chain(entrypoint)
        .chain(ports);
    for text in built {
        for root in token_roots(text).unwrap_or_default() {
            if runtime.contains(&&root) {
                out.push(format!(
                    "{{{root}}} is a runtime param: it isn't known at build, so a build step, \
                     the entrypoint or the ports can't use it (the start-up script reads \
                     {} instead)",
                    env_name(&root)
                ));
            }
        }
    }
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(yaml: &str) -> HookParams {
        serde_yaml::from_str(yaml).unwrap()
    }

    const TRANSFER: &str = "\
uploads: {type: bool, default: false, runtime: true, label: Uploads, group: File transfer}
downloads: {type: bool, default: false, runtime: true, label: Downloads, group: File transfer}
terminal: {type: bool, default: true, runtime: true, label: Terminal, info: a shell}
cpus: {type: int, default: 2, runtime: true, label: CPUs}
theme: {type: str, default: light, values: [light, dark], runtime: true, label: Theme}
port: {type: int, default: 8080}
";

    fn file(pairs: &[(&str, ParamVal)]) -> HashMap<String, ParamVal> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect()
    }

    fn edits(pairs: &[(&str, RuntimeValue)]) -> ParamEdits {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect()
    }

    #[test]
    fn a_platforms_runtime_params_keep_their_order_and_leave_build_params_out() {
        let ps = of_platform(&params(TRANSFER), &HashMap::new()).unwrap();
        let names: Vec<&str> = ps.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["uploads", "downloads", "terminal", "cpus", "theme"]);
        assert_eq!(ps[0].group.as_deref(), Some("File transfer"));
        assert_eq!(ps[2].info.as_deref(), Some("a shell"));
        assert_eq!(
            ps[4].kind,
            RuntimeKind::Choice {
                values: vec!["light".into(), "dark".into()]
            }
        );
        assert!(ps.iter().all(|p| p.file.is_none()));
    }

    #[test]
    fn the_files_values_are_typed() {
        let ps = of_platform(
            &params(TRANSFER),
            &file(&[
                ("uploads", ParamVal::Bool(true)),
                ("cpus", ParamVal::Int(4)),
                ("theme", ParamVal::Str("dark".into())),
            ]),
        )
        .unwrap();
        assert_eq!(ps[0].file, Some(RuntimeValue::Bool(true)));
        assert_eq!(ps[3].file, Some(RuntimeValue::Int(4)));
        assert_eq!(ps[4].file_value(), &RuntimeValue::Word("dark".into()));
        assert_eq!(
            ps[1].file_value(),
            &RuntimeValue::Bool(false),
            "the recipe's"
        );
    }

    #[test]
    fn the_files_values_of_the_wrong_kind_are_refused() {
        let refused = |name: &str, v: ParamVal| {
            of_platform(&params(TRANSFER), &file(&[(name, v)])).unwrap_err()
        };
        assert_eq!(
            refused("uploads", ParamVal::Str("yes".into())),
            "param \"uploads\": expected true or false"
        );
        assert_eq!(
            refused("cpus", ParamVal::Bool(true)),
            "param \"cpus\": expected a whole number"
        );
        assert_eq!(
            refused("theme", ParamVal::Str("blue".into())),
            "param \"theme\": \"blue\" isn't one of light, dark"
        );
    }

    #[test]
    fn layers_go_student_course_file_recipe() {
        let ps = of_platform(
            &params(TRANSFER),
            &file(&[
                ("uploads", ParamVal::Bool(true)),
                ("cpus", ParamVal::Int(4)),
            ]),
        )
        .unwrap();
        let course = edits(&[
            ("uploads", RuntimeValue::Bool(false)),
            ("terminal", RuntimeValue::Bool(false)),
        ]);
        let own = edits(&[("terminal", RuntimeValue::Bool(true))]);
        let got: Vec<(String, String, &str)> = layered(&ps, &course, Some(&own))
            .into_iter()
            .map(|(p, v, s)| (p.name.clone(), v.to_string(), s.as_str()))
            .collect();
        let want = [
            ("uploads", "false", "course"),
            ("downloads", "false", "default"),
            ("terminal", "true", "own"),
            ("cpus", "4", "file"),
            ("theme", "light", "default"),
        ];
        assert_eq!(got, want.map(|(n, v, s)| (n.to_owned(), v.to_owned(), s)));
        let course_only = layered(&ps, &course, None);
        assert_eq!(course_only[2].1, RuntimeValue::Bool(false));
        assert_eq!(course_only[2].2, Source::Course);
    }

    #[test]
    fn an_edit_that_no_longer_fits_is_passed_over() {
        let ps = of_platform(&params(TRANSFER), &HashMap::new()).unwrap();
        let stale = edits(&[
            ("uploads", RuntimeValue::Int(1)),
            ("theme", RuntimeValue::Word("sepia".into())),
            ("gone", RuntimeValue::Bool(true)),
        ]);
        let got = layered(&ps, &stale, None);
        assert_eq!(got[0].2, Source::Default);
        assert_eq!(got[4].1, RuntimeValue::Word("light".into()));
        assert_eq!(
            got.len(),
            5,
            "an edit of a param the recipe dropped shows nowhere"
        );
    }

    #[test]
    fn a_session_gets_every_param_as_a_variable() {
        let ps = of_platform(&params(TRANSFER), &HashMap::new()).unwrap();
        let env = session_env(
            &ps,
            &edits(&[("downloads", RuntimeValue::Bool(true))]),
            None,
        );
        assert_eq!(
            env,
            [
                ("PEDAGOG_PARAM_UPLOADS", "false"),
                ("PEDAGOG_PARAM_DOWNLOADS", "true"),
                ("PEDAGOG_PARAM_TERMINAL", "true"),
                ("PEDAGOG_PARAM_CPUS", "2"),
                ("PEDAGOG_PARAM_THEME", "light"),
            ]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
        );
    }

    #[test]
    fn values_parse_from_text_by_kind() {
        assert_eq!(RuntimeKind::Bool.parse("yes"), Ok(RuntimeValue::Bool(true)));
        assert_eq!(
            RuntimeKind::Bool.parse(" off "),
            Ok(RuntimeValue::Bool(false))
        );
        assert!(RuntimeKind::Bool.parse("maybe").is_err());
        assert_eq!(RuntimeKind::Int.parse("-3"), Ok(RuntimeValue::Int(-3)));
        assert!(RuntimeKind::Int.parse("1.5").is_err());
        let choice = RuntimeKind::Choice {
            values: vec!["a".into(), "b".into()],
        };
        assert_eq!(choice.parse("b"), Ok(RuntimeValue::Word("b".into())));
        assert_eq!(choice.parse("c").unwrap_err(), "\"c\" isn't one of a, b");
    }

    #[test]
    fn a_runtime_param_stores_as_json_and_back() {
        let ps = of_platform(&params(TRANSFER), &file(&[("cpus", ParamVal::Int(4))])).unwrap();
        let json = serde_json::to_string(&ps).unwrap();
        assert!(
            json.contains(r#""name":"theme","type":"choice","values":["light","dark"]"#),
            "{json}"
        );
        let back: Vec<RuntimeParam> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, ps);
        let course: ParamEdits =
            serde_json::from_str(r#"{"uploads":true,"cpus":3,"theme":"dark"}"#).unwrap();
        assert_eq!(course["cpus"], RuntimeValue::Int(3));
        assert_eq!(course["theme"], RuntimeValue::Word("dark".into()));
    }

    #[test]
    fn bad_declarations_are_refused() {
        let problem = |yaml: &str| problems(&params(yaml), true, &[], &[], &[]);
        assert_eq!(
            problem("x: {type: str, default: a, runtime: true, label: X}"),
            [
                "runtime param \"x\": a runtime str needs `values` (a fixed list), so a start-up \
              script never handles free text"
            ]
        );
        assert_eq!(
            problem("x: {type: list, default: [], runtime: true, label: X}"),
            ["runtime param \"x\": runtime params are bool, int, or str with `values`"]
        );
        assert_eq!(
            problem("x: {type: bool, runtime: true, label: X}"),
            ["runtime param \"x\": needs a default"]
        );
        assert_eq!(
            problem("x: {type: bool, default: true, runtime: true}"),
            ["runtime param \"x\": needs a label (the Policies tab shows it)"]
        );
        assert_eq!(
            problem("x: {type: str, default: c, values: [a, b], runtime: true, label: X}"),
            ["runtime param \"x\": its default isn't one of its values"]
        );
        assert_eq!(
            problem("x: {type: str, default: a, values: [a, 'b c'], runtime: true, label: X}"),
            ["runtime param \"x\": value \"b c\" must be lowercase letters, digits, _ and -"]
        );
        assert_eq!(
            problem("X-1: {type: bool, default: true, runtime: true, label: X}"),
            [
                "runtime param \"X-1\": its name must be lowercase letters, digits and _ (it \
              names an environment variable)"
            ]
        );
        assert!(
            problem("x: {type: str, default: a}").is_empty(),
            "a build param"
        );
    }

    #[test]
    fn runtime_params_need_a_session_and_stay_out_of_the_build() {
        let ps = params(TRANSFER);
        assert_eq!(
            problems(&ps, false, &[], &[], &[]),
            ["runtime params need a session, and this platform has none"]
        );
        let steps: Vec<Step> =
            serde_yaml::from_str("- run: ['echo {port}', 'if {terminal}; then :; fi']").unwrap();
        let entry = vec!["code-server".to_owned(), "--x={uploads}".to_owned()];
        assert_eq!(
            problems(&ps, true, &steps, &entry, &["{port}".to_owned()]),
            [
                "{terminal} is a runtime param: it isn't known at build, so a build step, the \
                 entrypoint or the ports can't use it (the start-up script reads \
                 PEDAGOG_PARAM_TERMINAL instead)",
                "{uploads} is a runtime param: it isn't known at build, so a build step, the \
                 entrypoint or the ports can't use it (the start-up script reads \
                 PEDAGOG_PARAM_UPLOADS instead)",
            ]
        );
        assert!(problems(&ps, true, &[], &[], &[]).is_empty());
    }

    const WORKSPACE: &str = "\
file_uploads: {type: bool, default: false, runtime: true, label: Uploads}
file_downloads: {type: bool, default: false, runtime: true, label: Downloads}
web_preview: {type: bool, default: false, runtime: true, label: Web preview}
terminal: {type: bool, default: true, runtime: true, label: Terminal}
record_terminals: {type: bool, default: true, runtime: true, label: Terminal records}
";

    /// The note with the file's values (the upload's view).
    fn preview_note(pairs: &[(&str, bool)]) -> Option<String> {
        let vals: Vec<(&str, ParamVal)> =
            pairs.iter().map(|&(n, b)| (n, ParamVal::Bool(b))).collect();
        let ps = of_platform(&params(WORKSPACE), &file(&vals)).unwrap();
        web_preview_note(&layered(&ps, &ParamEdits::new(), None))
    }

    #[test]
    fn web_preview_off_never_notes() {
        for bits in 0..16u8 {
            let [down, up, term, rec] = [1, 2, 4, 8].map(|b| bits & b != 0);
            let set = [
                ("file_downloads", down),
                ("file_uploads", up),
                ("terminal", term),
                ("record_terminals", rec),
            ];
            assert_eq!(preview_note(&set), None, "{set:?}");
            let mut off = set.to_vec();
            off.push(("web_preview", false));
            assert_eq!(preview_note(&off), None, "{off:?}");
        }
    }

    #[test]
    fn web_preview_on_names_exactly_the_limits_in_effect() {
        let limits = [
            ("file_downloads", false, "Downloads off (`file_downloads`)"),
            ("file_uploads", false, "Uploads off (`file_uploads`)"),
            ("terminal", false, "Terminal off (`terminal`)"),
            (
                "record_terminals",
                true,
                "Terminal records on (`record_terminals`)",
            ),
        ];
        for bits in 0..16u8 {
            let on: Vec<bool> = (0..4).map(|i| bits & (1 << i) != 0).collect();
            let mut set = vec![("web_preview", true)];
            for (i, &(name, limit, _)) in limits.iter().enumerate() {
                set.push((name, if on[i] { limit } else { !limit }));
            }
            let note = preview_note(&set);
            if bits == 0 {
                assert_eq!(note, None, "no limit to get around");
                continue;
            }
            let note = note.unwrap();
            for (i, &(_, _, said)) in limits.iter().enumerate() {
                assert_eq!(note.contains(said), on[i], "{said} in {note}");
            }
            assert!(
                note.starts_with("assignment.yml turns `web_preview` on"),
                "{note}"
            );
            assert!(note.ends_with("\n  help: leave `web_preview` off for exams and any assignment that relies on these limits"), "{note}");
        }
    }

    #[test]
    fn the_web_preview_note_says_how_each_limit_is_got_around() {
        let all = [
            ("web_preview", true),
            ("file_downloads", false),
            ("file_uploads", false),
            ("terminal", false),
            ("record_terminals", true),
        ];
        assert_eq!(
            preview_note(&all).unwrap(),
            "assignment.yml turns `web_preview` on (`environment.platform.params`), so \
             students can open web servers they run in the workspace in their browser \
             (`/proxy/<port>/`). Those pages run outside code-server's controls, so they get \
             around these limits:\n\
             - Downloads off (`file_downloads`): a file server the student starts, e.g. \
             `python3 -m http.server 8000`, lets their browser download any file in the \
             workspace\n\
             - Uploads off (`file_uploads`): a page with an upload form saves whatever their \
             browser sends, even files it fetched from the internet, so files get in when the \
             workspace has no internet access\n\
             - Terminal off (`terminal`): a program they run some other way, from a notebook \
             or in the debug console, can serve a terminal as a web page, which gives them a \
             shell\n\
             - Terminal records on (`record_terminals`): what they type in a terminal served \
             as a web page isn't recorded; the programs it starts are still sampled, so staff \
             see what ran but not what was typed\n  \
             help: leave `web_preview` off for exams and any assignment that relies on these \
             limits",
            "every limit on"
        );
        let defaults = preview_note(&[("web_preview", true)]).unwrap();
        let bullets: Vec<&str> = defaults
            .lines()
            .filter_map(|l| l.strip_prefix("- "))
            .map(|l| l.split_once(':').unwrap().0)
            .collect();
        assert_eq!(
            bullets,
            [
                "Downloads off (`file_downloads`)",
                "Uploads off (`file_uploads`)",
                "Terminal records on (`record_terminals`)",
            ],
            "the recipe's defaults: the terminal is on"
        );
    }

    #[test]
    fn the_web_preview_note_says_a_served_terminal_is_a_shell() {
        let note = preview_note(&[
            ("web_preview", true),
            ("file_downloads", true),
            ("file_uploads", true),
            ("terminal", false),
            ("record_terminals", false),
        ])
        .unwrap();
        assert!(
            note.contains(
                "they get around these limits:\n- Terminal off (`terminal`): a program they \
                 run some other way, from a notebook or in the debug console, can serve a \
                 terminal as a web page, which gives them a shell\n  help:"
            ),
            "{note}"
        );
    }

    #[test]
    fn the_web_preview_note_says_where_it_was_turned_on() {
        let ps = of_platform(&params(WORKSPACE), &HashMap::new()).unwrap();
        let on = edits(&[("web_preview", RuntimeValue::Bool(true))]);
        let course = web_preview_note(&layered(&ps, &on, None)).unwrap();
        assert!(
            course.starts_with("the course's policy turns Web preview on,"),
            "{course}"
        );
        let own = web_preview_note(&layered(&ps, &ParamEdits::new(), Some(&on))).unwrap();
        assert!(
            own.starts_with("this student's own policy turns Web preview on,"),
            "{own}"
        );
        let by_default = of_platform(
            &params(&WORKSPACE.replace(
                "default: false, runtime: true, label: Web",
                "default: true, runtime: true, label: Web",
            )),
            &HashMap::new(),
        )
        .unwrap();
        let recipe = web_preview_note(&layered(&by_default, &ParamEdits::new(), None)).unwrap();
        assert!(
            recipe.starts_with("the workspace recipe turns `web_preview` on by default,"),
            "{recipe}"
        );
    }

    #[test]
    fn a_platform_without_web_preview_or_its_limits_never_notes() {
        let ps = of_platform(&params(TRANSFER), &HashMap::new()).unwrap();
        assert_eq!(
            web_preview_note(&layered(&ps, &ParamEdits::new(), None)),
            None
        );
        let only = of_platform(
            &params("web_preview: {type: bool, default: true, runtime: true, label: Web preview}"),
            &HashMap::new(),
        )
        .unwrap();
        assert_eq!(
            web_preview_note(&layered(&only, &ParamEdits::new(), None)),
            None
        );
    }
}
