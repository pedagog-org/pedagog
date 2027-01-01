//! The api's request and response bodies, shared with the web UI so both
//! sides agree on them at compile time. Endpoints move here one by one; the
//! JSON they produce doesn't change.

use serde::{Deserialize, Serialize};

use crate::changes::Notify;
use crate::view::Stage;

pub mod registries;

/// Testing mode (`PEDAGOG_DEV_SIGN_IN`): everyone the login page can sign
/// in as, admins first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevUsers {
    pub users: Vec<DevUser>,
}

/// One person testing mode can sign in as.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevUser {
    pub email: String,
    pub name: String,
    /// Their global role: `admin`, `staff` or `student`.
    pub role: String,
    /// Their roles in courses they belong to.
    pub courses: Vec<DevCourseRole>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevCourseRole {
    pub course: String,
    /// `instructor`, `grader` or `student`.
    pub role: String,
}

/// A person, as listings show them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserView {
    pub email: String,
    /// Preferred-or-given then family (empty when there's no name).
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    /// Set only by the person themselves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred: Option<String>,
    /// Their global role: `admin`, `staff` or `student`.
    pub role: String,
}

/// One of the caller's courses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MyCourse {
    pub id: String,
    pub name: String,
    /// `instructor`, `grader` or `student`.
    pub role: String,
}

/// `GET /api/me`: who's logged in, and their courses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Me {
    pub user: UserView,
    pub courses: Vec<MyCourse>,
}

/// `POST /api/client-errors`: something unexpected in the web UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientError {
    /// The page's path (no query string).
    pub path: String,
    pub message: String,
    /// The UI's build, e.g. `pedagog-web@0.0.0`.
    pub version: String,
}

/// When an assignment takes submissions, as a value to badge (the sentence
/// beside it says why).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Window {
    /// No dates anywhere: it isn't open.
    NoDates,
    /// It opens later.
    Upcoming,
    Open,
    /// Past due, inside the late window.
    OpenLate,
    /// Past the last deadline.
    Closed,
}

/// The dates in effect (RFC 3339; `open` may also be `always`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatesView {
    pub open: Option<String>,
    pub due: Option<String>,
    pub late_due: Option<String>,
}

/// A grading run's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunState {
    Queued,
    Grading,
    Graded,
    Error,
}

/// The score over the tests a student may see now.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shown {
    pub score: f64,
    pub total: f64,
    /// While some points are hidden: the total with them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points_total: Option<f64>,
}

impl Shown {
    /// "10 / 10", or "8 / 8 now · 10 points total".
    pub fn said(&self) -> String {
        crate::view::score_said(self.score, self.total, self.points_total)
    }
}

/// A student's own standing on an assignment: the submission that counts
/// (their latest, while which counts isn't said to them).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mine {
    pub submission: i64,
    pub status: RunState,
    /// When graded.
    pub shown: Option<Shown>,
    /// "late by …".
    pub late: Option<String>,
    /// How many they've sent.
    pub submissions: usize,
}

/// An assignment as a student sees it in lists.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StudentAssignment {
    pub slug: String,
    pub name: String,
    pub dates: DatesView,
    pub window: Window,
    /// The window in words: "open", "open, late", "it opens at …".
    pub status: String,
    /// Whether a submission now would be taken (open, with a usable build,
    /// and an attempt left).
    pub accepting: bool,
    /// `None` until they submit.
    pub mine: Option<Mine>,
    /// An upload assignment's attempts, when they're limited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempts: Option<Attempts>,
}

/// A student's attempts at an upload assignment with a limit: each
/// submission is one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempts {
    pub used: u32,
    pub limit: u32,
}

impl Attempts {
    /// `used` of `limit`; `None` when attempts are unlimited.
    pub fn of(limit: crate::recipe::limits::Limit, used: i64) -> Option<Attempts> {
        match limit {
            crate::recipe::limits::Limit::Unlimited => None,
            crate::recipe::limits::Limit::Max(limit) => Some(Attempts {
                used: u32::try_from(used).unwrap_or(u32::MAX),
                limit,
            }),
        }
    }

    pub fn left(self) -> u32 {
        self.limit.saturating_sub(self.used)
    }

    /// "2 of 3 attempts left", or "No attempts left".
    pub fn said(self) -> String {
        match self.left() {
            0 => "No attempts left".to_owned(),
            n => format!("{n} of {} attempts left", self.limit),
        }
    }

    /// Why no more submissions are taken, once none are left.
    pub fn used_up(self) -> Option<String> {
        crate::counting::out_of_attempts(
            crate::recipe::limits::Limit::Max(self.limit),
            i64::from(self.used),
        )
    }
}

/// What a submission must be, for checking files before sending them. The
/// server applies the full rules and has the last word.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmitRules {
    /// Paths that must be present, after unpacking and stripping.
    pub required: Vec<String>,
    /// The most a submission may total, in bytes.
    pub max_bytes: Option<u64>,
    /// A single .zip / .tar.gz is unpacked into the submission.
    pub unpack_archives: bool,
    /// A folder wrapping every file is dropped.
    pub strip_wrapper: bool,
}

/// `GET /api/courses/{c}/assignments/{a}` for a student.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StudentAssignmentPage {
    #[serde(flatten)]
    pub assignment: StudentAssignment,
    /// `None` without a usable build.
    pub rules: Option<SubmitRules>,
    /// Their highest-scoring submission counts (`which_attempt_counts: highest`),
    /// not their latest.
    #[serde(default)]
    pub highest: bool,
    /// What their submissions list says about the tests behind its scores,
    /// from the current build's results (`None`: none to read).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scores_note: Option<crate::view::ScoresNote>,
    /// A workspace assignment: its students work in sessions and submit from
    /// the workspace, and its file rules stay there (`rules` is `None`).
    #[serde(default)]
    pub workspace: bool,
    /// Workspace sessions are turned on for this instance (`PEDAGOG_SESSIONS`).
    #[serde(default)]
    pub sessions: bool,
}

/// One of your courses on Home, with what needs you.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HomeCourse {
    pub id: String,
    pub name: String,
    pub role: String,
    /// For students: open or due soon, soonest first.
    pub items: Vec<StudentAssignment>,
    /// For staff: what needs their attention.
    #[serde(default)]
    pub staff_items: Vec<StaffItem>,
}

