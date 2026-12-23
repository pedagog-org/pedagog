use std::path::PathBuf;

use clap::builder::TypedValueParser;
use clap::{ArgGroup, Parser, ValueEnum};
use pedagog_core::changes::Notify;

#[derive(Parser)]
#[command(
    name = "hammer",
    about = "Compile Pedagog recipes into container build plans"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(clap::Subcommand)]
pub enum Command {
    /// Produce a Containerfile for an assignment or an OS base image.
    Plan(PlanArgs),
    /// Download and cache recipe assets into each recipe directory's ingredients/ folder.
    Vend(VendArgs),
    /// Check, pack and upload an assignment directory (through the api, to jobs).
    Upload(UploadArgs),
    Submit(SubmitArgs),
    /// Log in to the api with a code sent to your email.
    Login(LoginArgs),
    /// End your api session.
    Logout,
    /// Show who you're logged in as, and your courses.
    Whoami,
    /// Set your preferred name (shown instead of your given name), or clear it.
    Name {
        /// The name to go by.
        #[arg(long, conflicts_with = "clear", required_unless_present = "clear")]
        preferred: Option<String>,
        /// Go back to your given name.
        #[arg(long)]
        clear: bool,
    },
    /// Find users and set their global roles (admins only).
    #[command(subcommand)]
    Users(UsersCmd),
    /// Package registries: which the recipes define and turning their
    /// interfaces on, up and off on the instance (admins); asking one about
    /// packages (course staff and admins, or --local).
    #[command(subcommand)]
    Registries(RegistriesCmd),
    /// Create, list and inspect courses.
    #[command(subcommand)]
    Courses(CoursesCmd),
    /// A course's instructors, graders and students.
    #[command(subcommand)]
    Members(MembersCmd),
    /// A course's assignments and their builds.
    #[command(subcommand)]
    Assignments(AssignmentsCmd),
    /// A build's logs (course staff).
    #[command(subcommand)]
    Builds(BuildsCmd),
    /// Set the course commands use when there's no -c and no course.yml.
    Use(UseArgs),
    /// Your submissions to an assignment (or a student's, for staff).
    Submissions(SubmissionsArgs),
    /// An assignment's policy in this course (its dates and limits): the
    /// file's, with the course's edits, and students' own.
    #[command(subcommand)]
    Policy(PolicyCmd),
    /// (Retired: what students see is set in the tests.)
    #[command(hide = true)]
    Visibility {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Results: release them to students (or take a release back).
    #[command(subcommand)]
    Results(ResultsCmd),
    /// Grade submissions again on the assignment's current build (course
    /// staff): one student's, or every result that's outdated.
    Regrade(RegradeArgs),
    /// Change when a student's submission counts as sent (course staff), for
    /// lateness; it then counts.
    Retime(RetimeArgs),
    /// Save a submission's files as a .zip (yours, or a student's for staff,
    /// with its results file), or every student's (--all, staff).
    Download(DownloadArgs),
}

#[derive(clap::Args)]
#[command(
    group(ArgGroup::new("target").required(true).args(["assignment", "os"])),
    override_usage = "hammer plan [OPTIONS] (-a <FILE> | --os <OS_ID>)",
    long_about = "Produce a build plan from one of two targets:

  -a <FILE>       Full assignment image plan (all build phases + runtime)
  --os <OS_ID>    Reusable OS base image plan

By default an assignment plan builds FROM the pre-built base image. Add
-b / --show-base to emit a self-contained Containerfile from the upstream image.",
)]
pub struct PlanArgs {
    /// Assignment YAML file (mutually exclusive with --os).
    #[arg(short = 'a', long, value_name = "FILE", conflicts_with = "os")]
    pub assignment: Option<PathBuf>,

    /// OS id — base image plan.
    #[arg(long, value_name = "OS_ID")]
    pub os: Option<String>,

    /// Additional recipe directory; repeatable, searched after HAMMER_RECIPES.
    #[arg(short = 'r', long, value_name = "DIR", action = clap::ArgAction::Append)]
    pub recipes: Vec<PathBuf>,

    /// Output format: containerfile, or describe for a human-readable tree.
    #[arg(short = 'f', long, value_enum, default_value_t = Format::Containerfile)]
    pub format: Format,

    /// Write output to a file instead of stdout.
    #[arg(short = 'O', long, value_name = "FILE")]
    pub output: Option<PathBuf>,

    /// Registry holding pedagog-built base images (e.g. localhost). Prefixes the
    /// pre-built base image only; upstream images are never prefixed.
    #[arg(long, value_name = "REGISTRY")]
    pub registry: Option<String>,

