mod account;
mod build_log;
mod cli;
mod course;
mod download;
mod manage;
mod registries;
mod registry_calls;
mod registry_lock;
mod submit;
mod upload;
mod vend;

use std::io::Write;
use std::path::{Path, PathBuf};

use clap::Parser;
use miette::{GraphicalReportHandler, MietteDiagnostic, Report, Result, Severity, miette};

use cli::{
    AssignmentsCmd, BuildsCmd, Cli, Command, CoursesCmd, Format, LoginArgs, MembersCmd, PlanArgs,
    PolicyCmd, RegistriesCmd, ResultsCmd, SubmissionsArgs, SubmitArgs, UploadArgs, UseArgs,
    UsersCmd, VendArgs,
};
use pedagog_core::recipe::assignment::{AssignmentYaml, FileSources};
use pedagog_core::recipe::primitives::{Id, Target};
use pedagog_core::recipe::problem::ParseError;
use pedagog_core::recipe::render::containerfile::Containerfile;
use pedagog_core::recipe::render::describe::Describe;
use pedagog_core::recipe::render::{AssignmentFiles, FromSource, Render, RenderOptions};
use pedagog_core::recipe::resolve::{ResolveError, resolve, resolve_base};
use pedagog_core::recipe::store::RecipeStore;

fn main() -> Result<()> {
    // Use try_parse so clap errors go through miette's renderer instead of
    // clap's own formatter.
    // Let clap handle all parse errors and help/version output — it formats them well on its own.
    let cli = Cli::try_parse().unwrap_or_else(|e| e.exit());
    let _ = miette::set_hook(Box::new(|d| Box::new(handler(d).build())));

    match cli.command {
        Command::Plan(args) => run_plan(args),
        Command::Vend(args) => run_vend(args),
        Command::Upload(args) => run_upload(args),
        Command::Submit(args) => run_submit(args),
        Command::Login(args) => run_login(args),
        Command::Logout => run_logout(),
        Command::Whoami => run_whoami(),
        Command::Name { preferred, clear } => {
            let api = manage::Api::from_session().map_err(|e| miette!("{e}"))?;
            let me = api
                .put(
                    "/me/name",
                    &serde_json::json!({ "preferred": if clear { None } else { preferred } }),
                )
                .map_err(|e| miette!("{e}"))?;
            println!(
                "you go by {}",
                me["name"]
                    .as_str()
                    .filter(|n| !n.is_empty())
                    .unwrap_or("your email")
            );
            Ok(())
        }
        Command::Users(cmd) => run_users(cmd),
        Command::Registries(cmd) => run_registries(cmd),
        Command::Courses(cmd) => run_courses(cmd),
        Command::Members(cmd) => run_members(cmd),
        Command::Assignments(cmd) => run_assignments(cmd),
        Command::Builds(cmd) => run_builds(cmd),
        Command::Use(args) => run_use(args),
        Command::Submissions(args) => run_submissions(args),
        Command::Policy(cmd) => run_policy(cmd),
        Command::Visibility { .. } => Err(miette!(
            "course visibility overrides are gone: what students see is set in the tests \
             (@visibility on each test); change it there and upload a new version"
        )),
        Command::Results(cmd) => run_results(cmd),
        Command::Regrade(args) => run_regrade(args),
        Command::Retime(args) => run_retime(args),
        Command::Download(args) => run_download(args),
    }
}

fn run_plan(args: PlanArgs) -> Result<()> {
    let dirs = recipe_dirs(&args.recipes, args.quiet)?;
    let store = load_recipes(&dirs)?;

    let spec = match (&args.assignment, &args.os) {
        (Some(path), None) => {
            let path = expand_tilde(path.clone());
            let src = std::fs::read_to_string(&path)
                .map_err(|e| miette!("cannot read {}: {}", path.display(), e))?;
            let assignment = AssignmentYaml::parse(&src).map_err(|e| parse_report(&e, &path))?;
            let files = detect_files(&path, &assignment.files)?;
            let renamed = assignment.renamed().into_iter();
            if let Some(problem) = renamed.chain(files.problems(&assignment)).next() {
                return Err(miette!("{problem}"));
            }
            let spec = resolve(&assignment, &store, host_target()?)
                .map_err(resolve_report)?
                .with_files(files);
            if let Some(warning) = check_packages(&assignment, &store)? {
                emit_warning(&warning, "", args.quiet);
            }
            spec
        }
        (None, Some(os_str)) => {
            let os_id = Id::try_from(os_str.clone()).map_err(|e| miette!("{}", e))?;
            resolve_base(&os_id, &store, host_target()?).map_err(resolve_report)?
        }
        _ => unreachable!("clap ArgGroup ensures exactly one of -a / -o"),
    };

    // --show-base emits a self-contained Containerfile from the upstream image;
    // otherwise we FROM the pre-built base image.
    let from = if args.show_base {
        FromSource::Standalone
    } else {
        FromSource::PrebuiltBase
    };
    let opts = RenderOptions {
        registry: args.registry.clone(),
        from,
    };

    let text = match args.format {
        Format::Containerfile => Containerfile::render(&spec, &opts).to_string(),
        Format::Describe => Describe::render(&spec, &opts).to_string(),
    };

    // describe output is ANSI-styled: anstream strips it when stdout isn't a
    // terminal (or NO_COLOR is set); files never get it.
    match &args.output {
        Some(path) => {
            let path = expand_tilde(path.clone());
            let mut f = std::fs::File::create(&path)
                .map_err(|e| miette!("cannot create {}: {}", path.display(), e))?;
            write!(f, "{}", anstream::adapter::strip_str(&text))
                .map_err(|e| miette!("write error: {}", e))?;
        }
        None => anstream::stdout()
            .write_all(text.as_bytes())
            .map_err(|e| miette!("write error: {}", e))?,
    }
    Ok(())
}

/// Archive directories next to `assignment.yml` (the build context) become the
/// ASSIGNMENT FILES phase. A missing directory under its default name just isn't
/// baked; a missing directory the assignment configured is an error (likely a typo).
fn detect_files(assignment_path: &Path, sources: &FileSources) -> Result<AssignmentFiles> {
    let dir = assignment_path.parent().unwrap_or(Path::new("."));
    AssignmentFiles::detect(sources, |src| dir.join(src).is_dir())
        .map_err(|e| miette!("{e} ({})", assignment_path.display()))
}

/// Local plans are for this machine's processor (podman builds natively).
fn host_target() -> Result<Target> {
    Target::host().map_err(|e| miette!("{e}"))
}

/// Where an upload builds isn't known here, so it must resolve for some
/// target; a target a recipe has no file for is a warning (one line each).
fn check_every_target(
    assignment: &AssignmentYaml,
    store: &RecipeStore,
) -> std::result::Result<Vec<String>, Box<ResolveError>> {
    pedagog_validate::check::every_target(assignment, store)
}

/// The assignment's packages checked against the recipes: every problem with
/// its help, or the warning for a valid list.
fn check_packages(assignment: &AssignmentYaml, store: &RecipeStore) -> Result<Option<String>> {
    pedagog_validate::check::packages(assignment, store).map_err(|e| miette!("{e}"))
}

/// miette's handler, but a message with a snippet (`--> file:line:col`) isn't
/// wrapped: the path stays whole and the `^` under its column.
fn handler(diagnostic: &dyn miette::Diagnostic) -> miette::MietteHandlerOpts {
    let snippet = diagnostic
        .to_string()
        .lines()
        .any(|l| l.trim_start().starts_with("--> "));
    miette::MietteHandlerOpts::new().wrap_lines(!snippet)
}

