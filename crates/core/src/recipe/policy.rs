//! The `policy:` block: when submissions are accepted (`dates`), how many
//! attempts a student gets and which counts, and, for workspace assignments,
//! the `workspace:` group (the time limit and the rest). Everything is
//! optional; the file's values are defaults that a course can edit field by
//! field, and a student's own policy edits the course's. What students see of
//! their results is the tests' own (`@visibility`); `results:` here is retired.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::limits::{
    Counting, Length, Limit, NewAttempt, Resources, Size, TimeLimitEdit, ViewFiles, Warnings,
};
use super::platform::PlatformKind;
use super::runtime::ParamEdits;
use crate::results::Visibility;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AssignmentPolicy {
    #[serde(default)]
    pub dates: Dates,
    /// How many attempts a student gets (default unlimited).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempts: Option<Limit>,
    /// Which attempt counts (default latest).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub which_attempt_counts: Option<Counting>,
    /// Workspace assignments only (refused on others at upload).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<WorkspacePolicy>,
    /// Retired (visibility lives in the tests): read, and ignored, in builds
    /// stored before; refused in uploads (see [`AssignmentPolicy::problems`]).
    #[serde(default, skip_serializing)]
    pub results: Option<Retired>,
}

impl AssignmentPolicy {
    /// What an upload's `policy:` block may not say, for an assignment on
    /// `platform`.
    pub fn problems(&self, platform: &PlatformKind) -> Vec<String> {
        let mut out = Vec::new();
        if self.results.is_some() {
            out.push(
                "policy.results: visibility lives in the tests now (@visibility on each \
                 test); remove policy.results and upload again"
                    .to_owned(),
            );
        }
        if self.workspace.is_some() && *platform != PlatformKind::Workspace {
            out.push(format!(
                "policy.workspace: only workspace assignments have workspace settings, and \
                 this one's platform is {}; remove policy.workspace, or make it \
                 environment.platform.kind: workspace",
                platform.as_str()
            ));
        }
        out
    }

    /// The file's value of a policy key (see [`KEYS`]), as text.
    pub fn key(&self, key: &str) -> Option<String> {
        let w = self.workspace.as_ref();
        match key {
            "attempts" => self.attempts.map(|v| v.to_string()),
            "which_attempt_counts" => self.which_attempt_counts.map(|v| v.to_string()),
            "time_limit" => w?.time_limit.map(|v| v.to_string()),
            "pausable" => w?.pausable.map(|v| v.to_string()),
            "new_attempt" => w?.new_attempt.map(|v| v.to_string()),
            "submissions_per_attempt" => w?.submissions_per_attempt.map(|v| v.to_string()),
            "which_submission_counts" => w?.which_submission_counts.map(|v| v.to_string()),
            "warnings" => w?.warnings.as_ref().map(ToString::to_string),
            "view_files" => w?.view_files.map(|v| v.to_string()),
            "snapshot_limit" => w?.snapshot_limit.map(|v| v.to_string()),
            "terminal_output_limit" => w?.terminal_output_limit.map(|v| v.to_string()),
            _ => None,
        }
    }
}

/// The `workspace:` group: settings only a workspace assignment has. Each is
/// optional; [`Rules`] has the defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspacePolicy {
    /// How long an attempt lasts from when its workspace is first ready.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_limit: Option<Length>,
    /// Whether Pause stops the workspace and the clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pausable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_attempt: Option<NewAttempt>,
    /// How many submissions an attempt takes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submissions_per_attempt: Option<Limit>,
    /// Which submission of an attempt counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub which_submission_counts: Option<Counting>,
    /// When warnings come before the end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warnings: Option<Warnings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_files: Option<ViewFiles>,
    /// The largest workspace a checkpoint or snapshot takes, counted after
    /// the rebuildable folders and `snapshot.exclude`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_limit: Option<Size>,
    /// The most terminal output an attempt's terminal record keeps; past
    /// it, the first and last megabyte (commands are always kept).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_output_limit: Option<Size>,
    /// The file's alone: courses and students don't edit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<Resources>,
}

/// The policy keys besides the dates and resources, as the api, the CSV and
/// `hammer` name them. Those from `time_limit` on are the workspace group's.
pub const KEYS: [&str; 11] = [
    "attempts",
    "which_attempt_counts",
    "time_limit",
    "pausable",
    "new_attempt",
    "submissions_per_attempt",
    "which_submission_counts",
    "warnings",
    "view_files",
    "snapshot_limit",
    "terminal_output_limit",
];

/// Whether `key` belongs to the workspace group.
pub fn workspace_key(key: &str) -> bool {
    KEYS[2..].contains(&key)
}

/// A retired block, whatever it held.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Retired;

impl<'de> Deserialize<'de> for Retired {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        serde::de::IgnoredAny::deserialize(d)?;
        Ok(Retired)
    }
}

/// When submissions are accepted. Each field is optional; with none set
/// anywhere, the assignment is closed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, try_from = "RawDates")]
pub struct Dates {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open: Option<Open>,
    /// After this, submissions are late.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due: Option<Instant>,
    /// After this, submissions are refused (default: `due`); `always` takes
    /// late work forever.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub late_due: Option<Late>,
}

/// A course's edits to an assignment's dates, field by field. Unlike
/// [`Dates`], they needn't make sense alone (a `late_due` over the file's
/// `due`); the merged dates are checked.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DateEdits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<Open>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<Deadline>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub late_due: Option<LateEdit>,
}

impl DateEdits {
    pub fn is_empty(&self) -> bool {
        self.open.is_none() && self.due.is_none() && self.late_due.is_none()
    }
}

/// Edits to an assignment's policy, group by group (the course's over the
/// file's, a student's own over the course's), as stored:
/// `{"dates": {...}, "attempts": 2, "workspace": {...}}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyEdits {
    #[serde(default)]
    pub dates: DateEdits,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempts: Option<Limit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub which_attempt_counts: Option<Counting>,
    #[serde(default, skip_serializing_if = "WorkspaceEdits::is_empty")]
    pub workspace: WorkspaceEdits,
}