    /// Emit a self-contained Containerfile from the upstream image (include OS
    /// layer) instead of building FROM the pre-built base image.
    #[arg(short = 'b', long)]
    pub show_base: bool,

    /// Suppress non-fatal warnings (e.g. HAMMER_RECIPES not set).
    #[arg(short = 'q', long)]
    pub quiet: bool,
}

#[derive(clap::Args)]
#[command(
    long_about = "Download and cache assets declared in recipe `ingredients:` blocks.

Assets are written to <recipe-dir>/ingredients/<type>/<id>/<filename>.
Without filter flags, all ingredients across all recipe directories are vendored.
With filter flags, only matching recipes are processed.

  --os <ID>               Vendor ingredients for a specific OS recipe
  --platform <ID>         Vendor ingredients for a specific platform recipe
  --toolchain <ID[:VER]>  Vendor ingredients for a specific toolchain recipe"
)]
pub struct VendArgs {
    /// Filter: vend only assets for a specific OS recipe.
    #[arg(long, value_name = "OS_ID")]
    pub os: Option<String>,

    /// Filter: vend only assets for a specific platform recipe.
    #[arg(long, value_name = "PLATFORM_ID")]
    pub platform: Option<String>,

    /// Filter: vend only assets for a specific toolchain recipe (id or id:version).
    #[arg(long, value_name = "ID[:VERSION]")]
    pub toolchain: Option<String>,

    /// Assignment YAML file to scope vendoring to (planned — acts as a filter trigger).
    #[arg(long, value_name = "FILE", hide = true)]
    pub assignment: Option<PathBuf>,

    /// Additional recipe directory; repeatable, searched after HAMMER_RECIPES.
    #[arg(long, value_name = "DIR", action = clap::ArgAction::Append)]
    pub recipes: Vec<PathBuf>,

    /// Afterwards, delete vended files no recipe declares any more (e.g.
    /// after a recipe was renamed). Not with a filter.
    #[arg(long, conflicts_with_all = ["os", "platform", "toolchain", "assignment"])]
    pub prune: bool,

    /// Suppress non-fatal warnings.
    #[arg(short = 'q', long)]
    pub quiet: bool,
}

#[derive(clap::Args)]
#[command(
    long_about = "Check, pack and upload an assignment directory, through the api, to jobs.

The directory (the one containing assignment.yml) is checked locally first:
assignment.yml parses, its files are present, and it resolves against your
recipes when HAMMER_RECIPES or --recipes is set. jobs then repeats the checks
against its own recipes, which are authoritative.

What gets uploaded: every regular file under the directory, except VCS metadata
(.git, .hg, .svn). Symlinks and special files are refused.

jobs refuses an archive over 50 MiB compressed, 200 MiB unpacked, or 10 000
files (its configured defaults), and identifies uploads by their files' paths,
executable bits and contents: uploading identical files again is recognized,
however they were packed. Every upload builds a new image, identical files
included (its base image or pinned ingredients may have moved); a newer upload
supersedes a build still in progress."
)]
pub struct UploadArgs {
    /// Assignment directory (contains assignment.yml).
    pub dir: PathBuf,

    /// The course [default: the nearest course.yml at or above DIR, else `hammer use`].
    #[arg(short = 'c', long)]
    pub course: Option<String>,

    /// Once this upload's build validates and becomes current, regrade every
    /// student's submission that counts against it, or under highest each of
    /// their graded ones (earlier results are kept).
    #[arg(long)]
    pub regrade: bool,

    /// Adopt the file's dates once this build is current, dropping the
    /// course's date edits (by default the course's edits stay).
    #[arg(long)]
    pub take_dates: bool,

    /// With --regrade: when students are told about their new results.
    #[arg(
        long,
        default_value = "never",
        requires = "regrade",
        value_parser = clap::builder::PossibleValuesParser::new(["never", "changed", "always"])
            .try_map(|s| s.parse::<Notify>()),
    )]
    pub notify: Notify,

    /// Wait for the build and validation, print the outcome, and fail if either fails.
    #[arg(short = 'w', long)]
    pub wait: bool,

    /// With --wait: print each phase's log (to stderr) as it's written.
    #[arg(long, requires = "wait")]
    pub logs: bool,

    /// Additional recipe directory for the local check; repeatable, searched after HAMMER_RECIPES.
    #[arg(short = 'r', long, value_name = "DIR", action = clap::ArgAction::Append)]
    pub recipes: Vec<PathBuf>,

    /// Suppress non-fatal warnings.
    #[arg(short = 'q', long)]
    pub quiet: bool,
}