fn parse_report(err: &ParseError, path: &Path) -> Report {
    let mut diag = MietteDiagnostic::new(err.body(&path.display().to_string()));
    if let Some(help) = &err.help {
        diag = diag.with_help(help);
    }
    Report::from(diag)
}

fn resolve_report(err: ResolveError) -> Report {
    let mut diag = MietteDiagnostic::new(err.to_string());
    if let Some(help) = err.help() {
        diag = diag.with_help(help);
    }
    Report::from(diag)
}

/// `HAMMER_RECIPES`, unless unset or empty.
fn recipes_env() -> Option<PathBuf> {
    recipes_dir(std::env::var("HAMMER_RECIPES").ok())
}

fn recipes_dir(value: Option<String>) -> Option<PathBuf> {
    value
        .filter(|v| !v.trim().is_empty())
        .map(|v| expand_tilde(PathBuf::from(v)))
}

fn recipe_dirs(extra: &[PathBuf], quiet: bool) -> Result<Vec<PathBuf>> {
    let mut dirs: Vec<PathBuf> = Vec::new();

    match recipes_env() {
        Some(dir) => dirs.push(dir),
        None => emit_warning(
            "HAMMER_RECIPES environment variable is not set",
            "Set it to the directory containing your os/, platforms/, and toolchains/ recipes. \
             Without it, no default recipe directory is used — pass --recipes <dir> instead.",
            quiet,
        ),
    }

    for path in extra {
        dirs.push(expand_tilde(path.clone()));
    }

    for dir in &dirs {
        if !dir.exists() {
            emit_warning(
                &format!("recipe directory does not exist: {}", dir.display()),
                "Check the path and make sure it contains os/, platforms/, and toolchains/ subdirectories.",
                quiet,
            );
        }
    }

    if dirs.is_empty() {
        return Err(miette!(
            "no recipe directories configured\n\
             Set the HAMMER_RECIPES environment variable or pass --recipes <dir>"
        ));
    }

    Ok(dirs)
}

/// The recipes in `dirs`, or every file that doesn't load.
fn load_recipes(dirs: &[PathBuf]) -> Result<RecipeStore> {
    RecipeStore::load(dirs).map_err(|errs| {
        let messages: Vec<String> = errs
            .into_iter()
            .map(|e| {
                // Use only the filename to keep lines short; the full path is rarely needed
                // for a parse error since the message identifies the problem.
                let name = e
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| e.path.display().to_string());
                let mut lines = e.message.lines();
                let first = lines.next().unwrap_or("");
                let rest: String = lines.map(|l| format!("\n         {l}")).collect();
                format!("  · {name}: {first}{rest}")
            })
            .collect();
        miette!(
            "failed to load {} recipe file(s):\n{}",
            messages.len(),
            messages.join("\n")
        )
    })
}

fn expand_tilde(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(format!("{home}/{rest}"));
    }
    path
}

fn run_vend(args: VendArgs) -> Result<()> {
    let dirs = recipe_dirs(&args.recipes, args.quiet)?;
    vend::run_vend(args, dirs)
}

fn run_login(args: LoginArgs) -> Result<()> {
    let from_repo = std::env::current_dir()
        .ok()
        .and_then(|d| course::find_file(&d).ok().flatten())
        .and_then(|(_, f)| f.api);
    let api = args
        .api
        .or_else(|| std::env::var(account::API_URL_ENV).ok())
        .or(from_repo)
        .or_else(|| account::load().map(|s| s.api))
        .ok_or_else(|| {
            miette!(
                "which api? pass --api <URL> or set {}",
                account::API_URL_ENV
            )
        })?;
    let (session, path) = account::login(&api, &args.email, &mut std::io::stdin().lock())
        .map_err(|e| miette!("{e}"))?;
    println!(
        "logged in as {} (saved in {})",
        session.email,
        path.display()
    );
    Ok(())
}

fn run_logout() -> Result<()> {
    match account::logout().map_err(|e| miette!("{e}"))? {
        Some(email) => println!("logged out {email}"),
        None => println!("not logged in"),
    }
    Ok(())
}

fn run_whoami() -> Result<()> {
    for line in account::whoami().map_err(|e| miette!("{e}"))? {
        println!("{line}");
    }
    Ok(())
}