/// Edits of the workspace group. A time limit may be `none` (no limit), and a
/// student's own may be a multiplier of the course's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceEdits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_limit: Option<TimeLimitEdit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pausable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_attempt: Option<NewAttempt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submissions_per_attempt: Option<Limit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub which_submission_counts: Option<Counting>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warnings: Option<Warnings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_files: Option<ViewFiles>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_limit: Option<Size>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_output_limit: Option<Size>,
    /// The workspace platform's runtime params, by name.
    #[serde(default, skip_serializing_if = "ParamEdits::is_empty")]
    pub params: ParamEdits,
}

impl WorkspaceEdits {
    pub fn is_empty(&self) -> bool {
        *self == WorkspaceEdits::default()
    }
}

fn parsed<T: std::str::FromStr<Err = String>>(key: &str, text: &str) -> Result<T, String> {
    text.parse().map_err(|e| format!("{key}: {e}"))
}

impl PolicyEdits {
    /// Whether any of the workspace group is edited.
    pub fn has_workspace(&self) -> bool {
        !self.workspace.is_empty()
    }

    /// An edit of a policy key (see [`KEYS`]), as text.
    pub fn key(&self, key: &str) -> Option<String> {
        let w = &self.workspace;
        match key {
            "attempts" => self.attempts.map(|v| v.to_string()),
            "which_attempt_counts" => self.which_attempt_counts.map(|v| v.to_string()),
            "time_limit" => w.time_limit.map(|v| v.to_string()),
            "pausable" => w.pausable.map(|v| v.to_string()),
            "new_attempt" => w.new_attempt.map(|v| v.to_string()),
            "submissions_per_attempt" => w.submissions_per_attempt.map(|v| v.to_string()),
            "which_submission_counts" => w.which_submission_counts.map(|v| v.to_string()),
            "warnings" => w.warnings.as_ref().map(ToString::to_string),
            "view_files" => w.view_files.map(|v| v.to_string()),
            "snapshot_limit" => w.snapshot_limit.map(|v| v.to_string()),
            "terminal_output_limit" => w.terminal_output_limit.map(|v| v.to_string()),
            _ => None,
        }
    }

    /// Edit a policy key from its text (`2`, `unlimited`, `90m`, `1.5x`,
    /// `true`, `15m,5m,1m`, …).
    pub fn set_key(&mut self, key: &str, text: &str) -> Result<(), String> {
        let w = &mut self.workspace;
        match key {
            "attempts" => self.attempts = Some(parsed(key, text)?),
            "which_attempt_counts" => self.which_attempt_counts = Some(parsed(key, text)?),
            "time_limit" => w.time_limit = Some(parsed(key, text)?),
            "pausable" => {
                w.pausable = Some(match text.trim() {
                    "true" | "yes" => true,
                    "false" | "no" => false,
                    _ => return Err(format!("pausable: {text:?} isn't true or false")),
                })
            }
            "new_attempt" => w.new_attempt = Some(parsed(key, text)?),
            "submissions_per_attempt" => w.submissions_per_attempt = Some(parsed(key, text)?),
            "which_submission_counts" => w.which_submission_counts = Some(parsed(key, text)?),
            "warnings" => w.warnings = Some(parsed(key, text)?),
            "view_files" => w.view_files = Some(parsed(key, text)?),
            "snapshot_limit" => w.snapshot_limit = Some(parsed(key, text)?),
            "terminal_output_limit" => w.terminal_output_limit = Some(parsed(key, text)?),
            _ => return Err(format!("{key:?} isn't a policy setting")),
        }
        Ok(())
    }

    /// Drop the edit of a policy key; false if there's no such key.
    pub fn clear_key(&mut self, key: &str) -> bool {
        let w = &mut self.workspace;
        match key {
            "attempts" => self.attempts = None,
            "which_attempt_counts" => self.which_attempt_counts = None,
            "time_limit" => w.time_limit = None,
            "pausable" => w.pausable = None,
            "new_attempt" => w.new_attempt = None,
            "submissions_per_attempt" => w.submissions_per_attempt = None,
            "which_submission_counts" => w.which_submission_counts = None,
            "warnings" => w.warnings = None,
            "view_files" => w.view_files = None,
            "snapshot_limit" => w.snapshot_limit = None,
            "terminal_output_limit" => w.terminal_output_limit = None,
            _ => return false,
        }
        true
    }

    /// What a course's edits may not say: its time limit is a length (or
    /// `none`), not a multiplier.
    pub fn course_problem(&self) -> Option<String> {
        matches!(self.workspace.time_limit, Some(TimeLimitEdit::Times(_))).then(|| {
            "time_limit: a multiplier is for a student's own time limit; give the course a \
             length, e.g. 90m"
                .to_owned()
        })
    }
}

/// The limits in effect for a student (or the course): the student's own,
/// then the course's, then the file's, then the defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    pub attempts: Limit,
    pub which_attempt_counts: Counting,
    /// `None`: untimed.
    pub time_limit: Option<Length>,
    pub pausable: bool,
    pub new_attempt: NewAttempt,
    pub submissions_per_attempt: Limit,
    pub which_submission_counts: Counting,
    pub warnings: Warnings,
    pub view_files: ViewFiles,
    pub snapshot_limit: Size,
    pub terminal_output_limit: Size,
}

/// The largest workspace copy, unless a policy says otherwise.
pub const SNAPSHOT_LIMIT: Size = Size::bytes(200_000_000);

/// The most terminal output an attempt's record keeps, unless a policy says
/// otherwise.
pub const TERMINAL_OUTPUT_LIMIT: Size = Size::bytes(10_000_000);

impl Default for Rules {
    fn default() -> Self {
        Rules {
            attempts: Limit::Unlimited,
            which_attempt_counts: Counting::Latest,
            time_limit: None,
            pausable: false,
            new_attempt: NewAttempt::Fresh,
            submissions_per_attempt: Limit::Unlimited,
            which_submission_counts: Counting::Latest,
            warnings: Warnings::default(),
            view_files: ViewFiles::Visible,
            snapshot_limit: SNAPSHOT_LIMIT,
            terminal_output_limit: TERMINAL_OUTPUT_LIMIT,
        }
    }
}