/// Something in a course that needs its staff, on Home.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StaffItem {
    /// The latest build failed and nothing newer is on the way (instructors).
    BuildFailed {
        slug: String,
        name: String,
        build: i64,
        /// It built, but the reference solution disagreed with the tests.
        validation: bool,
    },
    /// Students whose submission that counts couldn't be graded.
    NotGraded {
        slug: String,
        name: String,
        count: i64,
    },
    /// Due within a week.
    DueSoon {
        slug: String,
        name: String,
        due: String,
        submitted: i64,
        students: i64,
    },
    /// A build on its way.
    Building {
        slug: String,
        name: String,
        build: i64,
        validating: bool,
    },
    Regrading {
        slug: String,
        name: String,
        done: i64,
        total: i64,
    },
}

/// `GET /api/me/courses`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MyCourses {
    pub courses: Vec<HomeCourse>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// What intake did with a submission (stored, and returned to the submitter).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    /// The files submitted, after normalization.
    pub files: Vec<String>,
    /// Files the rules left out.
    pub ignored: Vec<String>,
    /// OS clutter dropped (`__MACOSX/`, `.DS_Store`, ...).
    pub junk: usize,
    /// Files in rebuildable folders (`.git`, `node_modules`, `.venv`,
    /// `__pycache__`, `target`) a workspace submit dropped.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rebuildable: usize,
    /// The archive that was unpacked, if any.
    pub unpacked: Option<String>,
    /// The wrapping folder that was dropped, if any.
    pub stripped: Option<String>,
    pub size_bytes: u64,
    /// Rules staff skipped sending it for a student (`required`, `size`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
}

/// Jobs' reply to a submission: stored and queued.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Submitted {
    pub submission_id: i64,
    pub run_id: i64,
    pub build_id: i64,
    pub tree_hash: String,
    /// 1-based position in the grading queue.
    pub queue_position: Option<i64>,
    #[serde(flatten)]
    pub receipt: Receipt,
}

/// `POST …/submissions`: jobs' reply, and how it counts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmitReply {
    #[serde(flatten)]
    pub submitted: Submitted,
    /// The owner's email.
    #[serde(rename = "for")]
    pub for_: String,
    /// Who sent it, when someone else did.
    pub submitted_by: Option<String>,
    pub staff: bool,
    pub counted_at: String,
    /// "late by …".
    pub late: Option<String>,
    pub due: Option<String>,
    /// The owner's attempts after this one, when they're limited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempts: Option<Attempts>,
}

/// One of a student's submissions to an assignment, latest first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SubmissionRow {
    pub id: i64,
    pub counted_at: String,
    pub late: Option<String>,
    pub submitted_by: Option<String>,
    pub staff: bool,
    /// Its latest run's.
    pub status: Option<RunState>,
    pub counts: bool,
    pub activated_by: Option<String>,
    /// While which counts isn't said (under `highest`): the one the rule
    /// would pick on the scores the student can see.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub best_you_can_see: bool,
    /// Staff who last changed its counted time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retimed_by: Option<String>,
    /// What the student sees of its score now, once graded.
    pub shown: Option<Shown>,
    pub files: usize,
    pub size_bytes: u64,
    /// Staff only, from here on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<f64>,
}

/// `GET …/my-results`: your submission (the one that counts, or one asked
/// for), and its results as you may see them now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MyResults {
    pub submission: i64,
    pub counts: bool,
    /// Staff made it the one that counts.
    pub activated: bool,
    /// Who did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activated_by: Option<String>,
    /// Staff who last changed its counted time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retimed_by: Option<String>,
    pub counted_at: String,
    pub submitted_by: Option<String>,
    pub late: Option<String>,
    pub status: RunState,
    /// While queued.
    pub queue_position: Option<i64>,
    /// Why it couldn't be graded, and what to do.
    pub why: Option<String>,
    pub next: Option<String>,
    /// What stopped it, sanitized, when the helper says (e.g. a syntax error's
    /// file, line and message).
    #[serde(default)]
    pub detail: Option<String>,
    /// What the tests noted about the run (e.g. a module of theirs they
    /// ignored), graded or not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// When graded.
    pub results: Option<crate::view::StudentView>,
    /// Which submission counts isn't said: their highest-scoring one counts,
    /// and saying which would tell them about tests hidden from them.
    #[serde(default)]
    pub counts_hidden: bool,
    /// Their deadline (RFC 3339, UTC), for "after the deadline".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_params_share_a_line_by_group() {
        use crate::recipe::runtime::RuntimeKind;
        let p = |name: &str, group: Option<&str>| ParamSetting {
            name: name.into(),
            label: name.into(),
            group: group.map(Into::into),
            info: None,
            kind: RuntimeKind::Bool,
            value: "false".into(),
            from: "default".into(),
            file: "false".into(),
        };
        let shown = PolicyShown {
            params: vec![
                p("uploads", Some("File transfer")),
                p("terminal", None),
                p("downloads", Some("File transfer")),
                p("cpus", None),
            ],
            ..Default::default()
        };
        let lines: Vec<Vec<&str>> = shown
            .param_lines()
            .iter()
            .map(|l| l.iter().map(|p| p.name.as_str()).collect())
            .collect();
        assert_eq!(
            lines,
            [vec!["uploads", "downloads"], vec!["terminal"], vec!["cpus"]]
        );
        let json = serde_json::to_value(&shown.params[0]).unwrap();
        assert_eq!(json["type"], "bool", "{json}");
    }

    #[test]
    fn attempts_say_how_many_are_left() {
        use crate::recipe::limits::Limit;
        assert_eq!(Attempts::of(Limit::Unlimited, 4), None);
        let a = |used| Attempts::of(Limit::Max(3), used).unwrap();
        assert_eq!(
            (a(0).said(), a(0).used_up()),
            ("3 of 3 attempts left".into(), None)
        );
        assert_eq!(a(1).said(), "2 of 3 attempts left");
        assert_eq!(
            (a(3).said(), a(3).used_up().as_deref()),
            (
                "No attempts left".into(),
                Some("you've used all 3 of your attempts")
            )
        );
        assert_eq!(a(5).left(), 0, "staff sent more");
    }

    #[test]
    fn me_round_trips() {
        let me = Me {
            user: UserView {
                email: "a@ufl.edu".into(),
                name: "Ana".into(),
                given: Some("Ana".into()),
                family: None,
                preferred: None,
                role: "student".into(),
            },
            courses: vec![MyCourse {
                id: "cop3502-f26".into(),
                name: "Programming 1".into(),
                role: "student".into(),
            }],
        };
        let json = serde_json::to_string(&me).unwrap();
        assert!(json.contains(r#""courses":[{"id":"cop3502-f26""#), "{json}");
        assert_eq!(serde_json::from_str::<Me>(&json).unwrap(), me);
    }
}

/// `POST …/builds/{id}/current`: what making an earlier build current did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum MadeCurrent {
    /// It's current now; `cancelled` is the build that was in flight.
    Current {
        cancelled: Option<i64>,
        /// Without a regrade: how many students' results are outdated now.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outdated: Option<i64>,
    },
    /// Its image was cleaned up, so it's building again as `build`, which
    /// becomes current once it validates.
    Rebuilding { build: i64, cancelled: Option<i64> },
}