fn print_lines(lines: Vec<String>) -> Result<()> {
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

/// Path segments the user typed (emails, ids) go into URLs as-is apart from
/// these, which would change the path.
fn segment(s: &str) -> String {
    s.replace('%', "%25")
        .replace('/', "%2F")
        .replace('?', "%3F")
        .replace('#', "%23")
}

fn api() -> Result<manage::Api> {
    manage::Api::from_session().map_err(|e| miette!("{e}"))
}

/// The course a command means (see `course`), looking for course.yml from
/// `start`, and the api session to reach it with.
fn course_in(flag: Option<String>, start: &Path) -> Result<(manage::Api, course::Chosen)> {
    let session = account::load().ok_or_else(|| miette!("not logged in: run `hammer login`"))?;
    let chosen = course::choose(flag, start, session.course.clone()).map_err(|e| miette!("{e}"))?;
    course::check_api(&chosen, &session.api).map_err(|e| miette!("{e}"))?;
    Ok((api()?, chosen))
}

/// [`course_in`] from the current directory; returns the course's URL segment.
fn course_here(flag: Option<String>) -> Result<(manage::Api, String)> {
    let here = std::env::current_dir().map_err(|e| miette!("{e}"))?;
    let (api, chosen) = course_in(flag, &here)?;
    Ok((api, segment(&chosen.id)))
}

fn run_submissions(args: SubmissionsArgs) -> Result<()> {
    if let Some(cli::SubmissionsCmd::Activate {
        id,
        clear,
        tell,
        course,
    }) = args.action
    {
        let (api, c) = course_here(course)?;
        let path = format!("/courses/{c}/submissions/{id}/activate");
        let reply = if clear {
            api.delete(&path)
        } else {
            api.post(&path, &serde_json::json!({ "tell": tell.to_string() }))
        }
        .map_err(|e| miette!("{e}"))?;
        return print_lines(manage::activated(id, clear, &reply, &tell.to_string()));
    }
    let Some(assignment) = args.assignment else {
        return Err(miette!("which assignment? hammer submissions ASSIGNMENT"));
    };
    let (api, c) = course_here(args.course)?;
    let q = manage::query(&[("for", args.for_)]);
    print_lines(manage::submissions(
        &api.get(&format!(
            "/courses/{c}/assignments/{}/submissions{q}",
            segment(&assignment)
        ))
        .map_err(|e| miette!("{e}"))?,
    ))
}

/// `/courses/<c>/assignments/<a>` for the course a command means.
fn assignment_path(course: Option<String>, assignment: &str) -> Result<(manage::Api, String)> {
    let (api, c) = course_here(course)?;
    Ok((
        api,
        format!("/courses/{c}/assignments/{}", segment(assignment)),
    ))
}

fn run_policy(cmd: PolicyCmd) -> Result<()> {
    let lines = match cmd {
        PolicyCmd::Show { assignment, course } => {
            let (api, a) = assignment_path(course, &assignment)?;
            manage::policy(
                &api.get(&format!("{a}/policy"))
                    .map_err(|e| miette!("{e}"))?,
            )
        }
        PolicyCmd::Set {
            assignment,
            course,
            for_: Some(email),
            note,
            open,
            due,
            late_due,
            limits,
        } => {
            let (api, a) = assignment_path(course, &assignment)?;
            let mut body = serde_json::json!({
                "open": open, "due": due, "late_due": late_due,
                "note": note.unwrap_or_default(),
            });
            for (k, v) in limits.given() {
                body[k] = v.into();
            }
            let set = api
                .put(&format!("{a}/policy/students/{}", segment(&email)), &body)
                .map_err(|e| miette!("{e}"))?;
            warn_saved(&set);
            manage::student_policies(&serde_json::json!([set]))
        }
        PolicyCmd::Set {
            assignment,
            course,
            for_: None,
            note: _,
            open,
            due,
            late_due,
            limits,
        } => {
            let (api, a) = assignment_path(course, &assignment)?;
            let mut body = serde_json::json!({ "open": open, "due": due, "late_due": late_due });
            for (k, v) in limits.given() {
                body[k] = v.into();
            }
            let set = api
                .put(&format!("{a}/policy"), &body)
                .map_err(|e| miette!("{e}"))?;
            warn_saved(&set);
            manage::policy(&set)
        }
        PolicyCmd::Clear {
            assignment,
            course,
            for_: Some(email),
            ..
        } => {
            let (api, a) = assignment_path(course, &assignment)?;
            let r = api
                .delete(&format!("{a}/policy/students/{}", segment(&email)))
                .map_err(|e| miette!("{e}"))?;
            vec![if r["cleared"] == true {
                format!("{email} follows the course's policy again")
            } else {
                format!("{email} had no policy of their own")
            }]
        }
        PolicyCmd::Students { assignment, course } => {
            let (api, a) = assignment_path(course, &assignment)?;
            manage::student_policies(
                &api.get(&format!("{a}/policy/students"))
                    .map_err(|e| miette!("{e}"))?,
            )
        }
        PolicyCmd::Import {
            assignment,
            file,
            course,
            dry_run,
        } => {
            let (api, a) = assignment_path(course, &assignment)?;
            let file = expand_tilde(file);
            let csv = std::fs::read_to_string(&file)
                .map_err(|e| miette!("cannot read {}: {e}", file.display()))?;
            let q = if dry_run { "?dry_run=true" } else { "" };
            manage::policy_imported(
                &api.post_text(&format!("{a}/policy/students/import{q}"), "text/csv", csv)
                    .map_err(|e| miette!("{e}"))?,
                dry_run,
            )
        }
        PolicyCmd::Clear {
            assignment,
            course,
            for_: None,
            open,
            due,
            late_due,
            limits,
        } => {
            let (api, a) = assignment_path(course, &assignment)?;
            let fields: Vec<&str> = [("open", open), ("due", due), ("late_due", late_due)]
                .into_iter()
                .filter_map(|(f, on)| on.then_some(f))
                .chain(limits.named())
                .collect();
            let q = manage::query(&[("fields", (!fields.is_empty()).then(|| fields.join(",")))]);
            let cleared = api
                .delete(&format!("{a}/policy{q}"))
                .map_err(|e| miette!("{e}"))?;
            warn_saved(&cleared);
            manage::policy(&cleared)
        }
    };
    print_lines(lines)
}

/// A policy save's warnings (the web_preview one), on stderr.
fn warn_saved(saved: &serde_json::Value) {
    for (message, help) in manage::saved_warnings(saved) {
        emit_warning(&message, &help, false);
    }
}

fn run_download(args: cli::DownloadArgs) -> Result<()> {
    let (api, a) = assignment_path(args.course.clone(), &args.assignment)?;
    let dir = expand_tilde(args.out.clone().unwrap_or_else(|| PathBuf::from(".")));
    let (name, bytes) = if args.all {
        let q = manage::query(&[
            ("dropped", args.dropped.then(|| "true".to_owned())),
            ("staff", args.staff.then(|| "true".to_owned())),
        ]);
        api.download(&format!("{a}/download{q}"))
            .map_err(|e| miette!("{e}"))?
    } else {
        let id = match (args.submission, &args.for_) {
            (Some(id), _) => id,
            (None, Some(who)) => {
                let v = api
                    .get(&format!("{a}/results/{}", segment(who)))
                    .map_err(|e| miette!("{e}"))?;
                if v.get("matches").is_some() {
                    return Err(miette!(
                        "more than one member matches; give their full email"
                    ));
                }
                v["submission"]
                    .as_i64()
                    .ok_or_else(|| miette!("they have no submission yet"))?
            }
            (None, None) => api
                .get(&format!("{a}/my-results"))
                .map_err(|e| miette!("{e}"))?["submission"]
                .as_i64()
                .ok_or_else(|| miette!("you have no submission yet"))?,
        };
        let (_, c) = course_here(args.course)?;
        api.download(&format!("/courses/{c}/submissions/{id}/download"))
            .map_err(|e| miette!("{e}"))?
    };
    if args.extract {
        let folder = dir.join(name.trim_end_matches(".zip"));
        let got = download::extract(&bytes, &folder).map_err(|e| miette!("{e}"))?;
        let what = if args.all {
            format!("{} submissions", got.folders)
        } else {
            format!("{} files", got.files)
        };
        return print_lines(vec![format!("unpacked {what} into {}/", folder.display())]);
    }
    let path = download::save(&dir, &name, &bytes).map_err(|e| miette!("{e}"))?;
    print_lines(vec![format!(
        "saved {} ({})",
        path.display(),
        download::size(bytes.len())
    )])
}

fn run_regrade(args: cli::RegradeArgs) -> Result<()> {
    let (api, a) = assignment_path(args.course.clone(), &args.assignment)?;
    let tell = args.tell.to_string();
    if args.outdated {
        let reply = api
            .post(
                &format!("{a}/regrade"),
                &serde_json::json!({ "scope": "outdated", "tell": tell }),
            )
            .map_err(|e| miette!("{e}"))?;
        return print_lines(vec![manage::regrades_queued(&reply, &tell)]);
    }
    let (_, c) = course_here(args.course)?;
    let shown = |q: String| -> Result<serde_json::Value> {
        let who = args.for_.as_deref().map(segment).unwrap_or_default();
        api.get(&format!("{a}/results/{who}{q}"))
            .map_err(|e| miette!("{e}"))
    };
    let id = match (args.submission, &args.for_) {
        (Some(id), _) => id,
        (None, Some(_)) => {
            let v = shown(String::new())?;
            if v.get("matches").is_some() {
                return Err(miette!(
                    "more than one member matches; give their full email"
                ));
            }
            v["submission"]
                .as_i64()
                .ok_or_else(|| miette!("they have no submission yet"))?
        }
        (None, None) => unreachable!("clap requires one"),
    };
    let reply = api
        .post(
            &format!("/courses/{c}/submissions/{id}/regrade"),
            &serde_json::json!({ "tell": tell }),
        )
        .map_err(|e| miette!("{e}"))?;
    let mut lines = vec![manage::regrade_queued(id, &reply, &tell)];
    if args.wait && args.for_.is_some() {
        let before = shown(manage::query(&[("submission", Some(id.to_string()))]))
            .ok()
            .and_then(|v| manage::everything(&v["earlier"]));
        loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let v = shown(manage::query(&[("submission", Some(id.to_string()))]))?;
            match v["run"]["status"].as_str() {
                Some("queued" | "grading") => continue,
                _ => {
                    lines.push(manage::regraded(before.as_deref(), &v));
                    break;
                }
            }
        }
    }
    print_lines(lines)
}