impl Rules {
    /// The rules in effect: `own` over `course` over `file`. A multiplier
    /// multiplies the course's limit, so it follows the course's changes.
    pub fn of(file: &AssignmentPolicy, course: &PolicyEdits, own: Option<&PolicyEdits>) -> Rules {
        let d = Rules::default();
        let fw = file.workspace.clone().unwrap_or_default();
        let (cw, ow) = (&course.workspace, own.map(|o| &o.workspace));
        let course_limit = match cw.time_limit {
            Some(e) => e.over(fw.time_limit),
            None => fw.time_limit,
        };
        Rules {
            attempts: own
                .and_then(|o| o.attempts)
                .or(course.attempts)
                .or(file.attempts)
                .unwrap_or(d.attempts),
            which_attempt_counts: own
                .and_then(|o| o.which_attempt_counts)
                .or(course.which_attempt_counts)
                .or(file.which_attempt_counts)
                .unwrap_or(d.which_attempt_counts),
            time_limit: match ow.and_then(|w| w.time_limit) {
                Some(e) => e.over(course_limit),
                None => course_limit,
            },
            pausable: ow
                .and_then(|w| w.pausable)
                .or(cw.pausable)
                .or(fw.pausable)
                .unwrap_or(d.pausable),
            new_attempt: ow
                .and_then(|w| w.new_attempt)
                .or(cw.new_attempt)
                .or(fw.new_attempt)
                .unwrap_or(d.new_attempt),
            submissions_per_attempt: ow
                .and_then(|w| w.submissions_per_attempt)
                .or(cw.submissions_per_attempt)
                .or(fw.submissions_per_attempt)
                .unwrap_or(d.submissions_per_attempt),
            which_submission_counts: ow
                .and_then(|w| w.which_submission_counts)
                .or(cw.which_submission_counts)
                .or(fw.which_submission_counts)
                .unwrap_or(d.which_submission_counts),
            warnings: ow
                .and_then(|w| w.warnings.clone())
                .or_else(|| cw.warnings.clone())
                .or(fw.warnings)
                .unwrap_or(d.warnings),
            view_files: ow
                .and_then(|w| w.view_files)
                .or(cw.view_files)
                .or(fw.view_files)
                .unwrap_or(d.view_files),
            snapshot_limit: ow
                .and_then(|w| w.snapshot_limit)
                .or(cw.snapshot_limit)
                .or(fw.snapshot_limit)
                .unwrap_or(d.snapshot_limit),
            terminal_output_limit: ow
                .and_then(|w| w.terminal_output_limit)
                .or(cw.terminal_output_limit)
                .or(fw.terminal_output_limit)
                .unwrap_or(d.terminal_output_limit),
        }
    }

    /// [`Rules::of`] the policies as stored: the build's file (`None`
    /// without a build), the course's edits and a student's own, as JSON.
    pub fn of_json(file: Option<&str>, course: &str, own: Option<&str>) -> Result<Rules, String> {
        let file: AssignmentPolicy = match file {
            Some(f) => serde_json::from_str(f).map_err(|e| format!("the file's policy: {e}"))?,
            None => AssignmentPolicy::default(),
        };
        let course: PolicyEdits =
            serde_json::from_str(course).map_err(|e| format!("the course's policy: {e}"))?;
        let own: Option<PolicyEdits> = own
            .map(serde_json::from_str)
            .transpose()
            .map_err(|e| format!("a student's own policy: {e}"))?;
        Ok(Rules::of(&file, &course, own.as_ref()))
    }

    /// The counting rules within and across attempts.
    pub fn counting(&self) -> crate::counting::Rule {
        crate::counting::Rule {
            attempt: self.which_attempt_counts,
            submission: self.which_submission_counts,
        }
    }

    /// A key's value in effect, as text (`none` for no time limit).
    pub fn key(&self, key: &str) -> String {
        match key {
            "attempts" => self.attempts.to_string(),
            "which_attempt_counts" => self.which_attempt_counts.to_string(),
            "time_limit" => self
                .time_limit
                .map_or_else(|| "none".to_owned(), |l| l.to_string()),
            "pausable" => self.pausable.to_string(),
            "new_attempt" => self.new_attempt.to_string(),
            "submissions_per_attempt" => self.submissions_per_attempt.to_string(),
            "which_submission_counts" => self.which_submission_counts.to_string(),
            "warnings" => self.warnings.to_string(),
            "view_files" => self.view_files.to_string(),
            "snapshot_limit" => self.snapshot_limit.to_string(),
            "terminal_output_limit" => self.terminal_output_limit.to_string(),
            _ => String::new(),
        }
    }
}

/// An edit of a deadline: a time, or `none` (no deadline, whatever is below).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub enum Deadline {
    None,
    At(Instant),
}

impl Deadline {
    pub fn at(self) -> Option<Instant> {
        match self {
            Deadline::None => None,
            Deadline::At(i) => Some(i),
        }
    }
}

impl TryFrom<String> for Deadline {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        if s == "none" {
            Ok(Deadline::None)
        } else {
            Instant::try_from(s).map(Deadline::At)
        }
    }
}

impl From<Deadline> for String {
    fn from(d: Deadline) -> Self {
        match d {
            Deadline::None => "none".to_owned(),
            Deadline::At(i) => i.into(),
        }
    }
}

/// When late submissions stop: a time, or `always` (never).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub enum Late {
    Always,
    At(Instant),
}

impl Late {
    pub fn at(self) -> Option<Instant> {
        match self {
            Late::Always => None,
            Late::At(i) => Some(i),
        }
    }
}

impl TryFrom<String> for Late {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        if s == "always" {
            Ok(Late::Always)
        } else {
            Instant::try_from(s).map(Late::At)
        }
    }
}

impl From<Late> for String {
    fn from(l: Late) -> Self {
        match l {
            Late::Always => "always".to_owned(),
            Late::At(i) => i.into(),
        }
    }
}

/// An edit of when late submissions stop: a time, `always`, or `none` (no
/// late work, whatever is below).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub enum LateEdit {
    None,
    Set(Late),
}

impl LateEdit {
    pub fn late(self) -> Option<Late> {
        match self {
            LateEdit::None => None,
            LateEdit::Set(l) => Some(l),
        }
    }
}