#[derive(clap::Args)]
#[command(long_about = "Submit files to an upload assignment, for grading.

Give files, directories, or one archive. A directory sends every regular file
under it, by its path relative to the directory (VCS metadata skipped); a file
is sent by its name. A single .zip, .tar.gz or .tgz is unpacked by jobs unless
the assignment says `archives: keep`.

jobs applies the assignment's submission rules (include/exclude, required
files, size), drops OS clutter such as .DS_Store and __MACOSX, and drops a
folder that wraps everything (`strip: auto`), then prints what it kept and
ignored. The submission is graded against the assignment's current build;
it's refused if there's none yet.

Students submit while the assignment is open (late after its due date, until
its late_due). Course staff submit their own work whenever, and with --for
submit a student's on their behalf (e.g. to fix a broken submission), counted
--at now, at their last submission's time, or at a given time.")]
pub struct SubmitArgs {
    /// The assignment's id (from its assignment.yml).
    pub assignment: String,

    /// Files, directories, or one archive to submit.
    #[arg(required = true)]
    pub paths: Vec<PathBuf>,

    /// The course [default: the nearest course.yml, else `hammer use`].
    #[arg(short = 'c', long)]
    pub course: Option<String>,

    /// Submit for a student, by email (course staff); accepted whatever the dates.
    #[arg(long = "for", value_name = "EMAIL")]
    pub for_: Option<String>,

    /// With --for: the time it counts at: now (default), last (their latest
    /// submission's), or an RFC 3339 time.
    #[arg(long, requires = "for_", value_name = "WHEN")]
    pub at: Option<String>,

    /// With --for: skip the assignment's required files and size limit (the
    /// platform's own limit still applies).
    #[arg(long, requires = "for_")]
    pub skip_rules: bool,

    /// With --for: don't use one of their attempts (by default it does).
    #[arg(long, requires = "for_")]
    pub not_an_attempt: bool,

    /// With --for: use one of their attempts though they have none left.
    #[arg(long, requires = "for_", conflicts_with = "not_an_attempt")]
    pub over_limit: bool,

    /// Wait for grading and print the outcome; fail if the run couldn't be graded.
    #[arg(short = 'w', long)]
    pub wait: bool,
}

#[derive(clap::Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct SubmissionsArgs {
    #[command(subcommand)]
    pub action: Option<SubmissionsCmd>,
    /// The assignment's id.
    pub assignment: Option<String>,
    /// A student's, by email (course staff); yours by default.
    #[arg(long = "for", value_name = "EMAIL")]
    pub for_: Option<String>,
    #[arg(short = 'c', long)]
    pub course: Option<String>,
}

#[derive(clap::Subcommand)]
pub enum SubmissionsCmd {
    /// Make an earlier submission the one that counts (course staff), until
    /// the student submits something newer; ids come from `hammer submissions
    /// ASSIGNMENT --for EMAIL`.
    Activate {
        /// The submission's id.
        id: i64,
        /// Go back to what the counting rule picks (the latest, or the
        /// highest score).
        #[arg(long)]
        clear: bool,
        /// When it's outdated and so regraded first: who is told.
        #[arg(
            long,
            default_value = "changed",
            conflicts_with = "clear",
            value_parser = clap::builder::PossibleValuesParser::new(["never", "changed", "always"])
                .try_map(|s| s.parse::<Notify>()),
        )]
        tell: Notify,
        #[arg(short = 'c', long)]
        course: Option<String>,
    },
}

#[derive(clap::Args)]
#[command(
    long_about = "Log in to the api: it emails you a short code, which you type in here.

The session lasts 30 days and is saved in ~/.config/pedagog/session.json
(or $XDG_CONFIG_HOME/pedagog), readable only by you. `hammer logout` ends it."
)]
pub struct LoginArgs {
    /// Your email (as registered by your course or an admin).
    #[arg(long)]
    pub email: String,

    /// api URL [env: PEDAGOG_API_URL] [default: the saved session's].
    #[arg(long, value_name = "URL")]
    pub api: Option<String>,
}

#[derive(clap::Subcommand)]
pub enum UsersCmd {
    /// List users, optionally by global role or matching part of an email or name.
    List {
        /// admin, staff or student.
        #[arg(long)]
        role: Option<String>,
        #[arg(long)]
        search: Option<String>,
        #[arg(long, default_value_t = 1)]
        page: i64,
    },
    /// A user's role, logins, sessions and courses; QUERY is part of an email or name.
    Show { query: String },
    /// Set a user's global role (creating them if needed): admin, staff (creates
    /// courses) or student.
    Role { email: String, role: String },
    /// End every session a user has.
    Signout { email: String },
}