fn run_retime(args: cli::RetimeArgs) -> Result<()> {
    let (api, a) = assignment_path(args.course.clone(), &args.assignment)?;
    let id = match args.submission {
        Some(id) => id,
        None => {
            let v = api
                .get(&format!("{a}/results/{}", segment(&args.for_)))
                .map_err(|e| miette!("{e}"))?;
            if v.get("matches").is_some() {
                return Err(miette!(
                    "more than one member matches; give their full email"
                ));
            }
            v["submission"]
                .as_i64()
                .ok_or_else(|| miette!("they have no submission yet"))?
        }
    };
    let (_, c) = course_here(args.course)?;
    let reply = api
        .put(
            &format!("/courses/{c}/submissions/{id}/counted-at"),
            &serde_json::json!({ "at": args.at }),
        )
        .map_err(|e| miette!("{e}"))?;
    print_lines(vec![manage::retimed(&args.for_, &reply)])
}

fn run_results(cmd: ResultsCmd) -> Result<()> {
    let lines = match cmd {
        ResultsCmd::List {
            assignment,
            course,
            search,
            dropped,
            staff,
        } => {
            let (api, a) = assignment_path(course, &assignment)?;
            let q = manage::query(&[
                ("search", search),
                ("dropped", dropped.then(|| "true".to_owned())),
                ("staff", staff.then(|| "true".to_owned())),
            ]);
            manage::results_list(
                &api.get(&format!("{a}/results{q}"))
                    .map_err(|e| miette!("{e}"))?,
            )
        }
        ResultsCmd::Show {
            assignment,
            student,
            course,
            submission,
        } => {
            let (api, a) = assignment_path(course, &assignment)?;
            let q = manage::query(&[("submission", submission.map(|s| s.to_string()))]);
            match student {
                Some(who) => manage::results_staff(
                    &api.get(&format!("{a}/results/{}{q}", segment(&who)))
                        .map_err(|e| miette!("{e}"))?,
                ),
                None => manage::results_mine(
                    &api.get(&format!("{a}/my-results{q}"))
                        .map_err(|e| miette!("{e}"))?,
                ),
            }
        }
        ResultsCmd::Export {
            assignment,
            course,
            dropped,
            staff,
            tests,
            out,
        } => {
            let (api, a) = assignment_path(course, &assignment)?;
            let q = manage::query(&[
                ("dropped", dropped.then(|| "true".to_owned())),
                ("staff", staff.then(|| "true".to_owned())),
                ("tests", tests.then(|| "true".to_owned())),
            ]);
            let (name, bytes) = api
                .download(&format!("{a}/export.csv{q}"))
                .map_err(|e| miette!("{e}"))?;
            if out.as_deref() == Some("-") {
                use std::io::Write;
                std::io::stdout()
                    .write_all(&bytes)
                    .map_err(|e| miette!("{e}"))?;
                return Ok(());
            }
            let path = match out {
                Some(file) => {
                    let file = expand_tilde(PathBuf::from(file));
                    std::fs::write(&file, &bytes)
                        .map_err(|e| miette!("cannot write {}: {e}", file.display()))?;
                    file
                }
                None => {
                    download::save(Path::new("."), &name, &bytes).map_err(|e| miette!("{e}"))?
                }
            };
            vec![manage::exported(
                &path.display().to_string(),
                &String::from_utf8_lossy(&bytes),
            )]
        }
        ResultsCmd::History {
            assignment,
            for_,
            course,
        } => {
            let (api, a) = assignment_path(course, &assignment)?;
            manage::history(
                &api.get(&format!("{a}/results/{}/history", segment(&for_)))
                    .map_err(|e| miette!("{e}"))?,
            )
        }
        ResultsCmd::Release {
            assignment,
            course,
            undo,
        } => {
            let (api, a) = assignment_path(course, &assignment)?;
            if undo {
                let reply = api
                    .delete(&format!("{a}/release"))
                    .map_err(|e| miette!("{e}"))?;
                let mut lines = vec![format!("results of {assignment} are no longer released")];
                lines.extend(reply["warning"].as_str().map(|w| format!("warning: {w}")));
                lines
            } else {
                let reply = api
                    .post(&format!("{a}/release"), &serde_json::json!({}))
                    .map_err(|e| miette!("{e}"))?;
                vec![manage::released(&assignment, &reply)]
            }
        }
        ResultsCmd::Notify {
            assignment,
            course,
            student,
        } => {
            let (api, a) = assignment_path(course, &assignment)?;
            let q = manage::query(&[("for", student)]);
            let reply = api
                .post(&format!("{a}/notify{q}"), &serde_json::json!({}))
                .map_err(|e| miette!("{e}"))?;
            vec![manage::queued(&reply)]
        }
    };
    print_lines(lines)
}

fn run_use(args: UseArgs) -> Result<()> {
    if args.clear {
        account::set_course(None).map_err(|e| miette!("{e}"))?;
        return print_lines(vec!["no default course".to_owned()]);
    }
    let Some(course) = args.course else {
        let saved = account::load().and_then(|s| s.course);
        return print_lines(vec![
            saved.unwrap_or_else(|| "no default course".to_owned()),
        ]);
    };
    // Members (and admins) can list its assignments: proof the course is theirs.
    api()?
        .get(&format!("/courses/{}/assignments", segment(&course)))
        .map_err(|e| miette!("{e}"))?;
    account::set_course(Some(course.clone())).map_err(|e| miette!("{e}"))?;
    print_lines(vec![format!("now using {course}")])
}

fn run_assignments(cmd: AssignmentsCmd) -> Result<()> {
    let lines = match cmd {
        AssignmentsCmd::List { course } => {
            let (api, c) = course_here(course)?;
            manage::assignments(
                &api.get(&format!("/courses/{c}/assignments"))
                    .map_err(|e| miette!("{e}"))?,
            )
        }
        AssignmentsCmd::Show { assignment, course } => {
            let (api, c) = course_here(course)?;
            manage::assignment(
                &api.get(&format!(
                    "/courses/{c}/assignments/{}",
                    segment(&assignment)
                ))
                .map_err(|e| miette!("{e}"))?,
            )
        }
    };
    print_lines(lines)
}

fn run_builds(cmd: BuildsCmd) -> Result<()> {
    let BuildsCmd::Log {
        assignment,
        build,
        course,
        phase,
        follow,
    } = cmd;
    let here = std::env::current_dir().map_err(|e| miette!("{e}"))?;
    let (to, chosen) = endpoint(course, &here)?;
    let path = build_log::path(&segment(&chosen.id), &segment(&assignment), build, &phase);
    let print_stored = || -> Result<()> {
        let text = build_log::stored(&to, &path).map_err(|e| miette!("{e}"))?;
        build_log::print_text(&mut build_log::printed(std::io::stdout().lock()), &text)
            .map_err(|e| miette!("write error: {e}"))
    };
    if !follow {
        return print_stored();
    }
    let mut out = build_log::printed(std::io::stdout().lock());
    match build_log::follow(&to, &path, |line| {
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    })
    .map_err(|e| miette!("{e}"))?
    {
        build_log::Followed::Ended => Ok(()),
        // Over already (its log is stored), or not started.
        build_log::Followed::NotRunning => print_stored()
            .map_err(|_| miette!("build {build}'s {phase} isn't running and has no log yet")),
    }
}

/// Follow `build`'s `phase` to stderr while `hammer upload --wait --logs`
/// waits. False if it still needs its stored log: the phase was over already
/// (it can end between two polls), or its follow printed nothing. That log is
/// stored just before the build's status moves on, so it's read after the wait.
fn follow_to_stderr(
    to: &upload::Endpoint,
    course: &str,
    assignment: &str,
    build: i64,
    phase: &str,
) -> bool {
    let path = build_log::path(&segment(course), &segment(assignment), build, phase);
    let mut printed = 0usize;
    let followed = {
        let mut err = build_log::printed(std::io::stderr().lock());
        build_log::follow(to, &path, |line| {
            printed += 1;
            let _ = writeln!(err, "{line}");
        })
    };
    match followed {
        Ok(how) => !needs_stored(&how, printed),
        Err(e) => {
            let _ = writeln!(
                std::io::stderr(),
                "(the {phase} log couldn't be followed: {e})"
            );
            false
        }
    }
}