/// `POST …/assignments/{a}/release`: what releasing results did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Released {
    pub released: bool,
    /// It was released before (nobody is emailed again).
    pub already: bool,
    /// Students emailed that results are out.
    pub told: usize,
}

/// `DELETE …/assignments/{a}/release`: taking a release back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unreleased {
    pub released: bool,
    /// Set when it was released, so students may have seen the results.
    pub warning: Option<String>,
}

/// A build attempt as staff lists show it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildSummary {
    pub id: i64,
    /// `running`, `succeeded`, `failed` or `superseded`.
    pub build_status: String,
    /// `pending`, `running`, `passed`, `failed`, `skipped` or `invalid`.
    pub validation_status: String,
    pub finished: bool,
    pub current: bool,
    /// When it started (RFC 3339).
    pub started_at: String,
    /// Who started it (an upload, or making an old build current).
    pub uploaded_by: Option<String>,
    /// The build whose upload it built again.
    pub rebuild_of: Option<i64>,
    /// Cleanup deleted its image: making it current rebuilds it first.
    pub image_deleted: bool,
    /// It built and validated, and isn't current.
    pub usable: bool,
    /// How many warnings its page shows: the upload's, validation's, and
    /// what the tests noted on the reference solution.
    #[serde(default)]
    pub warnings: usize,
}

/// Where an assignment's students stand.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssignmentCounts {
    /// Active students in the course.
    pub students: i64,
    /// Of them, those with a submission.
    pub submitted: i64,
    /// Of them, those whose submission that counts couldn't be graded.
    pub not_graded: i64,
    /// The latest regrade, while it runs.
    pub regrading: Option<Progress>,
    /// Counting submissions (staff and dropped included) last graded on
    /// another build than the current one.
    #[serde(default)]
    pub outdated: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub done: i64,
    pub total: i64,
}

/// An assignment in the staff list (`GET /api/courses/{c}/assignments`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaffAssignment {
    pub slug: String,
    pub name: String,
    pub dates: DatesView,
    pub window: Window,
    pub status: String,
    pub current_build: Option<i64>,
    pub latest_build: Option<BuildSummary>,
    pub counts: AssignmentCounts,
}

/// `GET /api/courses/{c}/assignments/{a}` for staff: the overview.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaffAssignmentPage {
    pub course: String,
    #[serde(flatten)]
    pub assignment: StaffAssignment,
    /// When the current build became current (its validation's end).
    pub current_since: Option<String>,
    pub released_at: Option<String>,
    /// The current build's test helper doesn't sanitize errors.
    pub students_see_raw_errors: bool,
    /// The latest builds, newest first (`…/builds` pages through the rest).
    pub builds: Vec<BuildSummary>,
}

/// A test of a validation run: what the reference solution did, against
/// what the test declares.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReferenceTest {
    #[serde(flatten)]
    pub test: crate::view::ShownTest,
    pub expected: crate::results::Expect,
    pub as_expected: bool,
}

/// `GET /api/courses/{c}/assignments/{a}/builds/{id}` (staff).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BuildPage {
    #[serde(flatten)]
    pub build: BuildSummary,
    pub course: String,
    pub assignment: String,
    pub image_ref: String,
    /// A workspace's session image: no tests or solution. `None` for uploads
    /// and older builds.
    #[serde(default)]
    pub session_image_ref: Option<String>,
    /// A failure in a line.
    pub error: Option<String>,
    pub validation_problems: Vec<String>,
    /// What intake warned about when it checked the upload.
    #[serde(default)]
    pub upload_warnings: Vec<String>,
    pub validation_warnings: Vec<String>,
    /// What the tests noted running the reference solution; a student whose
    /// files are named the same gets the same notes.
    #[serde(default)]
    pub validation_notes: Vec<String>,
    pub build_ms: Option<i64>,
    pub validation_ms: Option<i64>,
    /// Each phase's log length, while its log is kept (`…/log?phase=`).
    pub build_log_lines: Option<i32>,
    pub validation_log_lines: Option<i32>,
    /// The reference solution's results, every part shown.
    pub tests: Vec<ReferenceTest>,
    /// Over every test.
    pub score: Option<f64>,
    pub total: Option<f64>,
}

/// `GET …/builds`: a page of builds, newest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildsPage {
    pub builds: Vec<BuildSummary>,
    /// Pass as `before` for the next page.
    pub next: Option<i64>,
}

/// One of a validation's date differences: the course's (in use) against the file's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DateDiff {
    pub field: String,
    pub course: Option<String>,
    pub file: Option<String>,
}

/// `POST /api/courses/{c}/assignments`: what the upload started.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Uploaded {
    pub course: String,
    pub assignment: String,
    pub upload_id: i64,
    pub tree_hash: String,
    pub size_bytes: i64,
    pub warnings: Vec<String>,
    /// `{"status": "dispatched", "build_id": n}`.
    pub build: serde_json::Value,
    pub policy: serde_json::Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub date_diff: Vec<DateDiff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dates_note: Option<String>,
    /// Without a regrade: how many students' results will be outdated once
    /// this build is current.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outdated_after: Option<i64>,
}

/// One stage's score in a staff results row: cumulative over the tests shown
/// by then.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StageScore {
    pub stage: Stage,
    pub score: f64,
    pub total: f64,
    pub passed: usize,
    pub tests: usize,
    /// It's the stage the student sees now.
    pub student_sees: bool,
}