#[derive(clap::Subcommand)]
pub enum RegistriesCmd {
    /// Each registry the recipes define: off, starting, ready or failed (and
    /// why), and whether the recipes name a newer image.
    List,
    /// Run a registry's interface on the instance, from the recipes' image.
    /// Enabling one that's on replaces its image and variables, and starts it
    /// again.
    Enable {
        id: String,
        /// Run this image instead of the recipes' (a local build, say).
        #[arg(long, value_name = "REF")]
        image: Option<String>,
        /// A variable for the interface (e.g. OPEN_VSX_URL=…); repeat for more.
        #[arg(long = "env", value_name = "K=V", value_parser = crate::registries::parse_env)]
        env: Vec<(String, String)>,
    },
    /// Run the recipes' image, keeping the variables.
    Upgrade { id: String },
    /// Stop a registry's interface and remove it.
    Disable { id: String },
    /// Every version of a package a registry has.
    Versions {
        /// The registry (open-vsx).
        id: String,
        /// The package (ms-python.debugpy).
        package: String,
        #[command(flatten)]
        via: ViaArgs,
    },
    /// The exact files for packages, with every package they need: by
    /// default the newest stable version that fits the workspace (its VS
    /// Code, from the recipes), for linux-x64 and linux-arm64.
    ///
    /// What the registry says about the lock, such as a pack member it
    /// doesn't have and left out, prints last as `note:` lines.
    Lock {
        /// The registry (open-vsx).
        id: String,
        /// The packages: ID for the newest stable version that fits, or
        /// ID@VERSION to pin one (it must fit).
        #[arg(required = true, value_name = "ID[@VERSION]", value_parser = crate::registry_lock::parse_asked)]
        packages: Vec<crate::registry_lock::Asked>,
        /// What the files run on (linux-x64, linux-arm64, any); repeat for
        /// more [default: linux-x64 and linux-arm64]. Through an instance,
        /// leaving out the one it runs is warned about.
        #[arg(long = "target", value_name = "TARGET")]
        targets: Vec<String>,
        /// Advanced: what the packages run in, over what the recipes say
        /// (vscode=1.127.0); repeat for more.
        #[arg(long = "requires", value_name = "K=V", value_parser = crate::registries::parse_env, hide_short_help = true)]
        requires: Vec<(String, String)>,
        #[command(flatten)]
        via: ViaArgs,
    },
    /// What a registry says about packages: deprecated, delisted, a
    /// replacement.
    Signals {
        /// The registry (open-vsx).
        id: String,
        /// The packages (none: a call that only checks the registry answers).
        packages: Vec<String>,
        #[command(flatten)]
        via: ViaArgs,
    },
}

/// Where a registry's calls go: the logged-in instance, or its interface run
/// here.
#[derive(clap::Args)]
pub struct ViaArgs {
    /// Run the registry's interface here instead of asking the instance:
    /// for working on an interface, or recipes the instance doesn't have.
    /// Needs podman (or PEDAGOG_ENGINE=docker) and pulls the recipes' image
    /// for the registry. Without an instance logged in, calls run here
    /// anyway.
    #[arg(long)]
    pub local: bool,

    /// Run this image instead of the recipes' (an interface you've built);
    /// implies --local.
    #[arg(long, value_name = "REF")]
    pub image: Option<String>,

    /// Additional recipe directory (for the interface's image, and what
    /// locked packages run in); repeatable, searched after HAMMER_RECIPES.
    #[arg(short = 'r', long, value_name = "DIR", action = clap::ArgAction::Append)]
    pub recipes: Vec<PathBuf>,
}

#[derive(clap::Subcommand)]
pub enum CoursesCmd {
    /// Courses you're in; --all lists every course (admins).
    List {
        #[arg(long)]
        all: bool,
        /// With --all: part of a course id or name.
        #[arg(long, requires = "all")]
        search: Option<String>,
        #[arg(long, default_value_t = 1, requires = "all")]
        page: i64,
    },
    /// A course's instructors and graders, and how many students it has.
    Show {
        #[arg(short = 'c', long)]
        course: Option<String>,
    },
    /// Change a course's id (slug) and/or display name (instructors and admins).
    Rename {
        #[arg(short = 'c', long)]
        course: Option<String>,
        /// The new id, e.g. cop3502-fall26.
        #[arg(long)]
        id: Option<String>,
        /// The new display name.
        #[arg(long)]
        name: Option<String>,
    },
    /// Create a course (staff and admins). You teach it unless you name its
    /// instructors.
    Create {
        /// The course id: lowercase letters, digits and dashes, e.g. cop3502-f26.
        id: String,
        /// The display name, e.g. "Programming Fundamentals 1 (Fall 2026)".
        name: String,
        /// An instructor's email; repeatable.
        #[arg(long = "instructor", value_name = "EMAIL")]
        instructors: Vec<String>,
    },
}