/// Whether a followed phase still needs its stored log: it wasn't running,
/// or its follow ended without a line (the pod's log couldn't be read).
fn needs_stored(how: &build_log::Followed, printed: usize) -> bool {
    matches!(how, build_log::Followed::NotRunning) || printed == 0
}

/// A phase's stored log to stderr, if it has one (colour codes stripped
/// unless stderr is a terminal).
fn stored_to_stderr(to: &upload::Endpoint, path: &str) {
    if let Ok(text) = build_log::stored(to, path) {
        let _ = build_log::print_text(&mut build_log::printed(std::io::stderr().lock()), &text);
    }
}

fn run_users(cmd: UsersCmd) -> Result<()> {
    let api = api()?;
    let lines = match cmd {
        UsersCmd::List { role, search, page } => manage::users(
            &api.get(&format!(
                "/users{}",
                manage::query(&[
                    ("role", role),
                    ("search", search),
                    ("page", Some(page.to_string()))
                ])
            ))
            .map_err(|e| miette!("{e}"))?,
        ),
        UsersCmd::Show { query } => manage::user(
            &api.get(&format!("/users/{}", segment(&query)))
                .map_err(|e| miette!("{e}"))?,
        ),
        UsersCmd::Role { email, role } => manage::role_set(
            &api.put(
                &format!("/users/{}/role", segment(&email)),
                &serde_json::json!({ "role": role }),
            )
            .map_err(|e| miette!("{e}"))?,
        ),
        UsersCmd::Signout { email } => {
            let ended = api
                .delete(&format!("/users/{}/sessions", segment(&email)))
                .map_err(|e| miette!("{e}"))?;
            vec![format!("{} session(s) ended", ended["ended"])]
        }
    };
    print_lines(lines)
}

fn run_registries(cmd: RegistriesCmd) -> Result<()> {
    let lines = match cmd {
        RegistriesCmd::List => registries::list(&api()?),
        RegistriesCmd::Enable { id, image, env } => registries::enable(&api()?, &id, image, env),
        RegistriesCmd::Upgrade { id } => registries::upgrade(&api()?, &id),
        RegistriesCmd::Disable { id } => registries::disable(&api()?, &id),
        RegistriesCmd::Versions { id, package, via } => registry_via(&id, via)?
            .versions(&id, &package)
            .map(|v| registry_calls::versions_lines(&v)),
        RegistriesCmd::Lock {
            id,
            packages,
            targets,
            requires,
            via,
        } => run_lock(&id, &packages, &targets, requires, via),
        RegistriesCmd::Signals { id, packages, via } => registry_via(&id, via)?
            .signals(&id, &packages)
            .map(|s| registry_calls::signals_lines(&s)),
    }
    .map_err(|e| miette!("{e}"))?;
    print_lines(lines)
}

/// Each package's version picked from `versions` (the newest stable that
/// fits, or the pinned one), then the lock, through the same way.
fn run_lock(
    id: &str,
    packages: &[registry_lock::Asked],
    targets: &[String],
    requires: Vec<(String, String)>,
    via: cli::ViaArgs,
) -> Result<Vec<String>, String> {
    let configured = recipes_env().is_some() || !via.recipes.is_empty();
    let store = if configured {
        let dirs = recipe_dirs(&via.recipes, true).map_err(|e| e.to_string())?;
        Some(load_recipes(&dirs).map_err(|e| e.to_string())?)
    } else {
        None
    };
    let context = pedagog_registry::v1::Context {
        targets: registry_calls::targets(targets),
        requires: registry_lock::context_requires(store.as_ref(), id, requires)?,
        missing: registry_lock::context_missing(store.as_ref(), id),
    };
    let via = registry_via(id, via).map_err(|e| e.to_string())?;
    let mut chosen = Vec::new();
    for asked in packages {
        let versions = via.versions(id, &asked.id)?;
        chosen.push(registry_lock::choose(asked, &versions, &context)?);
    }
    let wanted: Vec<_> = chosen.iter().map(|c| c.wanted.clone()).collect();
    let answer = via.lock(id, &wanted, &context)?;
    let mut lines: Vec<String> = chosen.iter().map(registry_lock::Chosen::line).collect();
    lines.extend(registry_calls::target_notes(
        targets.is_empty(),
        &context.targets,
        &answer.instance_targets,
    ));
    lines.extend(registry_calls::lock_lines(&answer.locked));
    lines.extend(registry_calls::note_lines(&answer.notes));
    Ok(lines)
}

/// The logged-in instance, unless `--local` or `--image`, or none is logged
/// in: then the registry's interface run here, from the recipes' image.
fn registry_via(id: &str, via: cli::ViaArgs) -> Result<registry_calls::Via> {
    let local = via.local || via.image.is_some();
    match registry_calls::choose(local, account::load()) {
        Ok(session) => Ok(registry_calls::Via::Instance {
            api: manage::Api::new(&session.api, session.token).map_err(|e| miette!("{e}"))?,
            host: session.api,
        }),
        Err(why) => {
            let image = match via.image {
                Some(image) => image,
                None => recipes_image(id, &via.recipes, why)?,
            };
            Ok(registry_calls::Via::Local {
                engine: registry_calls::engine(),
                image,
                why,
            })
        }
    }
}

/// The image the recipes name for registry `id`'s interface.
fn recipes_image(id: &str, extra: &[PathBuf], why: registry_calls::WhyLocal) -> Result<String> {
    let dirs = recipe_dirs(extra, true).map_err(|e| match why {
        registry_calls::WhyLocal::NoInstance => miette!(
            "no instance is logged in, so {id} runs here, from the recipes' image: {e}\n\
             Or `hammer login` to ask the instance"
        ),
        registry_calls::WhyLocal::Asked => e,
    })?;
    let store = load_recipes(&dirs)?;
    let recipe = store
        .registries()
        .into_iter()
        .find(|r| r.id.as_str() == id)
        .ok_or_else(|| miette!("the recipes define no registry {id:?}"))?;
    match &recipe.interface.image {
        Some(image) => Ok(image.reference.clone()),
        None => Err(miette!(
            "the recipes have no image for {id} (building one isn't supported yet): give one with --image"
        )),
    }
}