impl TryFrom<String> for LateEdit {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        if s == "none" {
            Ok(LateEdit::None)
        } else {
            Late::try_from(s).map(LateEdit::Set)
        }
    }
}

impl From<LateEdit> for String {
    fn from(e: LateEdit) -> Self {
        match e {
            LateEdit::None => "none".to_owned(),
            LateEdit::Set(l) => l.into(),
        }
    }
}

/// When submissions open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub enum Open {
    /// From now on (an open-ended assignment, unless it has a due date).
    Always,
    At(Instant),
}

/// A moment written in RFC 3339 with its offset (`2026-09-08T23:59:00-04:00`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct Instant(pub OffsetDateTime);

impl TryFrom<String> for Instant {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        OffsetDateTime::parse(&s, &Rfc3339).map(Instant).map_err(|_| {
            format!(
                "{s:?} isn't a date with an offset (RFC 3339), e.g. \"2026-09-08T23:59:00-04:00\""
            )
        })
    }
}

impl From<Instant> for String {
    fn from(i: Instant) -> Self {
        i.0.format(&Rfc3339).unwrap_or_default()
    }
}

impl TryFrom<String> for Open {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        if s == "always" {
            Ok(Open::Always)
        } else {
            Instant::try_from(s).map(Open::At)
        }
    }
}