#[derive(clap::Subcommand)]
pub enum MembersCmd {
    /// List a course's members.
    List {
        #[arg(short = 'c', long)]
        course: Option<String>,
        /// instructor, grader or student.
        #[arg(long)]
        role: Option<String>,
        /// Include dropped members.
        #[arg(long)]
        dropped: bool,
    },
    /// One member; QUERY is part of an email or name.
    Show {
        query: String,
        #[arg(short = 'c', long)]
        course: Option<String>,
    },
    /// Add people (or restore them, or change their role).
    Add {
        #[arg(required = true)]
        emails: Vec<String>,
        #[arg(short = 'c', long)]
        course: Option<String>,
        /// instructor, grader or student.
        #[arg(long, default_value = "student")]
        role: String,
        /// Their name as one string, split like imports do (with one email).
        #[arg(long, conflicts_with_all = ["given", "family"])]
        name: Option<String>,
        /// Their given name (with one email).
        #[arg(long)]
        given: Option<String>,
        /// Their family name (with one email).
        #[arg(long)]
        family: Option<String>,
    },
    /// Set a member's given and family names (their preferred name is theirs).
    Name {
        email: String,
        #[arg(short = 'c', long)]
        course: Option<String>,
        #[arg(long)]
        given: Option<String>,
        #[arg(long)]
        family: Option<String>,
    },
    /// Drop people: they lose access and keep their history.
    Drop {
        #[arg(required = true)]
        emails: Vec<String>,
        #[arg(short = 'c', long)]
        course: Option<String>,
    },
    /// Enroll students from a CSV: `email,name` (with a header), or Canvas's
    /// gradebook export. Adds students; staff are left alone.
    Import {
        file: PathBuf,
        #[arg(short = 'c', long)]
        course: Option<String>,
        /// Also drop students missing from the file (asks first).
        #[arg(long)]
        sync: bool,
        /// With --sync: don't ask.
        #[arg(long, requires = "sync")]
        yes: bool,
    },
}

#[derive(clap::Subcommand)]
pub enum AssignmentsCmd {
    /// The course's assignments (staff also see each one's latest build).
    List {
        #[arg(short = 'c', long)]
        course: Option<String>,
    },
    /// An assignment's recent builds (staff).
    Show {
        /// The assignment's id (from its assignment.yml).
        assignment: String,
        #[arg(short = 'c', long)]
        course: Option<String>,
    },
}

/// The limits `hammer policy set` takes, each as the api's text.
#[derive(clap::Args, Debug, Default)]
pub struct LimitArgs {
    /// How many attempts: a number or `unlimited`.
    #[arg(long, value_name = "N|unlimited")]
    pub attempts: Option<String>,
    /// Which attempt counts.
    #[arg(long, value_name = "latest|highest")]
    pub which_attempt_counts: Option<String>,
    /// Workspace: how long an attempt lasts (90m, 1h30m; `none` for no
    /// limit); with --for, also a multiplier of the course's (1.5x).
    #[arg(long, value_name = "LENGTH|FACTORx|none")]
    pub time_limit: Option<String>,
    /// Workspace: whether students may pause (stopping the clock).
    #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
    pub pausable: Option<String>,
    /// Workspace: what a new attempt starts from.
    #[arg(long, value_name = "fresh|continue")]
    pub new_attempt: Option<String>,
    /// Workspace: how many submissions an attempt takes.
    #[arg(long, value_name = "N|unlimited")]
    pub submissions_per_attempt: Option<String>,
    /// Workspace: which submission of an attempt counts.
    #[arg(long, value_name = "latest|highest")]
    pub which_submission_counts: Option<String>,
    /// Workspace: when warnings come before the end (15m,5m,1m; `none`).
    #[arg(long, value_name = "LENGTHS")]
    pub warnings: Option<String>,
    /// Workspace: when students see their own files.
    #[arg(
        long,
        value_name = "visible|after_attempt|after_end|after_publish|hidden"
    )]
    pub view_files: Option<String>,
    /// Workspace: the largest workspace copy (checkpoints and snapshots),
    /// e.g. 200MB.
    #[arg(long, value_name = "SIZE")]
    pub snapshot_limit: Option<String>,
    /// Workspace: the most terminal output an attempt's terminal record
    /// keeps, e.g. 10MB (past it, the first and last megabyte).
    #[arg(long, value_name = "SIZE")]
    pub terminal_output_limit: Option<String>,
}