/// A course member's row in an assignment's staff results.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResultRow {
    pub user: i64,
    pub email: String,
    pub name: String,
    /// For sorting by family then given name.
    #[serde(default)]
    pub given: Option<String>,
    #[serde(default)]
    pub family: Option<String>,
    /// Their course role (`None` for an admin who isn't a member).
    pub role: Option<String>,
    pub dropped: bool,
    /// The submission that counts (`None`: not submitted).
    pub submission: Option<i64>,
    pub counted_at: Option<String>,
    pub arrived_at: Option<String>,
    /// Staff who sent it for them.
    pub submitted_by: Option<String>,
    /// Staff who made it count, when it isn't the latest.
    pub activated_by: Option<String>,
    /// "3 hours", for students.
    pub late: Option<String>,
    pub late_minutes: Option<i64>,
    /// The shown run's state (`None`: no run).
    pub status: Option<RunState>,
    /// The shown run is a regrade still queued or grading.
    pub regrading: bool,
    pub error_kind: Option<String>,
    /// The build the shown run grades on.
    pub build: Option<i64>,
    /// Its results come from another build than the current one.
    pub outdated: bool,
    /// Per stage, when the shown run is graded.
    pub stages: Option<Vec<StageScore>>,
    /// They have their own policy (an extension): lateness and ★ follow it.
    #[serde(default)]
    pub own_policy: bool,
}

/// `GET /api/courses/{c}/assignments/{a}/results` (staff): one row per course
/// member asked for, sorted by name then email.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResultsPage {
    pub rows: Vec<ResultRow>,
    /// Active students with a submission.
    pub submitted: usize,
    /// Active students.
    pub students: usize,
    /// What students see now.
    pub student_stage: Stage,
    pub current_build: Option<i64>,
    /// Counting submissions last graded on another build (see
    /// [`AssignmentCounts::outdated`]).
    pub outdated: i64,
}

/// `POST /api/courses/{c}/submissions/{id}/regrade`, and `POST
/// …/assignments/{a}/regrade` with `scope: "outdated"`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegradeRequest {
    /// When students are told about their new results.
    #[serde(default = "changed")]
    pub tell: Notify,
    /// For an assignment: which submissions (only `outdated` for now).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

fn changed() -> Notify {
    Notify::Changed
}

/// A regrade of one submission, queued.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegradeQueued {
    pub run: i64,
    /// A still-queued run of it that this one replaced.
    pub replaced: Option<i64>,
    pub build: i64,
}

/// A regrade of an assignment's outdated results, queued.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegradesQueued {
    pub runs: i64,
    pub build: i64,
}

/// `POST /api/courses/{c}/submissions/{id}/activate` (staff).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivateRequest {
    /// When it has to be regraded first (it's outdated): who is told.
    #[serde(default = "changed")]
    pub tell: Notify,
}

/// What activating did, with what Undo needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activated {
    pub submission: i64,
    /// The owner's email.
    #[serde(rename = "for")]
    pub for_: Option<String>,
    /// What was activated before (`None`: the latest counted).
    pub previous: Option<i64>,
    /// The regrade it queued, because its results were outdated.
    pub regrade_run: Option<i64>,
}

/// `POST /api/courses/{c}/submissions/{id}/activate/undo` (staff): put back
/// what [`Activated`] replaced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoActivation {
    pub previous: Option<i64>,
    pub regrade_run: Option<i64>,
}

/// `PUT /api/courses/{c}/submissions/{id}/counted-at` (staff).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetimeRequest {
    /// An RFC 3339 time up to now, or `"arrived"`.
    pub at: String,
}

/// What changing a counted time did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retimed {
    pub submission: i64,
    pub from: String,
    pub to: String,
    /// It didn't count, so it was activated.
    pub activated: bool,
    /// Late by, at the new time (`None`: on time).
    pub late: Option<String>,
}

/// One entry of a student's History (`GET …/results/{email}/history`, staff).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub at: String,
    /// Who did it (`None`: the student, or the system).
    pub actor: Option<String>,
    /// `arrived`, `retimed`, `activated`, `deactivated`, `activation_ended`, `regraded`.
    pub kind: String,
    pub submission: Option<i64>,
    pub details: serde_json::Value,
}

/// Whether a part of a test reaches the student now, and why.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartShown {
    pub value: crate::results::Visibility,
    pub shown: bool,
    pub why: String,
}

/// Each part of a test's visibility, for staff.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StaffVisibility {
    pub score: PartShown,
    pub feedback: PartShown,
    pub stdout: PartShown,
    pub error: PartShown,
    pub name: PartShown,
}

/// A test as staff see it: everything, with what reaches the student.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StaffTest {
    pub name: String,
    pub node: String,
    pub id: Option<String>,
    pub status: crate::results::Status,
    pub score: f64,
    pub max: f64,
    pub visibility: StaffVisibility,
    #[serde(default)]
    pub items: Vec<crate::results::RubricItem>,
    #[serde(default)]
    pub feedback: String,
    #[serde(default)]
    pub stdout: String,
    /// The framework's own report.
    #[serde(default)]
    pub error: String,
    /// How the score was calculated.
    #[serde(default)]
    pub trace: String,
    #[serde(default)]
    pub error_sanitized: String,
    /// Which error students get when they may see one: `raw` or `sanitized`.
    pub students_get: Option<String>,
    /// The whole test, laid out as the results component shows it.
    pub shown: crate::view::ShownTest,
}

/// The grading run shown on one student's page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StaffRun {
    pub id: i64,
    pub status: String,
    pub error_kind: Option<String>,
    pub error: Option<String>,
    #[serde(default)]
    pub problems: Vec<String>,
    pub log_tail: Option<String>,
    pub build: i64,
    pub outdated: bool,
    pub regrade: bool,
}

/// While a regrade runs: the run before it, still readable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EarlierRun {
    pub id: i64,
    pub status: String,
    pub build: i64,
    pub outdated: bool,
    pub error_kind: Option<String>,
    pub stages: Option<Vec<StageScore>>,
}

/// `GET /api/courses/{c}/assignments/{a}/results/{email}` (staff): one
/// student's submission (the one that counts, or `?submission=`) in full.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StaffStudentPage {
    pub user: i64,
    pub email: String,
    pub name: String,
    /// Their course role.
    pub role: String,
    pub submission: i64,
    /// It's the submission that counts.
    pub counts: bool,
    pub activated_by: Option<String>,
    pub counted_at: String,
    /// When it arrived.
    pub created_at: String,
    pub submitted_by: Option<String>,
    pub late: Option<String>,
    pub run: Option<StaffRun>,
    pub current_build: Option<i64>,
    pub earlier: Option<EarlierRun>,
    pub run_output: Option<String>,
    pub run_output_sanitized: Option<String>,
    /// The run's notes, which the student sees too.
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    pub stages: Option<Vec<StageScore>>,
    /// What the student is told is still hidden, and until when.
    pub student_is_told: Option<Vec<String>>,
    pub tests: Option<Vec<StaffTest>>,
    /// The current build's rules, for submitting on their behalf.
    pub rules: Option<SubmitRules>,
    /// Their highest-scoring submission counts (`which_attempt_counts: highest`),
    /// not their latest.
    #[serde(default)]
    pub highest: bool,
    /// Their attempts, when limited on an upload assignment: what sending one
    /// for them would make of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempts: Option<Attempts>,
}