impl From<Open> for String {
    fn from(o: Open) -> Self {
        match o {
            Open::Always => "always".to_owned(),
            Open::At(i) => i.into(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDates {
    open: Option<Open>,
    due: Option<Instant>,
    late_due: Option<Late>,
}

impl TryFrom<RawDates> for Dates {
    type Error = String;

    fn try_from(raw: RawDates) -> Result<Self, Self::Error> {
        Dates {
            open: raw.open,
            due: raw.due,
            late_due: raw.late_due,
        }
        .checked()
    }
}

/// Whether a submission is accepted now, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Acceptance {
    OnTime,
    Late,
    /// Refused, with the reason to show.
    Closed(String),
}

impl Dates {
    /// The dates make sense: a late window needs a due date, and the order
    /// is open ≤ due ≤ late_due.
    pub fn checked(self) -> Result<Self, String> {
        if self.late_due.is_some() && self.due.is_none() {
            return Err("late_due needs a due date".to_owned());
        }
        if let (Some(Open::At(open)), Some(due)) = (self.open, self.due)
            && open > due
        {
            return Err("open is after due".to_owned());
        }
        if let (Some(due), Some(Late::At(late))) = (self.due, self.late_due)
            && due > late
        {
            return Err("due is after late_due".to_owned());
        }
        Ok(self)
    }

    /// The course's edits over the file's defaults, field by field (unchecked:
    /// call [`checked`](Self::checked) before saving edits).
    pub fn merged(file: &Dates, course: &DateEdits) -> Dates {
        Dates::over(file, course)
    }

    /// `edits` over `base`, field by field: the file's dates under the
    /// course's, those under a student's own. No due date means no late
    /// window either.
    pub fn over(base: &Dates, edits: &DateEdits) -> Dates {
        let due = match edits.due {
            Some(d) => d.at(),
            None => base.due,
        };
        let late_due = match (edits.due, edits.late_due) {
            (Some(Deadline::None), _) => None,
            (_, Some(l)) => l.late(),
            (_, None) => base.late_due,
        };
        Dates {
            open: edits.open.or(base.open),
            due,
            late_due: late_due.filter(|_| due.is_some()),
        }
    }

    /// Someone's dates: `own` (a student's own) over the course's edits over
    /// the file's, field by field.
    pub fn layered(file: &Dates, course: &DateEdits, own: Option<&DateEdits>) -> Dates {
        let course = Dates::merged(file, course);
        match own {
            Some(own) => Dates::over(&course, own),
            None => course,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.open.is_none() && self.due.is_none() && self.late_due.is_none()
    }

    /// The last moment submissions are accepted (`late_due`, else `due`), if
    /// any: late work taken `always` never ends.
    pub fn end(&self) -> Option<OffsetDateTime> {
        match self.late_due {
            Some(late) => late.at().map(|i| i.0),
            None => self.due.map(|i| i.0),
        }
    }

    /// Whether a submission at `now` is accepted.
    pub fn acceptance(&self, now: OffsetDateTime) -> Acceptance {
        if self.is_empty() {
            return Acceptance::Closed("it isn't open yet: no dates set".to_owned());
        }
        match self.open {
            Some(Open::At(open)) if now < open.0 => {
                return Acceptance::Closed(format!("it opens at {}", String::from(open)));
            }
            // A due date alone opens it right away.
            None | Some(_) => {}
        }
        if let Some(end) = self.end()
            && now > end
        {
            return Acceptance::Closed("it's closed: the deadline has passed".to_owned());
        }
        match self.due {
            Some(due) if now > due.0 => Acceptance::Late,
            _ => Acceptance::OnTime,
        }
    }

    /// [`acceptance`](Self::acceptance) as a value to badge.
    pub fn window(&self, now: OffsetDateTime) -> crate::api::Window {
        use crate::api::Window;
        if self.is_empty() {
            return Window::NoDates;
        }
        match (self.open, self.acceptance(now)) {
            (_, Acceptance::OnTime) => Window::Open,
            (_, Acceptance::Late) => Window::OpenLate,
            (Some(Open::At(open)), Acceptance::Closed(_)) if now < open.0 => Window::Upcoming,
            (_, Acceptance::Closed(_)) => Window::Closed,
        }
    }

    /// Whether `after_end` results are visible at `now`.
    pub fn ended(&self, now: OffsetDateTime) -> bool {
        self.end().is_some_and(|end| now > end)
    }

    /// How far past the due date a submission counted at `at` is (`None` if
    /// on time, or there's no due date).
    pub fn late_by(&self, at: OffsetDateTime) -> Option<time::Duration> {
        let due = self.due?.0;
        (at > due).then(|| at - due)
    }
}

/// A duration in its two largest units, e.g. "2 hours 14 minutes", "4 days".
pub fn spoken(d: time::Duration) -> String {
    let secs = d.whole_seconds().max(0);
    let units = [
        (secs / 86_400, "day"),
        (secs / 3_600 % 24, "hour"),
        (secs / 60 % 60, "minute"),
        (secs % 60, "second"),
    ];
    let first = units.iter().position(|(n, _)| *n > 0).unwrap_or(3);
    units[first..]
        .iter()
        .take(2)
        .enumerate()
        .filter(|(i, (n, _))| *i == 0 || *n > 0)
        .map(|(_, (n, unit))| format!("{n} {unit}{}", if *n == 1 { "" } else { "s" }))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether students see something now, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Shown {
    pub shown: bool,
    pub why: String,
}

impl Visibility {
    /// [`shown`](Self::shown) with the reason, for instructors inspecting
    /// what students see. `end` is the last accepted time, if there is one.
    pub fn shown_now(
        self,
        end: Option<OffsetDateTime>,
        now: OffsetDateTime,
        released: bool,
    ) -> Shown {
        let ended = end.is_some_and(|e| now > e);
        let end_text = end.map(|e| String::from(Instant(e)));
        let why = match self {
            Visibility::Visible => "always shown".to_owned(),
            Visibility::Hidden => "never shown to students".to_owned(),
            Visibility::AfterEnd if released => "shown: results are released".to_owned(),
            Visibility::AfterEnd => match (ended, end_text) {
                (true, Some(e)) => format!("shown: the assignment ended at {e}"),
                (false, Some(e)) => format!("not yet: until the end ({e}) or release"),
                (_, None) => "not yet: no end date, so only on release".to_owned(),
            },
            Visibility::AfterPublish if released => "shown: results are released".to_owned(),
            Visibility::AfterPublish => "not yet: until results are released".to_owned(),
        };
        Shown {
            shown: self.shown(ended, released),
            why,
        }
    }
}

impl Visibility {
    /// Whether a student sees this now: `after_end` once the assignment has
    /// ended (or results are released), `after_publish` only once released.
    pub fn shown(self, ended: bool, released: bool) -> bool {
        match self {
            Visibility::Visible => true,
            Visibility::Hidden => false,
            Visibility::AfterEnd => ended || released,
            Visibility::AfterPublish => released,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_layer_field_by_field_and_none_removes_a_deadline() {
        let at = |s: &str| Instant::try_from(s.to_owned()).unwrap();
        let file = Dates {
            open: Some(Open::Always),
            due: Some(at("2026-10-20T23:59:00Z")),
            late_due: Some(Late::At(at("2026-10-22T23:59:00Z"))),
        };
        let course: DateEdits = serde_json::from_str(r#"{"due": "2026-10-21T23:59:00Z"}"#).unwrap();
        let student: DateEdits =
            serde_json::from_str(r#"{"late_due": "2026-10-25T23:59:00Z"}"#).unwrap();
        let mine = Dates::over(&Dates::merged(&file, &course), &student);
        assert_eq!(
            (mine.due, mine.late_due),
            (
                Some(at("2026-10-21T23:59:00Z")),
                Some(Late::At(at("2026-10-25T23:59:00Z")))
            )
        );
        let none: DateEdits = serde_json::from_str(r#"{"due": "none"}"#).unwrap();
        let open_ended = Dates::merged(&file, &none);
        assert_eq!(
            (open_ended.due, open_ended.late_due),
            (None, None),
            "no due, no late window"
        );
        assert_eq!(serde_json::to_string(&none).unwrap(), r#"{"due":"none"}"#);
        let no_late: DateEdits = serde_json::from_str(r#"{"late_due": "none"}"#).unwrap();
        assert_eq!(Dates::merged(&file, &no_late).late_due, None);
        assert_eq!(Dates::merged(&file, &no_late).due, file.due);
    }

    #[test]
    fn someones_dates_are_their_own_over_the_courses_over_the_files() {
        let at = |s: &str| Instant::try_from(s.to_owned()).unwrap();
        let file: Dates = serde_json::from_str(
            r#"{"open": "2026-10-01T09:00:00Z", "due": "2026-10-20T23:59:00Z"}"#,
        )
        .unwrap();
        let course: DateEdits = serde_json::from_str(r#"{"due": "2026-10-21T23:59:00Z"}"#).unwrap();
        let own: DateEdits =
            serde_json::from_str(r#"{"late_due": "2026-10-25T23:59:00Z"}"#).unwrap();
        assert_eq!(
            Dates::layered(&file, &course, None),
            Dates::merged(&file, &course),
            "no own policy: the course's"
        );
        let mine = Dates::layered(&file, &course, Some(&own));
        assert_eq!(mine.open, Some(Open::At(at("2026-10-01T09:00:00Z"))));
        assert_eq!(mine.due, Some(at("2026-10-21T23:59:00Z")));
        assert_eq!(mine.late_due, Some(Late::At(at("2026-10-25T23:59:00Z"))));
        let none: DateEdits = serde_json::from_str(r#"{"due": "none"}"#).unwrap();
        assert_eq!(
            Dates::layered(&file, &none, Some(&own)).late_due,
            None,
            "the course took the due date away: no late window, even their own"
        );
    }

    #[test]
    fn late_work_taken_always_never_closes_or_ends() {
        let at = |s: &str| OffsetDateTime::parse(s, &Rfc3339).unwrap();
        let dates: Dates =
            serde_yaml::from_str("due: \"2026-10-20T23:59:00Z\"\nlate_due: always\n").unwrap();
        assert_eq!(dates.late_due, Some(Late::Always));
        let years_on = at("2036-01-01T00:00:00Z");
        assert_eq!(dates.acceptance(years_on), Acceptance::Late);
        assert_eq!(dates.end(), None);
        assert!(!dates.ended(years_on), "after_end waits for a release");
        assert_eq!(
            Dates::over(
                &dates,
                &serde_json::from_str(r#"{"late_due": "none"}"#).unwrap()
            )
            .end(),
            Some(at("2026-10-20T23:59:00Z")),
            "a student's `none` takes the late window away"
        );
        let edit: DateEdits = serde_json::from_str(r#"{"late_due": "always"}"#).unwrap();
        assert_eq!(
            serde_json::to_string(&edit).unwrap(),
            r#"{"late_due":"always"}"#
        );
        assert!(
            serde_yaml::from_str::<Dates>("late_due: always\n").is_err(),
            "needs a due date"
        );
        assert!(
            serde_json::from_str::<DateEdits>(r#"{"due": "always"}"#).is_err(),
            "due can't be always"
        );
    }

    fn policy(yaml: &str) -> Result<AssignmentPolicy, String> {
        serde_yaml::from_str(yaml).map_err(|e| e.to_string())
    }

    fn at(s: &str) -> OffsetDateTime {
        OffsetDateTime::parse(s, &Rfc3339).unwrap()
    }

    const DATES: &str = "dates:\n  open: \"2026-09-01T14:00:00-04:00\"\n  due: \"2026-09-08T23:59:00-04:00\"\n  late_due: \"2026-09-10T23:59:00-04:00\"\n";

    #[test]
    fn dates_parse_with_offsets_only() {
        let p = policy(DATES).unwrap();
        assert_eq!(p.dates.due.unwrap().0, at("2026-09-09T03:59:00Z"));
        let err = policy("dates:\n  due: \"2026-09-08T23:59:00\"\n").unwrap_err();
        assert!(err.contains("offset"), "{err}");
        assert_eq!(
            policy("dates:\n  open: always\n").unwrap().dates.open,
            Some(Open::Always)
        );
    }

    #[test]
    fn dates_must_be_in_order() {
        let err =
            policy("dates:\n  open: \"2026-09-09T00:00:00Z\"\n  due: \"2026-09-08T00:00:00Z\"\n")
                .unwrap_err();
        assert!(err.contains("open is after due"), "{err}");
        let err = policy("dates:\n  late_due: \"2026-09-08T00:00:00Z\"\n").unwrap_err();
        assert!(err.contains("needs a due date"), "{err}");
    }

    #[test]
    fn lateness_is_measured_from_the_due_date() {
        let d = policy(DATES).unwrap().dates;
        let due = d.due.unwrap().0;
        assert_eq!(d.late_by(due), None, "on the dot is on time");
        assert_eq!(
            d.late_by(due + time::Duration::minutes(134)),
            Some(time::Duration::minutes(134))
        );
        assert_eq!(Dates::default().late_by(due), None, "no due date");
    }

    #[test]
    fn durations_are_said_in_two_units() {
        let s = |secs: i64| spoken(time::Duration::seconds(secs));
        assert_eq!(s(134 * 60), "2 hours 14 minutes");
        assert_eq!(s(4 * 86_400), "4 days");
        assert_eq!(s(86_400 + 3 * 3600 + 59), "1 day 3 hours");
        assert_eq!(s(65), "1 minute 5 seconds");
        assert_eq!(s(1), "1 second");
        assert_eq!(s(0), "0 seconds");
        assert_eq!(
            s(86_400 + 59),
            "1 day",
            "the second unit, when zero, is left out"
        );
    }

    #[test]
    fn acceptance_follows_the_window() {
        let d = policy(DATES).unwrap().dates;
        assert!(
            matches!(d.acceptance(at("2026-08-31T12:00:00Z")), Acceptance::Closed(r) if r.contains("opens at"))
        );
        assert_eq!(d.acceptance(at("2026-09-05T12:00:00Z")), Acceptance::OnTime);
        assert_eq!(d.acceptance(at("2026-09-09T12:00:00Z")), Acceptance::Late);
        assert!(
            matches!(d.acceptance(at("2026-09-12T12:00:00Z")), Acceptance::Closed(r) if r.contains("deadline"))
        );
        assert!(!d.ended(at("2026-09-09T12:00:00Z")) && d.ended(at("2026-09-12T12:00:00Z")));
    }

    #[test]
    fn the_window_names_each_stage() {
        use crate::api::Window;
        let d = policy(DATES).unwrap().dates;
        assert_eq!(d.window(at("2026-08-31T12:00:00Z")), Window::Upcoming);
        assert_eq!(d.window(at("2026-09-05T12:00:00Z")), Window::Open);
        assert_eq!(d.window(at("2026-09-09T12:00:00Z")), Window::OpenLate);
        assert_eq!(d.window(at("2026-09-12T12:00:00Z")), Window::Closed);
        assert_eq!(
            Dates::default().window(at("2026-09-05T12:00:00Z")),
            Window::NoDates
        );
    }

    #[test]
    fn undated_is_closed_and_always_is_open_ended() {
        let now = at("2026-09-05T12:00:00Z");
        assert!(
            matches!(Dates::default().acceptance(now), Acceptance::Closed(r) if r.contains("no dates"))
        );
        let always = policy("dates:\n  open: always\n").unwrap().dates;
        assert_eq!(always.acceptance(now), Acceptance::OnTime);
        assert!(!always.ended(now), "no end");
    }

    #[test]
    fn course_edits_override_field_by_field() {
        let file = policy(DATES).unwrap().dates;
        let course = DateEdits {
            due: Some(Deadline::At(Instant(at("2026-09-15T23:59:00-04:00")))),
            ..Default::default()
        };
        let merged = Dates::merged(&file, &course);
        assert_eq!(merged.open, file.open);
        assert_eq!(merged.due, course.due.and_then(Deadline::at));
        assert_eq!(merged.late_due, file.late_due);

        // An edit that needs the file's due date reads back fine on its own.
        let late_only: DateEdits =
            serde_json::from_str(r#"{"late_due": "2026-09-20T23:59:00-04:00"}"#).unwrap();
        assert!(Dates::merged(&file, &late_only).checked().is_ok());
    }

    #[test]
    fn dates_round_trip() {
        let p = policy(DATES).unwrap();
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<AssignmentPolicy>(&json).unwrap(), p);
    }

    #[test]
    fn policy_edits_are_stored_by_group() {
        let edits = PolicyEdits {
            dates: DateEdits {
                due: Some(Deadline::None),
                ..Default::default()
            },
            ..Default::default()
        };
        let json = serde_json::to_string(&edits).unwrap();
        assert_eq!(json, r#"{"dates":{"due":"none"}}"#);
        assert_eq!(serde_json::from_str::<PolicyEdits>(&json).unwrap(), edits);
        assert_eq!(
            serde_json::from_str::<PolicyEdits>("{}").unwrap(),
            PolicyEdits::default(),
            "nothing edited"
        );
        assert!(
            serde_json::from_str::<PolicyEdits>(r#"{"due":"none"}"#).is_err(),
            "dates sit in their group"
        );
    }

    #[test]
    fn runtime_param_edits_sit_in_the_workspace_group() {
        use crate::recipe::runtime::RuntimeValue;
        let mut e = PolicyEdits::default();
        e.workspace
            .params
            .insert("file_uploads".into(), RuntimeValue::Bool(true));
        let json = serde_json::to_string(&e).unwrap();
        assert_eq!(
            json,
            r#"{"dates":{},"workspace":{"params":{"file_uploads":true}}}"#
        );
        assert_eq!(serde_json::from_str::<PolicyEdits>(&json).unwrap(), e);
        assert!(
            e.has_workspace(),
            "refused on an assignment without a session"
        );
    }

    #[test]
    fn edits_of_the_other_keys_are_stored_beside_the_dates() {
        let mut e = PolicyEdits::default();
        e.set_key("attempts", "2").unwrap();
        e.set_key("time_limit", "1.5x").unwrap();
        e.set_key("warnings", "5m,1m").unwrap();
        e.set_key("pausable", "true").unwrap();
        let json = serde_json::to_string(&e).unwrap();
        assert_eq!(
            json,
            r#"{"dates":{},"attempts":2,"workspace":{"time_limit":"1.5x","pausable":true,"warnings":["5m","1m"]}}"#
        );
        assert_eq!(serde_json::from_str::<PolicyEdits>(&json).unwrap(), e);
        assert_eq!(e.key("time_limit").as_deref(), Some("1.5x"));
        assert!(e.has_workspace());
        assert!(e.course_problem().unwrap().contains("multiplier"));
        assert!(
            e.set_key("attempts", "0")
                .unwrap_err()
                .starts_with("attempts:")
        );
        assert!(e.set_key("pausable", "maybe").is_err());
        assert!(
            e.set_key("duration", "90m")
                .unwrap_err()
                .contains("isn't a policy setting")
        );
        for k in KEYS {
            assert!(e.clear_key(k), "{k}");
        }
        assert_eq!(e, PolicyEdits::default());
        assert!(
            serde_json::from_str::<PolicyEdits>(r#"{"workspace":{"resources":{"cpu":2}}}"#)
                .is_err(),
            "resources are the file's alone"
        );
    }

    const LIMITS: &str = "attempts: 3\nwhich_attempt_counts: highest\nworkspace:\n  time_limit: 75m\n  pausable: false\n  new_attempt: continue\n  submissions_per_attempt: unlimited\n  which_submission_counts: highest\n  warnings: [15m, 5m, 1m]\n  view_files: hidden\n  resources: { cpu: 2, memory: 2Gi }\n";

    #[test]
    fn the_limits_and_the_workspace_group_parse() {
        let p = policy(LIMITS).unwrap();
        assert_eq!(p.attempts, Some(Limit::Max(3)));
        assert_eq!(p.which_attempt_counts, Some(Counting::Highest));
        let w = p.workspace.clone().unwrap();
        assert_eq!(w.time_limit, Some(Length::minutes(75)));
        assert_eq!(w.view_files, Some(ViewFiles::Hidden));
        assert_eq!(w.resources.unwrap().to_string(), "cpu 2, memory 2Gi");
        assert_eq!(p.key("time_limit").as_deref(), Some("75m"));
        assert_eq!(p.key("pausable").as_deref(), Some("false"));
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<AssignmentPolicy>(&json).unwrap(), p);
        assert_eq!(
            serde_json::to_string(&policy("dates: { open: always }\n").unwrap()).unwrap(),
            r#"{"dates":{"open":"always"}}"#,
            "unset keys aren't stored"
        );
    }

    #[test]
    fn the_old_key_names_are_refused_with_the_valid_ones() {
        let err = policy("count_attempt: highest\n").unwrap_err();
        assert!(err.contains("unknown field `count_attempt`"), "{err}");
        assert!(err.contains("`which_attempt_counts`"), "{err}");
        let err = policy("workspace:\n  attempt_submissions: 2\n").unwrap_err();
        assert!(err.contains("unknown field `attempt_submissions`"), "{err}");
        assert!(
            err.contains("`submissions_per_attempt`") && err.contains("`which_submission_counts`"),
            "{err}"
        );
    }

    #[test]
    fn unknown_keys_are_refused_in_each_group() {
        let err = policy("duration: 90m\n").unwrap_err();
        assert!(err.contains("unknown field `duration`"), "{err}");
        let err = policy("workspace:\n  time_limt: 90m\n").unwrap_err();
        assert!(err.contains("unknown field `time_limt`"), "{err}");
        let err = policy("workspace:\n  time_limit: 90\n").unwrap_err();
        assert!(err.contains("90m for 90 minutes"), "{err}");
        assert!(policy("workspace:\n  view_files: never\n").is_err());
    }

    #[test]
    fn a_workspace_group_needs_a_workspace_assignment() {
        let p = policy(LIMITS).unwrap();
        assert!(p.problems(&PlatformKind::Workspace).is_empty());
        let refused = p.problems(&PlatformKind::Upload);
        assert_eq!(refused.len(), 1);
        assert!(refused[0].starts_with("policy.workspace:"), "{refused:?}");
        assert!(refused[0].contains("platform is upload"), "{refused:?}");
        let general = policy("attempts: 2\nwhich_attempt_counts: highest\n").unwrap();
        assert!(
            general.problems(&PlatformKind::Upload).is_empty(),
            "attempts are for every assignment"
        );
    }

    #[test]
    fn rules_read_from_stored_json() {
        let r = Rules::of_json(
            Some(r#"{"dates":{},"attempts":3,"which_attempt_counts":"highest"}"#),
            r#"{"dates":{},"attempts":"unlimited"}"#,
            Some(r#"{"dates":{},"attempts":5}"#),
        )
        .unwrap();
        assert_eq!(r.attempts, Limit::Max(5));
        assert_eq!(r.counting().attempt, Counting::Highest);
        assert_eq!(Rules::of_json(None, "{}", None).unwrap(), Rules::default());
        let err = Rules::of_json(None, r#"{"attempts":0}"#, None).unwrap_err();
        assert!(err.starts_with("the course's policy"), "{err}");
    }

    #[test]
    fn rules_take_the_students_then_the_courses_then_the_files() {
        let file = policy(LIMITS).unwrap();
        let defaults = Rules::of(&AssignmentPolicy::default(), &PolicyEdits::default(), None);
        assert_eq!(defaults, Rules::default());
        assert_eq!(defaults.key("time_limit"), "none");
        assert_eq!(defaults.key("warnings"), "15m,5m,1m");
        assert_eq!(defaults.key("attempts"), "unlimited");

        let mut course = PolicyEdits::default();
        course.set_key("attempts", "2").unwrap();
        course.set_key("time_limit", "60m").unwrap();
        let mut own = PolicyEdits::default();
        own.set_key("attempts", "4").unwrap();
        own.set_key("view_files", "visible").unwrap();

        let r = Rules::of(&file, &course, None);
        assert_eq!(r.attempts, Limit::Max(2), "the course's over the file's");
        assert_eq!(r.time_limit, Some(Length::minutes(60)));
        assert_eq!(r.which_attempt_counts, Counting::Highest, "the file's");
        assert_eq!(r.view_files, ViewFiles::Hidden);
        let mine = Rules::of(&file, &course, Some(&own));
        assert_eq!(mine.attempts, Limit::Max(4), "their own over the course's");
        assert_eq!(mine.view_files, ViewFiles::Visible);
        assert_eq!(mine.time_limit, Some(Length::minutes(60)), "the course's");

        course.set_key("time_limit", "none").unwrap();
        assert_eq!(
            Rules::of(&file, &course, None).time_limit,
            None,
            "the course took the file's limit away"
        );
    }

    #[test]
    fn the_snapshot_limit_is_200mb_unless_a_policy_says() {
        assert_eq!(Rules::default().key("snapshot_limit"), "200MB");
        let file = policy("workspace:\n  snapshot_limit: 50MB\n").unwrap();
        assert_eq!(file.key("snapshot_limit").as_deref(), Some("50MB"));
        let mut course = PolicyEdits::default();
        assert_eq!(
            Rules::of(&file, &course, None).snapshot_limit,
            Size::bytes(50_000_000),
            "the file's"
        );
        course.set_key("snapshot_limit", "1GB").unwrap();
        let mut own = PolicyEdits::default();
        own.set_key("snapshot_limit", "2GB").unwrap();
        assert_eq!(Rules::of(&file, &course, None).key("snapshot_limit"), "1GB");
        assert_eq!(
            Rules::of(&file, &course, Some(&own)).snapshot_limit.get(),
            2_000_000_000
        );
        assert!(course.set_key("snapshot_limit", "lots").is_err());
        assert!(policy("workspace:\n  snapshot_limit: 0\n").is_err());
    }

    #[test]
    fn terminal_output_is_capped_at_10mb_unless_a_policy_says() {
        assert_eq!(Rules::default().key("terminal_output_limit"), "10MB");
        let file = policy("workspace:\n  terminal_output_limit: 5MB\n").unwrap();
        assert_eq!(file.key("terminal_output_limit").as_deref(), Some("5MB"));
        let mut course = PolicyEdits::default();
        assert_eq!(
            Rules::of(&file, &course, None).terminal_output_limit,
            Size::bytes(5_000_000),
            "the file's"
        );
        course.set_key("terminal_output_limit", "20MB").unwrap();
        assert_eq!(
            Rules::of(&file, &course, None).key("terminal_output_limit"),
            "20MB"
        );
        let mut own = PolicyEdits::default();
        own.set_key("terminal_output_limit", "1MB").unwrap();
        assert_eq!(
            Rules::of(&file, &course, Some(&own))
                .terminal_output_limit
                .get(),
            1_000_000
        );
        assert_eq!(
            Rules::of(&file, &course, None).snapshot_limit,
            SNAPSHOT_LIMIT,
            "separate from the snapshot limit"
        );
        assert!(course.clear_key("terminal_output_limit"));
        assert!(course.set_key("terminal_output_limit", "lots").is_err());
    }

    #[test]
    fn a_results_block_is_read_but_refused() {
        let old = policy("results:\n  visibility: { error: hidden }\n").unwrap();
        assert_eq!(
            old.results,
            Some(Retired),
            "builds stored before still read"
        );
        assert!(old.problems(&PlatformKind::Upload)[0].contains("visibility lives in the tests"));
        assert!(
            policy("dates: { open: always }\n")
                .unwrap()
                .problems(&PlatformKind::Upload)
                .is_empty()
        );
        let stored = serde_json::to_string(&old).unwrap();
        assert!(!stored.contains("results"), "{stored}");
    }

    #[test]
    fn shown_now_says_why() {
        let end = Some(at("2026-09-10T23:59:00-04:00"));
        let before = at("2026-09-05T12:00:00Z");
        let after = at("2026-09-12T12:00:00Z");
        let s = Visibility::AfterEnd.shown_now(end, before, false);
        assert!(
            !s.shown && s.why.contains("until the end (2026-09-10T23:59:00-04:00)"),
            "{}",
            s.why
        );
        assert!(
            Visibility::AfterEnd
                .shown_now(end, after, false)
                .why
                .contains("ended at")
        );
        assert!(
            Visibility::AfterEnd
                .shown_now(None, after, false)
                .why
                .contains("only on release")
        );
        let s = Visibility::AfterPublish.shown_now(end, after, false);
        assert!(!s.shown && s.why.contains("until results are released"));
        assert!(Visibility::AfterPublish.shown_now(end, before, true).shown);
    }

    #[test]
    fn shown_depends_on_end_and_release() {
        assert!(Visibility::Visible.shown(false, false));
        assert!(!Visibility::Hidden.shown(true, true));
        assert!(!Visibility::AfterEnd.shown(false, false));
        assert!(Visibility::AfterEnd.shown(true, false) && Visibility::AfterEnd.shown(false, true));
        assert!(
            !Visibility::AfterPublish.shown(true, false)
                && Visibility::AfterPublish.shown(false, true)
        );
    }
}