impl LimitArgs {
    /// Each limit given, by the api's key.
    pub fn given(&self) -> Vec<(&'static str, &str)> {
        [
            ("attempts", &self.attempts),
            ("which_attempt_counts", &self.which_attempt_counts),
            ("time_limit", &self.time_limit),
            ("pausable", &self.pausable),
            ("new_attempt", &self.new_attempt),
            ("submissions_per_attempt", &self.submissions_per_attempt),
            ("which_submission_counts", &self.which_submission_counts),
            ("warnings", &self.warnings),
            ("view_files", &self.view_files),
            ("snapshot_limit", &self.snapshot_limit),
            ("terminal_output_limit", &self.terminal_output_limit),
        ]
        .into_iter()
        .filter_map(|(k, v)| v.as_deref().map(|v| (k, v)))
        .collect()
    }
}

/// The limits `hammer policy clear` drops.
#[derive(clap::Args, Debug, Default)]
pub struct LimitFlags {
    #[arg(long)]
    pub attempts: bool,
    #[arg(long)]
    pub which_attempt_counts: bool,
    #[arg(long)]
    pub time_limit: bool,
    #[arg(long)]
    pub pausable: bool,
    #[arg(long)]
    pub new_attempt: bool,
    #[arg(long)]
    pub submissions_per_attempt: bool,
    #[arg(long)]
    pub which_submission_counts: bool,
    #[arg(long)]
    pub warnings: bool,
    #[arg(long)]
    pub view_files: bool,
    #[arg(long)]
    pub snapshot_limit: bool,
    #[arg(long)]
    pub terminal_output_limit: bool,
}

impl LimitFlags {
    /// The api's keys of the limits named.
    pub fn named(&self) -> Vec<&'static str> {
        [
            ("attempts", self.attempts),
            ("which_attempt_counts", self.which_attempt_counts),
            ("time_limit", self.time_limit),
            ("pausable", self.pausable),
            ("new_attempt", self.new_attempt),
            ("submissions_per_attempt", self.submissions_per_attempt),
            ("which_submission_counts", self.which_submission_counts),
            ("warnings", self.warnings),
            ("view_files", self.view_files),
            ("snapshot_limit", self.snapshot_limit),
            ("terminal_output_limit", self.terminal_output_limit),
        ]
        .into_iter()
        .filter_map(|(k, on)| on.then_some(k))
        .collect()
    }
}

#[derive(clap::Subcommand)]
pub enum BuildsCmd {
    /// A build phase's log: stored, or a running phase's output so far; with
    /// --follow, printed as it's written until the phase ends.
    Log {
        /// The assignment's id (from its assignment.yml).
        assignment: String,
        /// The build's number.
        build: i64,
        #[arg(short = 'c', long)]
        course: Option<String>,
        #[arg(long, default_value = "build", value_parser = ["build", "validation"])]
        phase: String,
        /// Follow the running phase until it ends.
        #[arg(short = 'f', long)]
        follow: bool,
    },
}