/// A course member (`GET /api/courses/{c}/members`, staff).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub email: String,
    pub name: String,
    #[serde(default)]
    pub given: Option<String>,
    #[serde(default)]
    pub family: Option<String>,
    #[serde(default)]
    pub preferred: Option<String>,
    pub role: String,
    /// `created`, `manual` or `import`.
    pub source: String,
    pub added_by: Option<String>,
    pub joined_at: String,
    pub dropped_at: Option<String>,
}

/// `PUT /api/me/name`: your preferred name (empty or absent clears it), and
/// for admins only, your given and family names (absent keeps them).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MyName {
    #[serde(default)]
    pub preferred: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
}

/// A roster row an import skipped, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedRow {
    pub line: usize,
    pub why: String,
}

/// `POST …/members/import?dry_run=true`: what an import would do.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPreview {
    pub listed: usize,
    #[serde(default)]
    pub would_add: usize,
    #[serde(default)]
    pub would_restore: usize,
    #[serde(default)]
    pub already: usize,
    /// Staff in the file: left alone.
    #[serde(default)]
    pub staff: Vec<String>,
    /// With `sync`: students not in the file.
    pub would_drop: Vec<String>,
    pub skipped: Vec<SkippedRow>,
}

/// `POST …/members/import`: what an import did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Imported {
    pub added: usize,
    pub restored: usize,
    pub already: usize,
    pub staff: Vec<String>,
    pub dropped: Vec<String>,
    pub skipped: Vec<SkippedRow>,
    /// Active students now.
    pub students: usize,
}

/// `PUT …/members/{email}`: what adding someone did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberChange {
    pub email: String,
    pub role: String,
    /// `added`, `restored`, `changed` or `unchanged`.
    pub change: String,
    /// With `changed`: the role before.
    pub from: Option<String>,
}

/// A student's own policy (`GET …/assignments/{a}/policy/students`, staff):
/// its dates, field by field.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudentPolicyView {
    pub email: String,
    pub name: String,
    /// A time or `always`; unset follows the course's.
    pub open: Option<String>,
    /// A time or `none`; unset follows the course's.
    pub due: Option<String>,
    pub late_due: Option<String>,
    pub note: String,
    pub set_by: Option<String>,
    pub set_at: String,
    /// One of their deadlines is now earlier than the course's.
    pub earlier: bool,
    /// Their own limits, by key (`attempts`, `time_limit`, …), as text; a
    /// time limit may be a multiplier (`1.5x`) of the course's.
    #[serde(default)]
    pub limits: std::collections::BTreeMap<String, String>,
    /// Their own runtime params, by name, as text (`true`, `3`, a word).
    #[serde(default)]
    pub params: std::collections::BTreeMap<String, String>,
    /// Their time limit doesn't fit their window.
    #[serde(default)]
    pub fit: Option<FitWarning>,
    /// After saving it: what staff should know about the values then in
    /// effect for them (`web_preview` getting around their limits).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// `POST …/policy/students/import`: whose policies were (or would be) set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyImport {
    /// Students given their own policy.
    pub set: usize,
    /// Students whose own policy was replaced.
    pub replaced: usize,
    pub skipped: Vec<SkippedRow>,
    /// Those imported whose time limit won't fit their window.
    #[serde(default)]
    pub fit: Vec<FitWarning>,
}

/// Someone whose time limit is longer than their window (open to close):
/// starting at open, they still can't have all of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FitWarning {
    pub email: String,
    pub name: String,
    /// Their time limit, e.g. "2 hours 30 minutes".
    pub limit: String,
    /// Their window, open to close.
    pub window: String,
}

/// One of an assignment's limits in effect (`attempts`, `time_limit`, …),
/// where it comes from, and what a course's edit of it replaces.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    pub key: String,
    /// As text: `2`, `unlimited`, `90m`, `none` (no time limit), `true`,
    /// `15m,5m,1m`, `latest`, …
    pub value: String,
    /// `course` (an edit), `file` (the assignment file's) or `default`.
    pub from: String,
    /// The file's value, else the default.
    pub file: String,
}

/// One of a workspace platform's runtime params in effect (`file_uploads`,
/// `terminal`, …), as its recipe declares it: shown generically, so Pedagog
/// needn't know what it means.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParamSetting {
    pub name: String,
    /// Its name on the tab.
    pub label: String,
    /// Params sharing a group show on one line, named by it.
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub info: Option<String>,
    #[serde(flatten)]
    pub kind: crate::recipe::runtime::RuntimeKind,
    /// As text: `true`, `3`, or one of its values.
    pub value: String,
    /// `course` (an edit), `file` (the assignment file's) or `default` (the
    /// recipe's).
    pub from: String,
    /// The file's value, else the recipe's.
    pub file: String,
}

/// One of an assignment's dates in effect, and where it comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DateField {
    /// A time; `always` (open); or `none` (a deadline the course took away).
    pub value: String,
    /// `course` (an edit) or `file` (the assignment file's).
    pub from: String,
}

/// `GET …/assignments/{a}/policy`: the dates in effect, field by field.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyShown {
    pub open: Option<DateField>,
    pub due: Option<DateField>,
    pub late_due: Option<DateField>,
    /// "open", "open, late", or why it's closed.
    pub status: String,
    /// The assignment file's own dates, for "reset to the file's".
    #[serde(default)]
    pub file: DatesView,
    /// The limits in effect: attempts and counting, and for a workspace
    /// assignment its workspace group.
    #[serde(default)]
    pub limits: Vec<Setting>,
    /// A workspace assignment (it has the workspace group).
    #[serde(default)]
    pub workspace: bool,
    /// What the file asks for a session's workspace (`cpu 2, memory 2Gi`).
    #[serde(default)]
    pub resources: Option<String>,
    /// A workspace assignment's runtime params in effect, in the recipe's
    /// order.
    #[serde(default)]
    pub params: Vec<ParamSetting>,
    /// Staff only: the students whose time limit won't fit their window.
    #[serde(default)]
    pub fit: Vec<FitWarning>,
    /// After a save: what staff should know about the values then in effect
    /// (`web_preview` getting around the workspace's limits).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