fn run_courses(cmd: CoursesCmd) -> Result<()> {
    let lines = match cmd {
        CoursesCmd::List { all, search, page } => {
            let api = api()?;
            let q = if all {
                manage::query(&[
                    ("all", Some("true".into())),
                    ("search", search),
                    ("page", Some(page.to_string())),
                ])
            } else {
                String::new()
            };
            manage::courses(
                &api.get(&format!("/courses{q}"))
                    .map_err(|e| miette!("{e}"))?,
            )
        }
        CoursesCmd::Show { course } => {
            let (api, c) = course_here(course)?;
            manage::course(
                &api.get(&format!("/courses/{c}"))
                    .map_err(|e| miette!("{e}"))?,
            )
        }
        CoursesCmd::Rename { course, id, name } => {
            let (api, c) = course_here(course)?;
            let renamed = api
                .patch(
                    &format!("/courses/{c}"),
                    &serde_json::json!({ "id": id, "name": name }),
                )
                .map_err(|e| miette!("{e}"))?;
            let mut lines = vec![format!(
                "{} -> {}: {}",
                renamed["was"].as_str().unwrap_or("?"),
                renamed["id"].as_str().unwrap_or("?"),
                renamed["name"].as_str().unwrap_or("")
            )];
            if let (Some(to), Some(was)) = (renamed["id"].as_str(), renamed["was"].as_str())
                && to != was
            {
                if account::load().and_then(|s| s.course).as_deref() == Some(was) {
                    account::set_course(Some(to.to_owned())).map_err(|e| miette!("{e}"))?;
                    lines.push(format!("now using {to}"));
                }
                lines.push("update the course repo's course.yml to the new id".to_owned());
            }
            lines
        }
        CoursesCmd::Create {
            id,
            name,
            instructors,
        } => {
            let made = api()?
                .post(
                    "/courses",
                    &serde_json::json!({ "id": id, "name": name, "instructors": instructors }),
                )
                .map_err(|e| miette!("{e}"))?;
            let who: Vec<&str> = made["instructors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| e.as_str())
                .collect();
            vec![format!("created {id}; instructors: {}", who.join(", "))]
        }
    };
    print_lines(lines)
}

fn run_members(cmd: MembersCmd) -> Result<()> {
    let lines = match cmd {
        MembersCmd::List {
            course,
            role,
            dropped,
        } => {
            let (api, c) = course_here(course)?;
            manage::members(
                &api.get(&format!(
                    "/courses/{c}/members{}",
                    manage::query(&[("role", role), ("dropped", dropped.then(|| "true".into()))])
                ))
                .map_err(|e| miette!("{e}"))?,
            )
        }
        MembersCmd::Show { course, query } => {
            let (api, c) = course_here(course)?;
            manage::member(
                &api.get(&format!("/courses/{c}/members/{}", segment(&query)))
                    .map_err(|e| miette!("{e}"))?,
            )
        }
        MembersCmd::Add {
            course,
            emails,
            role,
            name,
            given,
            family,
        } => {
            let (api, course) = course_here(course)?;
            if (name.is_some() || given.is_some() || family.is_some()) && emails.len() > 1 {
                return Err(miette!(
                    "--name, --given and --family go with a single email"
                ));
            }
            let mut lines = Vec::new();
            for email in &emails {
                let added = api
                    .put(
                        &format!("/courses/{course}/members/{}", segment(email)),
                        &serde_json::json!({
                            "role": role,
                            "name": name.clone().unwrap_or_default(),
                            "given": given,
                            "family": family,
                        }),
                    )
                    .map_err(|e| several(&emails, email, e))?;
                lines.push(manage::added(&added));
            }
            lines
        }
        MembersCmd::Name {
            email,
            course,
            given,
            family,
        } => {
            let (api, course) = course_here(course)?;
            let m = api
                .put(
                    &format!("/courses/{course}/members/{}/name", segment(&email)),
                    &serde_json::json!({ "given": given, "family": family }),
                )
                .map_err(|e| miette!("{e}"))?;
            vec![format!(
                "{email} is {}",
                m["member"]["name"].as_str().unwrap_or("")
            )]
        }
        MembersCmd::Drop { course, emails } => {
            let (api, course) = course_here(course)?;
            let mut lines = Vec::new();
            for email in &emails {
                api.delete(&format!("/courses/{course}/members/{}", segment(email)))
                    .map_err(|e| several(&emails, email, e))?;
                lines.push(format!("dropped {email} from {course}"));
            }
            lines
        }
        MembersCmd::Import {
            course,
            file,
            sync,
            yes,
        } => {
            let (api, course) = course_here(course)?;
            let file = expand_tilde(file);
            let csv = std::fs::read_to_string(&file)
                .map_err(|e| miette!("cannot read {}: {e}", file.display()))?;
            let path = format!("/courses/{course}/members/import");
            if sync && !yes {
                let dry = api
                    .post_text(
                        &format!("{path}?sync=true&dry_run=true"),
                        "text/csv",
                        csv.clone(),
                    )
                    .map_err(|e| miette!("{e}"))?;
                let drops = manage::would_drop(&dry);
                if !drops.is_empty() && !confirm(&drops)? {
                    return print_lines(vec!["nothing changed".to_owned()]);
                }
            }
            manage::imported(
                &api.post_text(
                    &format!("{path}{}", if sync { "?sync=true" } else { "" }),
                    "text/csv",
                    csv,
                )
                .map_err(|e| miette!("{e}"))?,
            )
        }
    };
    print_lines(lines)
}

/// An error for one of several emails names it; the api's message already
/// names a single one.
fn several(emails: &[String], email: &str, e: String) -> miette::Report {
    if emails.len() > 1 {
        miette!("{email}: {e}")
    } else {
        miette!("{e}")
    }
}

/// Ask before a sync drops students.
fn confirm(drops: &[String]) -> Result<bool> {
    println!("would drop {}: {}", drops.len(), drops.join(", "));
    print!("drop them? [y/N] ");
    std::io::stdout().flush().map_err(|e| miette!("{e}"))?;
    let mut answer = String::new();
    std::io::stdin()
        .read_line(&mut answer)
        .map_err(|e| miette!("{e}"))?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

/// The logged-in api and the course chosen from `-c`, the nearest course.yml
/// at or above `dir`, or `hammer use`.
fn endpoint(flag: Option<String>, dir: &Path) -> Result<(upload::Endpoint, course::Chosen)> {
    let session = account::load().ok_or_else(|| miette!("not logged in: run `hammer login`"))?;
    let chosen = course::choose(flag, dir, session.course.clone()).map_err(|e| miette!("{e}"))?;
    course::check_api(&chosen, &session.api).map_err(|e| miette!("{e}"))?;
    Ok((
        upload::Endpoint {
            base: account::rest(&session.api),
            token: session.token,
        },
        chosen,
    ))
}

fn run_submit(args: SubmitArgs) -> Result<()> {
    let paths: Vec<PathBuf> = args.paths.into_iter().map(expand_tilde).collect();
    let files = submit::collect(&paths).map_err(|e| miette!("{e}"))?;
    let here = std::env::current_dir().map_err(|e| miette!("{e}"))?;
    let (to, course) = endpoint(args.course, &here)?;
    let mut params: Vec<(&str, &str)> = Vec::new();
    if let Some(email) = &args.for_ {
        params.push(("for", email));
    }
    if let Some(at) = &args.at {
        params.push(("at", at));
    }
    if args.skip_rules {
        params.push(("skip", "required,size"));
    }
    if args.not_an_attempt {
        params.push(("attempt", "false"));
    }
    if args.over_limit {
        params.push(("over_limit", "true"));
    }
    let course_id = segment(&course.id);
    let submitted = submit::send(&to, &course_id, &segment(&args.assignment), &params, &files)
        .map_err(|e| {
            miette!(
                "{}",
                submit::hinted(&e, args.for_.is_some(), args.skip_rules)
            )
        })?;
    for line in submit::describe(&submitted) {
        println!("{line}");
    }
    if !args.wait {
        return Ok(());
    }
    let run = submit::wait(
        &to,
        &course_id,
        submitted.submission_id,
        submitted.run_id,
        |r| match (r.status.as_str(), r.queue_position) {
            ("queued", Some(p)) => println!("queued (position {p})..."),
            ("grading", _) => println!("grading..."),
            _ => {}
        },
    )
    .map_err(|e| miette!("{e}"))?;
    let (graded, lines) = submit::outcome(&run);
    // The api gives students no scores or problems: show them what they may see now.
    let student = run.score.is_none() && run.problems.is_empty() && run.error.is_none();
    if student {
        let mine = api()?
            .get(&format!(
                "/courses/{course_id}/assignments/{}/my-results?submission={}",
                segment(&args.assignment),
                submitted.submission_id
            ))
            .map_err(|e| miette!("{e}"))?;
        let lines = manage::results_mine(&mine);
        return if graded {
            print_lines(lines)
        } else {
            Err(miette!("{}", lines.join("\n")))
        };
    }
    if graded {
        for line in lines {
            println!("{line}");
        }
        Ok(())
    } else {
        Err(miette!("{}", lines.join("\n")))
    }
}

fn run_upload(args: UploadArgs) -> Result<()> {
    let dir = expand_tilde(args.dir.clone());
    let assignment_path = dir.join("assignment.yml");
    let src = std::fs::read_to_string(&assignment_path)
        .map_err(|e| miette!("cannot read {}: {}", assignment_path.display(), e))?;
    let assignment = AssignmentYaml::parse(&src).map_err(|e| parse_report(&e, &assignment_path))?;
    let files = detect_files(&assignment_path, &assignment.files)?;
    let renamed = assignment.renamed().into_iter();
    if let Some(problem) = renamed.chain(files.problems(&assignment)).next() {
        return Err(miette!("{problem}"));
    }
    let configured = recipes_env().is_some() || !args.recipes.is_empty();
    if configured {
        let dirs = recipe_dirs(&args.recipes, args.quiet)?;
        let store = RecipeStore::load(&dirs)
            .map_err(|errs| miette!("failed to load {} recipe file(s)", errs.len()))?;
        for warning in check_every_target(&assignment, &store).map_err(|e| resolve_report(*e))? {
            emit_warning(
                &warning,
                "The instance builds on its own processor; on that one, the build fails.",
                args.quiet,
            );
        }
        // The instance warns about valid packages itself.
        check_packages(&assignment, &store)?;
    } else {
        emit_warning(
            "skipping the local resolve check (no recipes configured)",
            "Set HAMMER_RECIPES or pass --recipes <dir> to check before uploading; jobs checks either way.",
            args.quiet,
        );
    }

    let (to, course) = endpoint(args.course, &dir)?;
    let archive = upload::pack(&dir).map_err(|e| miette!("{e}"))?;
    let regrade = args.regrade.then_some(args.notify);
    let uploaded = upload::send(&to, &segment(&course.id), archive, regrade, args.take_dates)
        .map_err(|e| miette!("{e}"))?;
    println!(
        "uploaded {}/{} (tree {}, {} bytes) as upload {}{}",
        uploaded.course,
        uploaded.assignment,
        &uploaded.tree_hash[..12.min(uploaded.tree_hash.len())],
        uploaded.size_bytes,
        uploaded.upload_id,
        course.origin()
    );
    println!("build {} dispatched", uploaded.build.build_id);
    if let Some(notify) = regrade {
        println!(
            "every student's submission that counts (under highest, each graded one) will be regraded once it's current (notify: {notify})"
        );
    } else if let Some(n) = uploaded.outdated_after.filter(|n| *n > 0) {
        println!(
            "without a regrade, {} will be outdated once build {} is current; regrade them later \
             with: hammer regrade {} --outdated",
            manage::results_of(n),
            uploaded.build.build_id,
            uploaded.assignment
        );
    }
    if !uploaded.date_diff.is_empty() {
        println!("the course's dates differ from the file's:");
        for d in &uploaded.date_diff {
            println!(
                "  {}: course {}, file {}",
                d.field.replace('_', " "),
                d.course,
                d.file.as_deref().unwrap_or("-")
            );
        }
    }
    if let Some(note) = &uploaded.dates_note {
        println!("{note}");
    }
    for warning in &uploaded.warnings {
        let (message, help) = manage::split_help(warning);
        emit_warning(&message, &help, args.quiet);
    }
    if !args.wait {
        return Ok(());
    }
    let mut shown: Vec<&str> = Vec::new();
    let status = upload::wait(
        &to,
        &segment(&uploaded.course),
        &segment(&uploaded.assignment),
        uploaded.build.build_id,
        |s| {
            let stage = match (s.build_status.as_str(), s.validation_status.as_str()) {
                ("running", _) => "building",
                ("succeeded", "pending" | "queued") => "queued for validation",
                ("succeeded", "running") => "validating",
                _ => return,
            };
            println!("{stage}...");
            if args.logs
                && let Some(phase) = match stage {
                    "building" => Some("build"),
                    "validating" => Some("validation"),
                    _ => None,
                }
            {
                let _ = std::io::stdout().flush();
                if follow_to_stderr(
                    &to,
                    &uploaded.course,
                    &uploaded.assignment,
                    uploaded.build.build_id,
                    phase,
                ) {
                    shown.push(phase);
                }
            }
        },
    )
    .map_err(|e| miette!("{e}"))?;
    if args.logs {
        // A phase that ran between two polls, or whose follow printed nothing.
        for phase in ["build", "validation"] {
            if !shown.contains(&phase) {
                stored_to_stderr(
                    &to,
                    &build_log::path(
                        &segment(&uploaded.course),
                        &segment(&uploaded.assignment),
                        uploaded.build.build_id,
                        phase,
                    ),
                );
            }
        }
    }
    let (ok, line) = upload::outcome(&status);
    if ok {
        println!("{line}");
        println!("image: {}", status.image_ref);
        for warning in &status.validation_warnings {
            emit_warning(warning, "", args.quiet);
        }
        for note in &status.validation_notes {
            emit_warning(
                &format!("the tests noted, on the reference solution: {note}"),
                "students whose files have the same names get the same note",
                args.quiet,
            );
        }
        return Ok(());
    }
    let mut details: Vec<String> = status.validation_problems.clone();
    if let Some(error) = &status.error {
        details.push(error.clone());
    }
    Err(miette!("{line}\n{}", details.join("\n")))
}

fn emit_warning(message: &str, help: &str, quiet: bool) {
    if quiet {
        return;
    }
    // Trailing newline separates consecutive warnings or a warning from an error.
    eprintln!(
        "{}",
        warning_text(message, help, GraphicalReportHandler::new())
    );
}

/// A warning as miette draws it.
fn warning_text(message: &str, help: &str, handler: GraphicalReportHandler) -> String {
    let mut diag = MietteDiagnostic::new(message).with_severity(Severity::Warning);
    if !help.is_empty() {
        diag = diag.with_help(help.to_string());
    }
    let report = Report::from(diag);
    let mut buf = String::new();
    let _ = handler.render_report(&mut buf, report.as_ref());
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `report` as hammer prints an error, `width` columns wide.
    fn drawn(report: &Report, width: usize) -> String {
        struct Drawn<'a>(&'a Report, usize);
        impl std::fmt::Debug for Drawn<'_> {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                use miette::ReportHandler;
                handler(self.0.as_ref())
                    .width(self.1)
                    .force_graphical(true)
                    .color(false)
                    .unicode(true)
                    .build()
                    .debug(self.0.as_ref(), f)
            }
        }
        format!("{:?}", Drawn(report, width))
    }

    #[test]
    fn a_snippets_lines_are_not_wrapped() {
        let path = Path::new("/a/long/path/to/the/course/toolchains-string/assignment.yml");
        let source = "name: a name long enough to go past forty columns";
        let err = AssignmentYaml::parse(source).unwrap_err();
        let drawn = drawn(&parse_report(&err, path), 40);
        for whole in [
            format!("--> {}:1:1", path.display()),
            format!("1 | {source}"),
        ] {
            assert!(drawn.lines().any(|l| l.ends_with(&whole)), "{drawn}");
        }
    }

    #[test]
    fn prose_still_wraps() {
        let drawn = drawn(
            &miette!(
                "the api refused the upload because the course is archived and takes no new versions"
            ),
            40,
        );
        assert!(drawn.lines().count() > 1, "{drawn}");
        assert!(drawn.lines().all(|l| l.chars().count() <= 40), "{drawn}");
    }

    #[test]
    fn a_warnings_bullets_each_get_a_line() {
        let (message, help) = manage::split_help(
            "web_preview is on, so they get around these limits:\n- Downloads off (`file_downloads`): a file server the student starts lets their browser download any file in the workspace\n- Uploads off (`file_uploads`): a form\n  help: leave `web_preview` off for exams",
        );
        let handler = GraphicalReportHandler::new_themed(miette::GraphicalTheme::unicode_nocolor())
            .with_width(80);
        let drawn = warning_text(&message, &help, handler);
        assert_eq!(
            drawn.lines().collect::<Vec<_>>(),
            [
                "  ⚠ web_preview is on, so they get around these limits:",
                "  │ - Downloads off (`file_downloads`): a file server the student starts lets",
                "  │ their browser download any file in the workspace",
                "  │ - Uploads off (`file_uploads`): a form",
                "  help: leave `web_preview` off for exams",
            ]
        );
    }

    #[test]
    fn a_follow_that_printed_nothing_falls_back_to_the_stored_log() {
        use build_log::Followed::{Ended, NotRunning};
        assert!(!needs_stored(&Ended, 12));
        assert!(
            needs_stored(&Ended, 0),
            "ended before the pod's log was read"
        );
        assert!(needs_stored(&NotRunning, 0));
    }

    fn store_with_platform_files(per_ingredient: &[&str]) -> RecipeStore {
        let dir = std::env::temp_dir().join(format!(
            "hammer-targets-{}-{}",
            std::process::id(),
            per_ingredient.join("-")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let sha = "ab".repeat(32);
        let ingredients: String = per_ingredient
            .iter()
            .enumerate()
            .map(|(n, target)| {
                format!("  - output: f{n}\n    files:\n      {target}:\n        sha256: {sha}\n        url: https://example.com/f\n")
            })
            .collect();
        for (rel, src) in [
            ("os/a.yaml", "id: os-a\nupstream: base:1\nimage: pedagog/a:1\nhooks:\n  build:\n    init: []\n  pkg:\n    install:\n      args: [packages]\n      steps: []\n".to_owned()),
            ("platforms/workspace.yaml", format!("platform: workspace\nos: [os-a]\nhooks:\n  build:\n    steps: []\n  entrypoint: [run]\ningredients:\n{ingredients}")),
        ] {
            std::fs::create_dir_all(dir.join(rel).parent().unwrap()).unwrap();
            std::fs::write(dir.join(rel), src).unwrap();
        }
        RecipeStore::load(&[dir]).unwrap()
    }

    #[test]
    fn an_upload_warns_about_a_target_it_cant_build_on() {
        let a: AssignmentYaml = serde_yaml::from_str(
            "id: t\nname: T\nenvironment:\n  os: os-a\n  platform:\n    kind: workspace\n",
        )
        .unwrap();
        let warnings =
            check_every_target(&a, &store_with_platform_files(&["linux-arm64"])).unwrap();
        assert_eq!(
            warnings,
            [
                "it can't build on linux-x64: platform/workspace: f0 has no file for linux-x64 (it has linux-arm64)"
            ]
        );
        let none = check_every_target(
            &a,
            &store_with_platform_files(&["linux-arm64", "linux-x64"]),
        );
        assert!(
            none.is_err_and(|e| matches!(*e, ResolveError::MissingTarget { .. })),
            "no target has every file"
        );
    }

    #[test]
    fn an_empty_hammer_recipes_is_unset() {
        assert_eq!(recipes_dir(None), None);
        assert_eq!(recipes_dir(Some(String::new())), None);
        assert_eq!(recipes_dir(Some("  ".into())), None);
        assert_eq!(recipes_dir(Some("/r".into())), Some(PathBuf::from("/r")));
    }

    fn store_with_a_registry(name: &str) -> RecipeStore {
        let dir =
            std::env::temp_dir().join(format!("hammer-registry-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let digest = "sha256:".to_owned() + &"ab".repeat(32);
        for (rel, src) in [
            ("os/a.yaml", "id: os-a\nupstream: base:1\nimage: pedagog/a:1\nhooks:\n  build:\n    init: []\n  pkg:\n    install:\n      args: [packages]\n      steps: []\n".to_owned()),
            ("platforms/workspace.yaml", "platform: workspace\nos: [os-a]\nhooks:\n  build:\n    steps: []\n  entrypoint: [run]\n".to_owned()),
            ("registries/open-vsx.yaml", format!("id: open-vsx\nnamespace: vscode\ncontract: 1\ninterface: {{ image: \"ghcr.io/x/open-vsx:1@{digest}\" }}\nneeds: {{ platform: workspace }}\ninstall: {{ build: \"i {{file}}\", session: \"i {{file}}\" }}\n")),
        ] {
            std::fs::create_dir_all(dir.join(rel).parent().unwrap()).unwrap();
            std::fs::write(dir.join(rel), src).unwrap();
        }
        let store = RecipeStore::load(std::slice::from_ref(&dir)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        store
    }

    fn with_packages(packages: &str) -> AssignmentYaml {
        serde_yaml::from_str(&format!(
            "id: t\nname: T\nenvironment:\n  os: os-a\n  platform:\n    kind: workspace\n  packages: {packages}\n"
        ))
        .unwrap()
    }

    #[test]
    fn plan_warns_that_valid_packages_arent_installed_yet() {
        let store = store_with_a_registry("valid");
        let warning =
            check_packages(&with_packages("[vscode:a.b@1, vscode:c.d@2]"), &store).unwrap();
        assert_eq!(
            warning.as_deref(),
            Some("packages aren't installed yet: a.b, c.d")
        );
        assert_eq!(check_packages(&with_packages("[]"), &store).unwrap(), None);
    }

    #[test]
    fn plan_shows_every_package_problem_with_its_help() {
        let store = store_with_a_registry("bad");
        let err = check_packages(&with_packages("[npm:x@1, vscode:a.b]"), &store).unwrap_err();
        assert_eq!(
            err.to_string(),
            "package npm:x@1: no registry has namespace \"npm\"\n  help: namespaces: vscode (open-vsx)\npackage vscode:a.b needs an exact version\n  help: write it as vscode:a.b@<version>"
        );
    }

    fn scratch(name: &str, dirs: &[&str]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hammer-{name}-{}", std::process::id()));
        for d in dirs {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        dir
    }

    fn sources(yaml: &str) -> FileSources {
        serde_yaml::from_str(yaml).unwrap()
    }

    #[test]
    fn detects_default_dirs_next_to_the_assignment() {
        let dir = scratch("defaults", &["tests", "starter"]);
        let files = detect_files(&dir.join("assignment.yml"), &FileSources::default()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            files,
            AssignmentFiles {
                starter: Some("starter".into()),
                tests: Some("tests".into()),
                solution: None,
            }
        );
    }

    #[test]
    fn uses_configured_source_dirs() {
        let dir = scratch("configured", &["src", "grading/hidden"]);
        let files = detect_files(
            &dir.join("assignment.yml"),
            &sources("starter: src\ntests: grading/hidden\n"),
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(files.starter.as_deref(), Some("src"));
        assert_eq!(files.tests.as_deref(), Some("grading/hidden"));
        assert_eq!(files.solution, None);
    }

    #[test]
    fn missing_configured_dir_is_an_error() {
        let dir = scratch("typo", &["tests"]);
        let err = detect_files(&dir.join("assignment.yml"), &sources("tests: gradng\n"));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(err.unwrap_err().to_string().contains("gradng/ not found"));
    }
}