#[derive(clap::Subcommand)]
pub enum PolicyCmd {
    /// The dates and limits in effect and where each comes from (anyone in
    /// the course); staff also see whose time limit won't fit their window.
    Show {
        assignment: String,
        #[arg(short = 'c', long)]
        course: Option<String>,
    },
    /// Edit the course's policy: dates (RFC 3339 with an offset, e.g.
    /// 2026-09-08T23:59:00-04:00; `none` takes a deadline away) and limits;
    /// other fields keep their values. With --for, set one student's own
    /// policy instead (replacing any they had).
    Set {
        assignment: String,
        #[arg(short = 'c', long)]
        course: Option<String>,
        /// A student's email: their own policy (an extension).
        #[arg(long = "for", value_name = "EMAIL")]
        for_: Option<String>,
        /// With --for: why (shown to staff).
        #[arg(long, requires = "for_")]
        note: Option<String>,
        /// When submissions open, or `always`.
        #[arg(long, value_name = "TIME")]
        open: Option<String>,
        /// After this, submissions are late.
        #[arg(long, value_name = "TIME")]
        due: Option<String>,
        /// After this, submissions are refused; `always` takes late work
        /// forever, `none` none at all.
        #[arg(long, value_name = "TIME")]
        late_due: Option<String>,
        #[command(flatten)]
        limits: Box<LimitArgs>,
    },
    /// Drop the course's edits (all, or the fields given): the file's apply
    /// again. With --for, a student's own policy goes (the course's applies).
    Clear {
        assignment: String,
        #[arg(short = 'c', long)]
        course: Option<String>,
        /// A student's email: drop their own policy.
        #[arg(long = "for", value_name = "EMAIL", conflicts_with_all = [
            "open", "due", "late_due", "attempts", "which_attempt_counts", "time_limit", "pausable",
            "new_attempt", "submissions_per_attempt", "which_submission_counts", "warnings",
            "view_files", "snapshot_limit", "terminal_output_limit",
        ])]
        for_: Option<String>,
        #[arg(long)]
        open: bool,
        #[arg(long)]
        due: bool,
        #[arg(long)]
        late_due: bool,
        #[command(flatten)]
        limits: LimitFlags,
    },
    /// The students with their own policy (staff).
    Students {
        assignment: String,
        #[arg(short = 'c', long)]
        course: Option<String>,
    },
    /// Set students' own policies from a CSV: `email,open,due,late_due,note`
    /// and any limit columns (`attempts`, `time_limit`, …) with a header;
    /// empty cells follow the course's.
    Import {
        assignment: String,
        file: PathBuf,
        #[arg(short = 'c', long)]
        course: Option<String>,
        /// Only say what would change.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(clap::Subcommand)]
pub enum ResultsCmd {
    /// One row per student who submitted (staff): what counts, lateness, and
    /// the score at each stage of visibility; * marks what the student sees now.
    List {
        assignment: String,
        #[arg(short = 'c', long)]
        course: Option<String>,
        /// Part of a name or email.
        #[arg(long)]
        search: Option<String>,
        /// Include dropped students.
        #[arg(long)]
        dropped: bool,
        /// Include instructors' and graders' own submissions.
        #[arg(long)]
        staff: bool,
    },
    /// Your results (as you may see them now), or a student's in full (staff).
    Show {
        assignment: String,
        /// Part of a student's email or name (staff); yours if absent.
        student: Option<String>,
        #[arg(short = 'c', long)]
        course: Option<String>,
        /// Another submission than the one that counts.
        #[arg(long)]
        submission: Option<i64>,
    },
    /// The class's results as a CSV (staff): a row per student, with the four
    /// stage scores, times, lateness and what happened.
    Export {
        assignment: String,
        #[arg(short = 'c', long)]
        course: Option<String>,
        /// Include dropped students.
        #[arg(long)]
        dropped: bool,
        /// Include instructors' and graders' own submissions.
        #[arg(long)]
        staff: bool,
        /// Add a points column per test of the current build.
        #[arg(long)]
        tests: bool,
        /// Where to write it (`-`: standard output) [default: its name, here].
        #[arg(short = 'o', long, value_name = "FILE")]
        out: Option<String>,
    },
    /// What happened to a student's submissions (staff): arrivals, counted-time
    /// changes, activations and regrades, newest first.
    History {
        assignment: String,
        /// The student, by email.
        #[arg(long = "for", value_name = "EMAIL")]
        for_: String,
        #[arg(short = 'c', long)]
        course: Option<String>,
    },
    /// Release results: what's shown "after_publish" (and "after_end") shows now.
    Release {
        assignment: String,
        #[arg(short = 'c', long)]
        course: Option<String>,
        /// Take the release back (students may already have seen them).
        #[arg(long)]
        undo: bool,
    },
    /// Email students what they see now (instructors): everyone who has a
    /// submission that counts, or one student.
    Notify {
        assignment: String,
        #[arg(short = 'c', long)]
        course: Option<String>,
        /// One student's email.
        #[arg(long = "for")]
        student: Option<String>,
    },
}

#[derive(clap::Args)]
pub struct UseArgs {
    /// The course; without one, show the current default.
    pub course: Option<String>,
    /// Forget the default.
    #[arg(long, conflicts_with = "course")]
    pub clear: bool,
}

#[derive(ValueEnum, Clone, PartialEq)]
pub enum Format {
    /// Containerfile (Dockerfile) syntax (default).
    Containerfile,
    /// Human-readable tree of phases, layers, steps, and runtime.
    Describe,
}

#[derive(clap::Args)]
#[command(group(ArgGroup::new("which").required(true).args(["for_", "submission", "outdated"])))]
pub struct RegradeArgs {
    /// The assignment's id.
    pub assignment: String,
    /// A student's counting submission, by email.
    #[arg(long = "for", value_name = "EMAIL")]
    pub for_: Option<String>,
    /// A specific submission, by id (from `hammer submissions`).
    #[arg(long)]
    pub submission: Option<i64>,
    /// Every counting submission graded on another build than the current one.
    #[arg(long, conflicts_with_all = ["for_", "submission"])]
    pub outdated: bool,
    /// When students are told about their new results.
    #[arg(
        long,
        default_value = "changed",
        value_parser = clap::builder::PossibleValuesParser::new(["never", "changed", "always"])
            .try_map(|s| s.parse::<Notify>()),
    )]
    pub tell: Notify,
    /// With --for: wait for the regrade and print the score before and after.
    #[arg(long, requires = "for_")]
    pub wait: bool,
    #[arg(short = 'c', long)]
    pub course: Option<String>,
}