impl PolicyShown {
    /// The limit `key` in effect, if shown.
    pub fn limit(&self, key: &str) -> Option<&Setting> {
        self.limits.iter().find(|s| s.key == key)
    }

    /// The runtime params by line: one per group (in the order its first
    /// member comes), else one each.
    pub fn param_lines(&self) -> Vec<Vec<&ParamSetting>> {
        let mut lines: Vec<Vec<&ParamSetting>> = Vec::new();
        for p in &self.params {
            match lines
                .iter_mut()
                .find(|l| p.group.is_some() && l[0].group == p.group)
            {
                Some(line) => line.push(p),
                None => lines.push(vec![p]),
            }
        }
        lines
    }
}

/// A workspace session as its student, or staff, see it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionView {
    pub id: i64,
    /// The attempt's number (1 for the first).
    pub attempt: i32,
    /// The attempt: `starting`, `running`, `stopped`, `paused` (stopped by
    /// staff for later), `resumable` (staff let it continue) or `ended`.
    pub state: String,
    /// This session: `queued`, `starting`, `ready` or `stopped`.
    pub session: String,
    /// Its place among starts waiting for room, while queued.
    pub queue_position: Option<i64>,
    /// When the attempt ends (RFC 3339), once its clock has started.
    pub ends_at: Option<String>,
    /// The session's host.
    pub host: String,
    /// Why it stopped: `ended`, `idle`, `stopped`, `restarted`, `lost` or `failed`.
    pub stop_reason: Option<String>,
    /// What ended the attempt: `time`, `close`, `student`, `staff` or `submit_end`.
    pub ended_how: Option<String>,
    /// Staff's message to the student, with End or Stop for later.
    pub message: Option<String>,
    /// Who sent the message (their name), and when (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_at: Option<String>,
    /// When this session was asked for (RFC 3339): it waits in line, then starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_at: Option<String>,
    /// When this session stopped (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_at: Option<String>,
    /// When the attempt ended (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    /// Stopped for later: the time it had left, kept for a Continue (ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_ms: Option<i64>,
    /// Continued: the time it gets, from when its workspace is next ready (ms).
    /// A Continue until a time sets `ends_at` instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted_ms: Option<i64>,
}

/// `POST …/assignments/{a}/sessions`: start, or continue, a workspace.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartSession {
    /// The student saw that the close cuts their time short, and starts anyway.
    #[serde(default)]
    pub confirm_short: bool,
}

/// What starting a fresh attempt now would give.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartingView {
    /// Minutes until it would end; `None` if nothing ends it.
    pub get_minutes: Option<i64>,
    /// The full time limit; `None` if untimed.
    pub limit_minutes: Option<i64>,
    /// The close cuts the time limit short: confirm before starting.
    pub short: bool,
}

/// `GET …/assignments/{a}/sessions/mine`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MySession {
    /// The latest attempt's latest session.
    pub session: Option<SessionView>,
    /// For a fresh attempt (none open): what starting now would give.
    pub starting: Option<StartingView>,
    /// Their time limit in minutes (`None`: untimed).
    #[serde(default)]
    pub limit_minutes: Option<i64>,
    /// The attempts they've started.
    #[serde(default)]
    pub attempts_used: u32,
    /// The attempts they may start (`None`: unlimited).
    #[serde(default)]
    pub attempts_limit: Option<u32>,
}

/// `POST …/sessions/{id}/open`: a one-time link to the workspace, for one tab.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionLink {
    pub url: String,
    /// When it stops working (RFC 3339).
    pub expires_at: String,
}

/// `POST …/sessions/{id}/time` (staff): add (or take away) minutes, or set
/// the end.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeChange {
    #[serde(default)]
    pub add_minutes: Option<i64>,
    /// RFC 3339.
    #[serde(default)]
    pub set_end: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

/// What a time change did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeChanged {
    pub session: SessionView,
    /// The new end is past the student's close.
    pub passes_close: bool,
}

/// `POST …/sessions/{id}/stop` and `/end` (staff): a message for the student.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaffMessage {
    #[serde(default)]
    pub message: Option<String>,
}

/// `POST …/sessions/{id}/continue` (staff): the time left when it was
/// stopped (neither set), `minutes` from the next start, or `until` a time.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContinueSession {
    #[serde(default)]
    pub minutes: Option<i64>,
    /// RFC 3339.
    #[serde(default)]
    pub until: Option<String>,
}

/// `POST /api/session/heartbeat` (the daemon): when code-server last had a tab.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heartbeat {
    /// RFC 3339.
    pub last_tab: String,
}

/// One file of a workspace copy: where it is in the workspace
/// (`/`-separated), its contents' SHA-256 (hex), its size and whether it
/// runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    pub sha256: String,
    pub size: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub executable: bool,
}

/// A workspace copy's files, by path. Contents are kept once each, by hash,
/// so a copy is this list and only the contents the store doesn't have yet.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub files: Vec<FileEntry>,
}

impl Manifest {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

/// What a workspace copy is for (`workspace_snapshots.kind`).
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    strum_macros::Display,
    strum_macros::EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum SnapshotKind {
    /// The latest safety copy of a running workspace (one per attempt).
    Checkpoint,
    /// Taken with each submission.
    Submit,
    /// The workspace as its attempt ended (one per attempt).
    Final,
}

/// `POST /api/session/snapshots` (the daemon): a copy's files. The api
/// answers with the contents it lacks (`PUT /api/session/blobs/{sha256}`
/// each, then this again), or with the copy, stored. A copy over the
/// student's `snapshot_limit` is a 413 with [`OverLimit`] (a final copy is
/// always taken).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotUpload {
    pub kind: SnapshotKind,
    pub manifest: Manifest,
}

/// The api's answer to a [`SnapshotUpload`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotReply {
    /// Contents to send first, by hash; empty once it's stored.
    pub missing: Vec<String>,
    pub snapshot: Option<SnapshotInfo>,
}

/// `POST /api/session/submissions` (the daemon): a submit from the
/// workspace. Like a [`SnapshotUpload`], the api answers with the contents it
/// lacks (sent with `PUT /api/session/blobs/{sha256}`, then this again); once
/// it has them all, the submission goes to grading against the attempt's
/// build, and the snapshot is stored with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSubmit {
    /// The whole workspace by the snapshot rules: the submit's snapshot,
    /// for restoring (not graded). Over `snapshot_limit` it's a 413
    /// ([`OverLimit`]) and nothing is submitted.
    pub snapshot: Manifest,
    /// `submission_dir`'s files, paths relative to it, without rebuildable
    /// folders and clutter: what the assignment's `submission` rules take
    /// from (no `strip`, no unpacking archives).
    pub submission: Manifest,
    /// When the student submitted, by the server's clock as the daemon
    /// mirrors it (RFC 3339): a submit made before the attempt's end is
    /// still taken for a minute after it.
    #[serde(default)]
    pub submitted_at: Option<String>,
}

/// The api's answer to a [`WorkspaceSubmit`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSubmitReply {
    /// Contents to send first, by hash; empty once it's taken.
    pub missing: Vec<String>,
    pub submitted: Option<WorkspaceSubmitted>,
}

/// A workspace submit, taken: its receipt, grading run and snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSubmitted {
    #[serde(flatten)]
    pub submitted: Submitted,
    /// RFC 3339.
    pub counted_at: String,
    /// "late by …".
    pub late: Option<String>,
    pub snapshot: SnapshotInfo,
    /// Submissions this attempt still takes, when they're limited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submissions_left: Option<u32>,
}

/// `POST /api/session/end` (the daemon) and `POST /v1/end` on it: the
/// student ends their attempt. `submitted`, the submission they just made
/// (`pedagog submit --end`), records it as Submit and end.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndSession {
    #[serde(default)]
    pub submitted: Option<i64>,
}

/// `GET /api/session/attempts` (the daemon) and `GET /v1/attempts` on it:
/// the student's attempts at the session's assignment, oldest first, and
/// the rules that limit and count them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionAttempts {
    pub attempts: Vec<AttemptSummary>,
    /// How many attempts the student gets, when they're limited.
    #[serde(default)]
    pub attempts_limit: Option<u32>,
    /// How many submissions each attempt takes, when they're limited.
    #[serde(default)]
    pub submissions_per_attempt: Option<u32>,
    pub which_attempt_counts: crate::recipe::limits::Counting,
    pub which_submission_counts: crate::recipe::limits::Counting,
}

/// One of the student's attempts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AttemptSummary {
    pub number: i32,
    /// It's the session's.
    pub current: bool,
    /// `starting`, `running`, `stopped`, `paused`, `resumable` or `ended`.
    pub state: String,
    /// When its workspace was first ready (RFC 3339).
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub ended_at: Option<String>,
    /// `time`, `close`, `student`, `staff` or `submit_end`.
    #[serde(default)]
    pub ended_how: Option<String>,
    /// Its submissions, latest first, as the student sees them.
    pub submissions: Vec<SubmissionRow>,
}

/// `DELETE /api/courses/{course}/attempts/{id}/files` (admins): why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteFiles {
    pub reason: String,
}

/// What an admin's delete removed: the attempt's copies (snapshots, final
/// files, checkpoint). Its submissions stay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesDeleted {
    pub copies: u32,
}

/// A copy over the size limit (413): what it came to and where the bulk is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverLimit {
    /// In words, for the student.
    pub error: String,
    pub bytes: u64,
    pub limit: u64,
    pub biggest: Vec<crate::snapshot::Heavy>,
}

/// A stored workspace copy of the student's, at this assignment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotInfo {
    pub id: i64,
    pub kind: SnapshotKind,
    /// Its attempt's number.
    pub attempt: i32,
    /// Its attempt is the session's.
    pub current: bool,
    /// The submission it was taken with.
    #[serde(default)]
    pub submission: Option<i64>,
    /// RFC 3339.
    pub created_at: String,
    pub files: u32,
    pub bytes: u64,
    /// When an admin deleted its files (RFC 3339): it's listed so
    /// `~/history` and restoring can say so, and can't be restored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<String>,
}

/// `GET /api/session/snapshots/{id}` and `GET /api/session/checkpoint` (the
/// daemon): a copy and its files, to restore from; each file's contents
/// from `GET /api/session/snapshots/{id}/blobs/{sha256}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreManifest {
    pub snapshot: SnapshotInfo,
    pub files: Vec<FileEntry>,
}

/// `GET /api/session/record` (the daemon): the attempt's terminal record so
/// far (an earlier pod's, to carry on from) and how much output it keeps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordState {
    /// The student's `terminal_output_limit`, in bytes.
    pub limit: u64,
    #[serde(default)]
    pub record: Option<crate::terminals::TerminalRecord>,
    /// The record is final: the attempt has ended and it was sent.
    #[serde(default)]
    pub finished: bool,
}

/// `PUT /api/session/record` (the daemon): the attempt's terminal record,
/// with each checkpoint (replacing the last) and once as the attempt ends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordUpload {
    #[serde(rename = "final")]
    pub finished: bool,
    pub record: crate::terminals::TerminalRecord,
}

/// The api's answer to a [`RecordUpload`]: when it was saved, and the
/// limit now (a policy may have changed it; the api caps the record to it).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordSaved {
    /// RFC 3339.
    pub saved_at: String,
    pub limit: u64,
}

/// `GET /api/session/stream` (the daemon, with its session's token): server-sent
/// events, each named by one of these, with its JSON.
pub mod stream {
    /// [`super::StreamState`]: first, then whenever the session changes. The
    /// last one, once the session has stopped, ends the stream.
    pub const STATE: &str = "state";
    /// [`super::StreamClock`]: the server's time, every few seconds.
    pub const CLOCK: &str = "clock";
    /// [`super::StreamNotice`]: staff (or the clock) changed the attempt.
    pub const NOTICE: &str = "notice";
}

/// The daemon's session as the server has it, and the server's time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamState {
    /// The server's time (RFC 3339, with milliseconds).
    pub now: String,
    pub session: SessionView,
}

/// The server's time (RFC 3339, with milliseconds).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamClock {
    pub now: String,
}

/// A change to the attempt the student is told about in VS Code: `what` is
/// its History kind (`time_added`, `end_set`, `stopped`, `continued`,
/// `ended`, `restarted`), with staff's message if they left one. Staff's own
/// notes stay in History.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamNotice {
    pub what: String,
    /// When the server sent it (RFC 3339).
    pub at: String,
    #[serde(default)]
    pub message: Option<String>,
}