#[derive(clap::Args)]
pub struct RetimeArgs {
    /// The assignment's id.
    pub assignment: String,
    /// The student, by email; their counting submission unless --submission.
    #[arg(long = "for", value_name = "EMAIL")]
    pub for_: String,
    /// A specific submission of theirs, by id.
    #[arg(long)]
    pub submission: Option<i64>,
    /// An RFC 3339 time up to now, or `arrived` (back to when it arrived).
    #[arg(long, value_name = "WHEN")]
    pub at: String,
    #[arg(short = 'c', long)]
    pub course: Option<String>,
}

#[derive(clap::Args)]
pub struct DownloadArgs {
    /// The assignment's id.
    pub assignment: String,
    /// A student's counting submission, by email (staff).
    #[arg(long = "for", value_name = "EMAIL", conflicts_with = "all")]
    pub for_: Option<String>,
    /// A specific submission, by id.
    #[arg(long, conflicts_with = "all")]
    pub submission: Option<i64>,
    /// Every student's counting submission, a folder each (staff).
    #[arg(long)]
    pub all: bool,
    /// With --all: include dropped students.
    #[arg(long, requires = "all")]
    pub dropped: bool,
    /// With --all: include instructors' and graders' own submissions.
    #[arg(long, requires = "all")]
    pub staff: bool,
    /// The folder to save into [default: here].
    #[arg(short = 'o', long, value_name = "DIR")]
    pub out: Option<PathBuf>,
    /// Unpack it into a folder named after it instead of saving the .zip.
    #[arg(long)]
    pub extract: bool,
    #[arg(short = 'c', long)]
    pub course: Option<String>,
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[test]
    fn not_an_attempt_goes_with_submitting_for_a_student() {
        let submit = |extra: &[&str]| {
            let mut args = vec!["hammer", "submit", "ll", "a.py"];
            args.extend_from_slice(extra);
            Cli::try_parse_from(args).map(|c| match c.command {
                Command::Submit(s) => s.not_an_attempt,
                _ => unreachable!(),
            })
        };
        assert!(submit(&["--not-an-attempt"]).is_err());
        assert_eq!(submit(&["--for", "a@ufl.edu"]).ok(), Some(false));
        assert_eq!(
            submit(&["--for", "a@ufl.edu", "--not-an-attempt"]).ok(),
            Some(true)
        );
    }

    #[test]
    fn over_limit_goes_with_submitting_for_a_student_that_counts() {
        let parse = |extra: &[&str]| {
            let mut args = vec!["hammer", "submit", "ll", "a.py"];
            args.extend_from_slice(extra);
            Cli::try_parse_from(args).map(|c| match c.command {
                Command::Submit(s) => s.over_limit,
                _ => unreachable!(),
            })
        };
        assert!(parse(&["--over-limit"]).is_err(), "needs --for");
        assert_eq!(
            parse(&["--for", "a@ufl.edu", "--over-limit"]).ok(),
            Some(true)
        );
        assert!(
            parse(&["--for", "a@ufl.edu", "--over-limit", "--not-an-attempt"]).is_err(),
            "not one of their attempts goes over nothing"
        );
    }

    #[test]
    fn enable_takes_an_image_and_repeated_variables() {
        let parse = |args: &[&str]| {
            let mut all = vec!["hammer", "registries", "enable", "open-vsx"];
            all.extend_from_slice(args);
            Cli::try_parse_from(all).map(|c| match c.command {
                Command::Registries(RegistriesCmd::Enable { id, image, env }) => (id, image, env),
                _ => unreachable!(),
            })
        };
        let (id, image, env) = parse(&[
            "--image",
            "localhost/registry-open-vsx:dev",
            "--env",
            "OPEN_VSX_URL=http://replay",
            "--env",
            "B=",
        ])
        .unwrap();
        assert_eq!(id, "open-vsx");
        assert_eq!(image.as_deref(), Some("localhost/registry-open-vsx:dev"));
        assert_eq!(
            env,
            [
                ("OPEN_VSX_URL".to_owned(), "http://replay".to_owned()),
                ("B".to_owned(), String::new()),
            ]
        );
        assert!(parse(&["--env", "NOVALUE"]).is_err());
    }
}