/// The daemon's localhost API, for the `pedagog` command and the extension.
/// Anything in the pod can call it, as the student could: it never does what
/// the student couldn't do themselves.
///
/// - `GET /health`: 200 while the daemon runs;
/// - `GET /v1/state`: [`LocalState`];
/// - `GET /v1/clock`: [`LocalClock`];
/// - `GET /v1/restore`: [`LocalRestorable`];
/// - `POST /v1/restore` ([`RestoreRequest`]): [`RestorePlan`];
/// - `POST /v1/terminals` ([`TerminalOpen`]): [`TerminalOpened`], from
///   `pedagog shell` as a terminal opens; 404 when terminals aren't
///   recorded;
/// - `POST /v1/terminals/{id}` ([`TerminalEvents`]): its commands and
///   output, and that it closed;
/// - `POST /v1/submit`: [`WorkspaceSubmitted`] (a refusal's status and
///   `error` are the api's or jobs'; over the size limit, [`OverLimit`]);
/// - `POST /v1/end`: [`SessionView`], the student ending their attempt;
/// - `GET /v1/attempts`: [`SessionAttempts`];
/// - `GET /v1/results[?submission=N]`: [`MyResults`], the submission that
///   counts or the one asked for.
///
/// End, attempts and results are passed on to the api with the session's
/// token (`/api/session/end`, `…/attempts`, `…/results`), its status and
/// body as they are.
pub mod local {
    /// Where the daemon listens, in the pod's network namespace.
    pub const ADDR: &str = "127.0.0.1:7417";
}

/// `GET /v1/state` on the daemon.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalState {
    /// The daemon's stream to the api is open.
    pub connected: bool,
    /// The session, as the api last said.
    pub session: Option<SessionView>,
    pub clock: LocalClock,
    /// code-server answers its `/healthz`.
    pub workspace_up: bool,
    /// What the api has said since the daemon started, oldest first (the
    /// last 50).
    pub notices: Vec<StreamNotice>,
    /// The workspace's copies: the latest checkpoint and what went wrong.
    #[serde(default)]
    pub files: LocalFiles,
    /// The terminal record, when this session keeps one.
    #[serde(default)]
    pub record: Option<LocalRecord>,
}

/// The daemon's terminal record: it's on (`record_terminals`), so the
/// student is told.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalRecord {
    /// Terminals recorded this attempt, and programs run outside one.
    pub terminals: u32,
    pub outside: u32,
    /// When it was last saved with the attempt (RFC 3339).
    #[serde(default)]
    pub saved_at: Option<String>,
    /// Its text in `~/history`.
    #[serde(default)]
    pub path: Option<String>,
}

/// The daemon's copies of the workspace.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalFiles {
    /// The latest checkpoint the daemon stored.
    pub checkpoint: Option<LocalCopy>,
    /// The final copy, once the attempt has ended and it's stored.
    pub final_copy: Option<LocalCopy>,
    /// Copies not taken, and why (the last 20, oldest first).
    pub warnings: Vec<FileWarning>,
}

/// A copy the daemon stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalCopy {
    /// RFC 3339.
    pub at: String,
    pub files: u32,
    pub bytes: u64,
}

/// A copy the daemon didn't take: a checkpoint over the size limit, or
/// files it couldn't read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileWarning {
    /// RFC 3339.
    pub at: String,
    pub kind: SnapshotKind,
    pub message: String,
    /// For a copy over the limit.
    #[serde(default)]
    pub over: Option<OverLimit>,
}

/// `GET /v1/restore` on the daemon: what the student can restore from, each
/// with its folder in `~/history` once it's there.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalRestorable {
    pub snapshots: Vec<LocalSnapshot>,
    /// The workspace as it was before the last restore, to undo it.
    pub undo: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalSnapshot {
    #[serde(flatten)]
    pub info: SnapshotInfo,
    /// Its files in `~/history`, read-only.
    pub path: Option<String>,
}

/// `POST /v1/restore` on the daemon: one of a snapshot (by id), an
/// attempt's final files, a submission's snapshot, or `undo`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreRequest {
    #[serde(default)]
    pub snapshot: Option<i64>,
    #[serde(default)]
    pub attempt: Option<i32>,
    #[serde(default)]
    pub submission: Option<i64>,
    #[serde(default)]
    pub undo: bool,
    /// Only say what it would take: nothing is kept in `undo` yet, so the
    /// student can be asked first.
    #[serde(default)]
    pub preview: bool,
}

/// What restoring takes: copy `write` from `from` into the workspace and
/// remove `remove` from it (paths relative to both). The student's own
/// process (the command or the extension) applies it, so the files stay
/// theirs; the daemon has already kept the workspace as it was in `undo`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestorePlan {
    /// The workspace's folder, which the paths are relative to.
    #[serde(default)]
    pub workspace: String,
    pub from: String,
    pub write: Vec<String>,
    pub remove: Vec<String>,
    pub undo: Option<String>,
}

/// `POST /v1/terminals` on the daemon: a terminal opening. `pid` is the
/// wrapper's own; the daemon checks it's `pedagog shell` and leaves what runs
/// under it out of the programs outside a terminal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalOpen {
    pub pid: u32,
    /// What it runs (`-c`), for a task's or a debugger's terminal.
    #[serde(default)]
    pub command: Option<String>,
}

/// The terminal, recorded: `key` goes with its events, so only the wrapper
/// that opened it adds to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalOpened {
    pub id: u64,
    pub key: String,
    /// `Terminal 3`.
    pub label: String,
}

/// `POST /v1/terminals/{id}` on the daemon: what happened in the terminal
/// since the last, and its exit once it closed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalEvents {
    pub key: String,
    #[serde(default)]
    pub events: Vec<TerminalEvent>,
    #[serde(default)]
    pub closed: bool,
    #[serde(default)]
    pub exit: Option<i32>,
}

/// When (Unix ms, the pod's clock) and what: output, or a command line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TerminalEvent {
    Output { ms: i64, text: String },
    Command { ms: i64, line: String },
}

/// `GET /v1/clock` on the daemon: the server's time, mirrored.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalClock {
    /// The server's time now (RFC 3339), once the api has said it.
    pub now: Option<String>,
    /// When the attempt ends (RFC 3339), if it has an end.
    pub ends_at: Option<String>,
    /// Milliseconds left until then, never below 0.
    pub left_ms: Option<i64>,
}
