//! End to end on the kind cluster, through the api: personas log in with codes
//! from Mailpit into a fresh course; upload → Kaniko build (its log followed
//! live) → validation → verdict; egress; submissions → admission → grading;
//! roles; policies; regrades and their notices; visibility before and after
//! release; activation; the highest of three uploads counting, and the
//! attempts limit; sessions' routes through ForwardAuth and their closed
//! namespace; a workspace session from start to its end, and its terminal
//! record; an exam started from the browser.
//!
//! `cargo xtask e2e [FILTER…]` runs it (it needs `kind-up`, both images loaded
//! and `kind-deploy`); without `PEDAGOG_E2E` set it skips itself, so
//! `cargo test --workspace` stays offline. Checks share the course and run in
//! lanes side by side (a lane's checks share an assignment, so they run in
//! order); one that restarts jobs or measures the cluster runs alone, and one
//! whose prerequisite failed is skipped. Each prints its time. A filter runs
//! only the checks whose names contain it, plus what they build on.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use pedagog_e2e::schedule::{Outcome, Scheduler};
use pedagog_e2e::{
    Forward, Persona, Result, answers, flat, kubectl, latest_mail, made_since, mail_after, ok,
    root, run, sql, wait_for,
};

const D: &str = "kind.local";
const EXAMPLE: &str = "examples/linked-list-python";
const EXAMPLE_ID: &str = "linked-list-python";
const UPLOAD_EXAMPLE: &str = "examples/linked-list-python-upload";
const UPLOAD_ID: &str = "linked-list-python-upload";
const NESTED_EXAMPLE: &str = "examples/subspaces-python";
const NESTED_ID: &str = "subspaces-python";
const STUDENTS: [&str; 19] = [
    "good",
    "buggy",
    "zipped",
    "broken",
    "late",
    "browser",
    "nested",
    "highest",
    "session",
    "refill",
    "idle",
    "terminals",
    "killed",
    "unrecorded",
    "exam",
    "submitter",
    "commander",
    "reused-id-a",
    "reused-id-b",
];

struct Env {
    course: String,
    work: PathBuf,
    admin: Persona,
    prof: Persona,
    ta: Persona,
    _forwards: (Forward, Forward),
    /// Set by the checks that make them, used by later ones.
    second_build: Mutex<Option<String>>,
    good_first: Mutex<Option<String>>,
}

fn student(name: &str) -> Persona {
    Persona::new(name, &format!("e2e-{name}@{D}"))
}

fn path(rel: &str) -> String {
    root().join(rel).display().to_string()
}

fn at(hours: i64) -> String {
    (time::OffsetDateTime::now_utc() + time::Duration::hours(hours))
        .replace_nanosecond(0)
        .ok()
        .and_then(|t| {
            t.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_default()
}

fn first_number_after<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    text.split(word)
        .nth(1)?
        .split(|c: char| !c.is_ascii_digit())
        .find(|s| !s.is_empty())
}

fn require(cond: bool, why: impl FnOnce() -> String) -> Result<()> {
    if cond { Ok(()) } else { Err(why()) }
}

impl Env {
    /// A new course, or `reused` (the last run's) with `--reuse`.
    fn setup(reused: Option<String>) -> Result<Self> {
        ok(std::process::Command::new("cargo")
            .args(["build", "-q", "-p", "hammer"])
            .current_dir(root()))?;
        let forwards = Forward::api_and_mail()?;
        let course = reused
            .unwrap_or_else(|| format!("e2e-{}", time::OffsetDateTime::now_utc().unix_timestamp()));
        let work = root().join(format!("target/kind-e2e-{}", std::process::id()));
        std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
        let env = Self {
            admin: Persona::new("admin", &format!("e2e-admin@{D}")),
            prof: Persona::new("prof", &format!("e2e-prof@{D}")),
            ta: Persona::new("ta", &format!("e2e-ta@{D}")),
            course,
            work,
            _forwards: forwards,
            second_build: Mutex::new(None),
            good_first: Mutex::new(None),
        };
        println!("course {}", env.course);
        Ok(env)
    }

    /// Upload as the instructor, retrying while jobs is unreachable (just
    /// after it restarts, the api can briefly reach no replica).
    fn upload(&self, dir: &str, args: &[&str]) -> Result<(bool, String)> {
        let mut all = vec!["upload", dir, "-c", &self.course, "-q"];
        all.extend_from_slice(args);
        let mut said = self.prof.says(&all)?;
        for _ in 0..12 {
            if !said.1.contains("the build service is") {
                break;
            }
            std::thread::sleep(Duration::from_secs(5));
            said = self.prof.says(&all)?;
        }
        Ok(said)
    }

    fn submit(&self, who: &Persona, assignment: &str, args: &[&str]) -> Result<(bool, String)> {
        let mut all = vec!["submit", assignment];
        all.extend_from_slice(args);
        all.extend_from_slice(&["-c", &self.course]);
        who.says(&all)
    }

    /// The upload example's runs by users whose email is LIKE `pattern`.
    fn runs_of(&self, pattern: &str) -> String {
        format!(
            "SELECT g.status, g.score, g.total, g.notify, g.changes, g.reason, g.build_id, u.email
               FROM grading_runs g JOIN submissions s ON s.id = g.submission_id JOIN users u ON u.id = s.user_id
               JOIN assignments a ON a.id = s.assignment_id
              WHERE a.course_id = '{}' AND a.slug = '{UPLOAD_ID}' AND u.email LIKE '{pattern}'",
            self.course
        )
    }

    fn file(&self, name: &str) -> PathBuf {
        self.work.join(name)
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.work);
    }
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    ok(std::process::Command::new("cp").arg("-R").arg(from).arg(to))?;
    Ok(())
}

fn replace_in(file: &Path, from: &str, to: &str) -> Result<()> {
    let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    require(text.contains(from), || {
        format!("{} has no {from:?}", file.display())
    })?;
    std::fs::write(file, text.replace(from, to)).map_err(|e| e.to_string())
}

// ---- the checks, in order -------------------------------------------------

fn personas(e: &Env) -> Result<String> {
    ok(&mut kubectl(&[
        "-n",
        "pedagog-system",
        "exec",
        "deploy/pedagog-api",
        "--",
        "/usr/local/bin/pedagog-api",
        "add-admin",
        &e.admin.email,
    ]))?;
    e.admin.session()?;
    let say = |p: &Persona, args: &[&str]| -> Result<()> {
        let (ok, text) = p.says(args)?;
        require(ok, || format!("{} {args:?}: {text}", p.name))
    };
    say(&e.admin, &["users", "role", &e.prof.email, "staff"])?;
    e.prof.session()?;
    say(
        &e.prof,
        &["courses", "create", &e.course, "End-to-end checks"],
    )?;
    say(
        &e.prof,
        &[
            "members",
            "add",
            &e.ta.email,
            "--role",
            "grader",
            "-c",
            &e.course,
        ],
    )?;
    let mut emails: Vec<String> = STUDENTS.iter().map(|s| student(s).email).collect();
    emails.extend((1..=6).map(|n| format!("e2e-burst{n}@{D}")));
    let mut add = vec!["members", "add"];
    add.extend(emails.iter().map(String::as_str));
    add.extend_from_slice(&["-c", &e.course]);
    say(&e.prof, &add)?;
    e.ta.session()?;
    for s in STUDENTS {
        student(s).session()?;
    }
    Ok(format!(
        "admin, instructor, grader and {} students logged in; course created",
        STUDENTS.len()
    ))
}

fn example_validates(e: &Env) -> Result<String> {
    let (_, out) = e.upload(&path(EXAMPLE), &["--wait"])?;
    require(out.contains("validation passed: 10.0 / 10.0"), || {
        out.clone()
    })?;
    // Open, so a submission is refused for its platform (later), not its dates.
    e.prof.says(&[
        "policy", "set", EXAMPLE_ID, "--open", "always", "-c", &e.course,
    ])?;
    Ok("example validates (10/10)".into())
}

/// The current workspace build recorded a session image: its environment and
/// starter files, but not the tests or solution the full image has.
fn session_image_has_no_grading_files(e: &Env) -> Result<String> {
    let refs = sql(&format!(
        "SELECT b.session_image_ref || ' ' || b.image_ref FROM assignments a
           JOIN assignment_builds b ON b.id = a.current_build_id
          WHERE a.course_id = '{}' AND a.slug = '{EXAMPLE_ID}'",
        e.course
    ))?;
    let Some((session, full)) = refs.trim().split_once(' ') else {
        return Err(format!("the current build has no session image: {refs:?}"));
    };
    require(session == format!("{full}-session"), || {
        format!("session image {session} isn't beside {full}")
    })?;
    let script = "for p in /pedagog/tests /pedagog/solution /pedagog/starter /pedagog/bin/run-tests /usr/bin/code-server; do
  if [ -e \"$p\" ]; then echo \"has $p\"; else echo \"no $p\"; fi
done";
    let out = probe_in("e2e-session-image", "deny", session, script)?;
    for line in [
        "no /pedagog/tests",
        "no /pedagog/solution",
        "has /pedagog/starter",
        "has /pedagog/bin/run-tests",
        "has /usr/bin/code-server",
    ] {
        require(out.contains(line), || format!("session image: {out}"))?;
    }
    let out = probe_in("e2e-full-image", "deny", full, script)?;
    require(
        out.contains("has /pedagog/tests") && out.contains("has /pedagog/solution"),
        || format!("full image: {out}"),
    )?;
    Ok(format!(
        "{session} has the starter files, pytest helper and code-server, but no tests or solution"
    ))
}

fn reupload_rebuilds(e: &Env) -> Result<String> {
    let current = || {
        sql(&format!(
            "SELECT a.current_build_id FROM assignments a WHERE a.course_id = '{}' AND a.slug = '{EXAMPLE_ID}'",
            e.course
        ))
    };
    let before = current()?;
    let (_, out) = e.upload(&path(EXAMPLE), &["--wait"])?;
    let after = current()?;
    require(out.contains("validation passed") && after != before, || {
        format!("current build {before} -> {after}: {out}")
    })?;
    Ok(format!(
        "identical content builds again (build {before} -> {after})"
    ))
}

fn buggy_solution_fails(e: &Env) -> Result<String> {
    let buggy = e.file("buggy");
    copy_dir(&root().join(EXAMPLE), &buggy)?;
    replace_in(
        &buggy.join("solution/linked_list.py"),
        "raise IndexError(\"pop from empty list\")",
        "return None",
    )?;
    let (passed, out) = e.upload(&buggy.display().to_string(), &["--wait"])?;
    require(
        !passed && out.contains("pop-front: expected the solution to pass, but it failed"),
        || out.clone(),
    )?;
    let current = sql(&format!(
        "SELECT b.validation_status FROM assignments a JOIN assignment_builds b ON b.id = a.current_build_id
          WHERE a.course_id = '{}' AND a.slug = '{EXAMPLE_ID}'",
        e.course
    ))?;
    require(current == "passed", || {
        format!("the current build is '{current}'")
    })?;
    Ok("a buggy solution fails validation and doesn't replace the current build".into())
}

fn newer_upload_supersedes(e: &Env) -> Result<String> {
    let build = |out: String| first_number_after(&out, "build ").map(str::to_owned);
    let first = build(e.upload(&path(EXAMPLE), &[])?.1).ok_or("no first build")?;
    let second = build(e.upload(&path(EXAMPLE), &[])?.1).ok_or("no second build")?;
    let status = sql(&format!(
        "SELECT build_status FROM assignment_builds WHERE id = {first}"
    ))?;
    require(status == "superseded", || {
        format!("build {first} is '{status}'")
    })?;
    *e.second_build.lock().map_err(|x| x.to_string())? = Some(second.clone());
    Ok(format!("build {first} superseded by {second}"))
}

fn build_resumes_after_restart(e: &Env) -> Result<String> {
    let second = e
        .second_build
        .lock()
        .map_err(|x| x.to_string())?
        .clone()
        .ok_or("needs the supersede check")?;
    let stage = || {
        sql(&format!(
            "SELECT validation_status FROM assignment_builds WHERE id = {second}"
        ))
        .unwrap_or_default()
    };
    // Stop waiting once it's running, or once it's past that already.
    wait_for(Duration::from_secs(300), || {
        matches!(
            stage().as_str(),
            "running" | "passed" | "failed" | "skipped" | "invalid"
        )
    });
    let during = stage();
    ok(&mut kubectl(&[
        "-n",
        "pedagog-builds",
        "rollout",
        "restart",
        "deploy/pedagog-jobs",
    ]))?;
    ok(&mut kubectl(&[
        "-n",
        "pedagog-builds",
        "rollout",
        "status",
        "deploy/pedagog-jobs",
        "--timeout=180s",
    ]))?;
    jobs_takes_submissions(e)?;
    let finished = || {
        sql(&format!("SELECT validation_status FROM assignment_builds WHERE id = {second} AND finished_at IS NOT NULL"))
            .unwrap_or_default()
    };
    wait_for(Duration::from_secs(300), || !finished().is_empty());
    let final_ = finished();
    require(final_ == "passed", || {
        format!("build {second} after the restart: '{final_}'")
    })?;
    Ok(format!(
        "build {second} resumed and passed (restarted during '{during}')"
    ))
}

/// After a jobs restart, wait until the api's submissions reach jobs every
/// time for a few seconds. The rollout ends when the new pod is ready, but for
/// a moment after that the api's calls still fail now and then (in CI, one
/// went through and the next submits were refused), so one answer isn't
/// enough. The probe is an empty submission to the workspace example, which
/// jobs refuses without storing anything; only an unreachable jobs is a 502.
fn jobs_takes_submissions(e: &Env) -> Result<()> {
    const STEADY: u32 = 5;
    const WITHIN: Duration = Duration::from_secs(90);
    let session = std::fs::read_to_string(e.prof.dir().join("pedagog/session.json"))
        .map_err(|x| x.to_string())?;
    let token: serde_json::Value = serde_json::from_str(&session).map_err(|x| x.to_string())?;
    let url = format!(
        "http://localhost:{}/api/courses/{}/assignments/{EXAMPLE_ID}/submissions",
        pedagog_e2e::API_PORT,
        e.course
    );
    let client = reqwest::blocking::Client::new();
    let probe = || -> Result<()> {
        let reply = client
            .post(&url)
            .bearer_auth(token["token"].as_str().unwrap_or_default())
            .header("content-type", "multipart/form-data; boundary=probe")
            .body("--probe--\r\n")
            .send()
            .map_err(|x| format!("the api: {x}"))?;
        let status = reply.status();
        let text = reply.text().unwrap_or_default();
        if status == reqwest::StatusCode::BAD_GATEWAY {
            Err(format!("{status}: {}", text.trim()))
        } else {
            Ok(())
        }
    };
    let start = Instant::now();
    let (mut steady, mut last) = (0, String::from("no reply yet"));
    while steady < STEADY {
        if start.elapsed() > WITHIN {
            return Err(format!(
                "jobs didn't take submissions {STEADY} times in a row within {}s of the restart; last: {last}",
                WITHIN.as_secs()
            ));
        }
        match probe() {
            Ok(()) => steady += 1,
            Err(why) => {
                steady = 0;
                last = why;
            }
        }
        if steady < STEADY {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    Ok(())
}

/// Block scalar lines must sit deeper than the `- |` that holds them.
fn indented(script: &str) -> String {
    script.lines().map(|l| format!("          {l}\n")).collect()
}

/// `kubectl apply` a manifest in `namespace`.
fn apply(namespace: &str, manifest: &str) -> Result<()> {
    let mut child = kubectl(&["-n", namespace, "apply", "-f", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    std::io::Write::write_all(child.stdin.as_mut().ok_or("no stdin")?, manifest.as_bytes())
        .map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    require(out.status.success(), || {
        format!("kubectl apply: {}", String::from_utf8_lossy(&out.stderr))
    })
}

/// Run a pod to its end; what its `probe` container printed.
fn pod_says(namespace: &str, name: &str, pod: &str) -> Result<String> {
    let _ = run(&mut kubectl(&[
        "-n",
        namespace,
        "delete",
        "pod",
        name,
        "--ignore-not-found",
    ]));
    apply(namespace, pod)?;
    ok(&mut kubectl(&[
        "-n",
        namespace,
        "wait",
        "--for=jsonpath={.status.phase}=Succeeded",
        &format!("pod/{name}"),
        "--timeout=180s",
    ]))?;
    let logs = ok(&mut kubectl(&[
        "-n", namespace, "logs", name, "-c", "probe",
    ]));
    let _ = run(&mut kubectl(&[
        "-n",
        namespace,
        "delete",
        "pod",
        name,
        "--wait=false",
    ]));
    logs
}

/// A test-run pod: jobs' await-egress init container, then a shell script.
fn probe(name: &str, network: &str, script: &str) -> Result<String> {
    probe_in(name, network, "busybox:1.36", script)
}

/// [`probe`] in another image, its entrypoint replaced by the script.
fn probe_in(name: &str, network: &str, image: &str, script: &str) -> Result<String> {
    let script = indented(script);
    let pod = format!(
        "apiVersion: v1
kind: Pod
metadata:
  name: {name}
  labels: {{ pedagog.io/role: validate, pedagog.io/network: {network} }}
spec:
  restartPolicy: Never
  initContainers:
    - name: await-egress
      image: localhost/pedagog/jobs-init:dev
      imagePullPolicy: IfNotPresent
      args: [await-egress, \"kube-dns.kube-system.svc:9153\", \"30\"]
  containers:
    - name: probe
      image: {image}
      command: [sh, -c]
      args:
        - |
{script}"
    );
    pod_says("pedagog-grading", name, &pod)
}

fn egress_deny(_: &Env) -> Result<String> {
    let out = probe(
        "e2e-netprobe",
        "deny",
        "wget -q -T 5 -O /dev/null http://garage-service.pedagog-data.svc:3900/ 2>&1 | grep -q \"403\" && echo garage-ok
nc -z -w 5 1.1.1.1 80 && echo internet-open || echo internet-blocked",
    )?;
    require(
        out.contains("garage-ok") && out.contains("internet-blocked"),
        || out.clone(),
    )?;
    Ok("egress: Garage reachable, internet blocked".into())
}

fn egress_allow(_: &Env) -> Result<String> {
    let node = ok(&mut kubectl(&[
        "get",
        "nodes",
        "-o",
        "jsonpath={.items[0].status.addresses[?(@.type==\"InternalIP\")].address}",
    ]))?;
    // A TCP connect: busybox wget follows 1.1.1.1's redirect to https and fails there.
    let out = probe(
        "e2e-netprobe-allow",
        "allow",
        &format!(
            "nc -z -w 5 1.1.1.1 80 && echo internet-open || echo internet-blocked
nc -z -w 3 {node} 10250 && echo node-open || echo node-blocked"
        ),
    )?;
    require(
        out.contains("internet-open") && out.contains("node-blocked"),
        || out.clone(),
    )?;
    Ok(format!(
        "egress: internet reachable, node {node} (kubelet) blocked"
    ))
}

// ---- sessions' infrastructure: routes, ForwardAuth, the namespace ----------

const SESSIONS_NS: &str = "pedagog-sessions";
/// Where kind maps session hosts (deploy/kind/cluster.yaml).
const WS_PORT: u16 = 18443;
const WS_HOST: &str = "e2e-ws.ws.localhost";
const WS_OTHER: &str = "nobody.ws.localhost";
const WS_COOKIE: &str = "e2e_ws=let-me-in";
const WS_PAGE: &str = "e2e-ws-page";
const WS_LABEL: &str = "pedagog.io/e2e=ws";

/// A pod serving a page, routed from `WS_HOST` through ForwardAuth. The real
/// endpoint arrives with sessions; until then its CGI stands in, letting in
/// requests that carry `WS_COOKIE` (Traefik passes it the request's headers).
const WS_ROUTE: &str = r#"apiVersion: v1
kind: ConfigMap
metadata:
  name: e2e-ws
  labels: { pedagog.io/e2e: ws }
data:
  index.html: "e2e-ws-page\n"
  auth: |
    #!/bin/sh
    case "$HTTP_COOKIE" in
      *e2e_ws=let-me-in*) printf 'Status: 200\r\n\r\n' ;;
      *) printf 'Status: 401\r\nContent-Type: text/plain\r\n\r\ndenied\n' ;;
    esac
---
apiVersion: v1
kind: Pod
metadata:
  name: e2e-ws
  labels: { pedagog.io/e2e: ws, app: e2e-ws }
spec:
  automountServiceAccountToken: false
  securityContext:
    runAsNonRoot: true
    runAsUser: 65534
    seccompProfile: { type: RuntimeDefault }
  containers:
    - name: httpd
      image: busybox:1.36
      command: [httpd, -f, -p, "8080", -h, /srv]
      ports: [{ name: http, containerPort: 8080 }]
      readinessProbe:
        httpGet: { path: /, port: http }
        periodSeconds: 2
      securityContext:
        allowPrivilegeEscalation: false
        capabilities: { drop: [ALL] }
      volumeMounts: [{ name: site, mountPath: /srv }]
  volumes:
    - name: site
      configMap:
        name: e2e-ws
        items:
          - { key: index.html, path: index.html }
          - { key: auth, path: cgi-bin/auth, mode: 0555 }
---
apiVersion: v1
kind: Service
metadata:
  name: e2e-ws
  labels: { pedagog.io/e2e: ws }
spec:
  selector: { app: e2e-ws }
  ports: [{ port: 80, targetPort: http }]
---
apiVersion: traefik.io/v1alpha1
kind: Middleware
metadata:
  name: e2e-ws-auth
  labels: { pedagog.io/e2e: ws }
spec:
  forwardAuth:
    address: http://e2e-ws.pedagog-sessions.svc/cgi-bin/auth
---
apiVersion: traefik.io/v1alpha1
kind: IngressRoute
metadata:
  name: e2e-ws
  labels: { pedagog.io/e2e: ws }
spec:
  entryPoints: [websecure]
  routes:
    - kind: Rule
      match: Host(`e2e-ws.ws.localhost`)
      middlewares: [{ name: e2e-ws-auth }]
      services: [{ name: e2e-ws, port: 80 }]
  tls:
    secretName: ws-tls
"#;

/// What a session check made in the namespace, deleted when dropped.
struct WsMade;

impl WsMade {
    fn delete(wait: bool) {
        let _ = run(&mut kubectl(&[
            "-n",
            SESSIONS_NS,
            "delete",
            "pods,services,configmaps,middlewares.traefik.io,ingressroutes.traefik.io",
            "-l",
            WS_LABEL,
            "--ignore-not-found",
            &format!("--wait={wait}"),
        ]));
    }
}

impl Drop for WsMade {
    fn drop(&mut self) {
        Self::delete(false);
    }
}

/// The routed pod, ready.
fn ws_up() -> Result<WsMade> {
    WsMade::delete(true);
    let made = WsMade;
    apply(SESSIONS_NS, WS_ROUTE)?;
    ok(&mut kubectl(&[
        "-n",
        SESSIONS_NS,
        "wait",
        "--for=condition=Ready",
        "pod/e2e-ws",
        "--timeout=120s",
    ]))?;
    Ok(made)
}

/// A busybox pod that runs `script` once, fit for Pod Security "restricted".
fn script_pod(name: &str, script: &str) -> String {
    format!(
        "apiVersion: v1
kind: Pod
metadata:
  name: {name}
  labels: {{ pedagog.io/e2e: ws }}
spec:
  restartPolicy: Never
  automountServiceAccountToken: false
  securityContext:
    runAsNonRoot: true
    runAsUser: 65534
    seccompProfile: {{ type: RuntimeDefault }}
  containers:
    - name: probe
      image: busybox:1.36
      securityContext:
        allowPrivilegeEscalation: false
        capabilities: {{ drop: [ALL] }}
      command: [sh, -c]
      args:
        - |
{}",
        indented(script)
    )
}

/// A client for session hosts on kind: they resolve to the port mapping, and
/// only the CA in `ws-tls`'s ca.crt (kind's local CA) is trusted.
fn ws_client() -> Result<reqwest::blocking::Client> {
    ws_client_for(&[WS_HOST, WS_OTHER])
}

/// [`ws_client`] for `hosts`; it doesn't follow redirects.
fn ws_client_for(hosts: &[&str]) -> Result<reqwest::blocking::Client> {
    ok(&mut kubectl(&[
        "-n",
        SESSIONS_NS,
        "wait",
        "--for=condition=Ready",
        "certificate/ws-tls",
        "--timeout=120s",
    ]))?;
    let ca = ok(&mut kubectl(&[
        "-n",
        SESSIONS_NS,
        "get",
        "secret",
        "ws-tls",
        "-o",
        r#"go-template={{index .data "ca.crt" | base64decode}}"#,
    ]))?;
    let ca = reqwest::Certificate::from_pem(ca.as_bytes()).map_err(|e| format!("ca.crt: {e}"))?;
    let local = std::net::SocketAddr::from(([127, 0, 0, 1], WS_PORT));
    hosts
        .iter()
        .fold(reqwest::blocking::Client::builder(), |b, host| {
            b.resolve(host, local)
        })
        .tls_certs_only([ca])
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())
}

/// `https://host:WS_PORT/`, with `cookie`: the status and body.
fn ws_get(
    client: &reqwest::blocking::Client,
    host: &str,
    cookie: Option<&str>,
) -> Result<(u16, String)> {
    let mut request = client.get(format!("https://{host}:{WS_PORT}/"));
    if let Some(cookie) = cookie {
        request = request.header("Cookie", cookie);
    }
    let response = request.send().map_err(|e| {
        let mut why = e.to_string();
        let mut source = std::error::Error::source(&e);
        while let Some(s) = source {
            why.push_str(&format!(": {s}"));
            source = s.source();
        }
        why
    })?;
    let status = response.status().as_u16();
    Ok((status, response.text().unwrap_or_default()))
}

/// Wait for Traefik to route `WS_HOST` to the pod for a request with the cookie.
fn ws_routed(client: &reqwest::blocking::Client) -> Result<()> {
    let mut last = String::new();
    let routed = wait_for(Duration::from_secs(60), || {
        match ws_get(client, WS_HOST, Some(WS_COOKIE)) {
            Ok((200, body)) if body.contains(WS_PAGE) => true,
            other => {
                last = format!("{other:?}");
                false
            }
        }
    });
    require(routed, || {
        format!(
            "https://{WS_HOST}:{WS_PORT}/ with the cookie never reached the pod: {last} \
             (a cluster made before the sessions entry point needs `cargo xtask kind-up`)"
        )
    })
}

fn session_route(_: &Env) -> Result<String> {
    let client = ws_client()?;
    let _made = ws_up()?;
    ws_routed(&client)?;
    for (cookie, what) in [
        (None, "no cookie"),
        (Some("e2e_ws=guess"), "a wrong cookie"),
    ] {
        let (status, body) = ws_get(&client, WS_HOST, cookie)?;
        require(status == 401 && !body.contains(WS_PAGE), || {
            format!("{what}: {status} {body}")
        })?;
    }
    // A host with no route of its own reaches the catch-all (session-hosts):
    // the api's ForwardAuth, which knows no such workspace.
    let (status, body) = ws_get(&client, WS_OTHER, Some(WS_COOKIE))?;
    require(status == 401 && !body.contains(WS_PAGE), || {
        format!("{WS_OTHER}: {status} {body}")
    })?;
    Ok(format!(
        "{WS_HOST}:{WS_PORT} over TLS from the cluster's CA: the pod with the cookie, \
         401 without it or with a wrong one (ForwardAuth); 401 for {WS_OTHER} (the \
         catch-all route's ForwardAuth)"
    ))
}

/// `method` `/api{path}` as `who`, with `body`: the status and the reply.
fn api(
    who: &Persona,
    method: reqwest::Method,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<(u16, serde_json::Value)> {
    let session = std::fs::read_to_string(who.dir().join("pedagog/session.json"))
        .map_err(|x| x.to_string())?;
    let token: serde_json::Value = serde_json::from_str(&session).map_err(|x| x.to_string())?;
    let mut request = reqwest::blocking::Client::new()
        .request(
            method,
            format!("http://localhost:{}/api{path}", pedagog_e2e::API_PORT),
        )
        .bearer_auth(token["token"].as_str().unwrap_or_default());
    if let Some(body) = body {
        request = request
            .header("Content-Type", "application/json")
            .body(body.to_string());
    }
    let response = request.send().map_err(|x| x.to_string())?;
    let status = response.status().as_u16();
    let text = response.text().unwrap_or_default();
    Ok((
        status,
        serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text)),
    ))
}

fn rfc3339(v: &serde_json::Value) -> Result<time::OffsetDateTime> {
    let text = v.as_str().ok_or_else(|| format!("not a time: {v}"))?;
    time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339)
        .map_err(|x| format!("{text}: {x}"))
}

/// A port-forward to a session pod's daemon (its localhost API), stopped
/// when dropped.
struct DaemonForward(std::process::Child, String);

impl Drop for DaemonForward {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl DaemonForward {
    fn open(session: i64) -> Result<Self> {
        const LOCAL: u16 = 17417;
        for _ in 0..10 {
            let child = kubectl(&[
                "-n",
                SESSIONS_NS,
                "port-forward",
                &format!("pod/ws-{session}"),
                &format!("{LOCAL}:7417"),
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|x| format!("kubectl port-forward: {x}"))?;
            let forward = DaemonForward(child, format!("http://localhost:{LOCAL}"));
            if wait_for(Duration::from_secs(5), || answers(LOCAL)) {
                return Ok(forward);
            }
        }
        Err(format!("the daemon of ws-{session} never answered"))
    }

    /// `GET /v1/state` on the daemon.
    fn state(&self) -> Result<serde_json::Value> {
        let text = reqwest::blocking::get(format!("{}/v1/state", self.1))
            .and_then(|r| r.text())
            .map_err(|x| x.to_string())?;
        serde_json::from_str(&text).map_err(|x| format!("{x}: {text}"))
    }

    /// Wait (up to `secs`) for the daemon's state to satisfy `want`: the last
    /// state seen, and whether it did.
    fn until(
        &self,
        secs: u64,
        want: impl Fn(&serde_json::Value) -> bool,
    ) -> (serde_json::Value, bool) {
        let mut seen = serde_json::Value::Null;
        let done = wait_for(Duration::from_secs(secs), || match self.state() {
            Ok(s) => {
                seen = s;
                want(&seen)
            }
            Err(x) => {
                seen = serde_json::Value::String(x);
                false
            }
        });
        (seen, done)
    }
}

/// Follow `response`'s redirects as a browser would, sending `cookie`: where
/// it lands and the status there.
fn follow(
    client: &reqwest::blocking::Client,
    mut response: reqwest::blocking::Response,
    cookie: &str,
) -> Result<(String, u16)> {
    for _ in 0..10 {
        if !response.status().is_redirection() {
            return Ok((response.url().to_string(), response.status().as_u16()));
        }
        let location = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| {
                format!(
                    "{} from {} without a Location",
                    response.status(),
                    response.url()
                )
            })?;
        let next = response
            .url()
            .join(location)
            .map_err(|x| format!("Location {location:?}: {x}"))?;
        response = client
            .get(next.clone())
            .header("Cookie", cookie)
            .send()
            .map_err(|x| format!("{next} (Location {location:?}): {x}"))?;
    }
    Err(format!(
        "too many redirects, the last to {}",
        response.url()
    ))
}

/// The daemon's end is `at` (its text may differ from the api's).
fn daemon_ends(state: &serde_json::Value, at: time::OffsetDateTime) -> bool {
    rfc3339(&state["clock"]["ends_at"]).is_ok_and(|e| e == at)
}

/// A student's workspace session: started → ready, its clock running from
/// then; its daemon follows it on the api; a one-time link opens it
/// (ForwardAuth's cookie); a grader adds a minute, which the daemon hears;
/// at its end the controller stops its pod, and with its route gone a page
/// load of its host is sent to the assignment's page (the catch-all route).
fn session_runs_out(e: &Env) -> Result<String> {
    let me = student("session");
    let (set, text) = e.prof.says(&[
        "policy",
        "set",
        EXAMPLE_ID,
        "-c",
        &e.course,
        "--for",
        &me.email,
        "--due",
        &at(2),
        "--time-limit",
        "1m",
    ])?;
    require(set, || format!("their own policy: {text}"))?;
    let base = format!("/courses/{}/assignments/{EXAMPLE_ID}/sessions", e.course);
    let (status, started) = api(
        &me,
        reqwest::Method::POST,
        &base,
        Some(serde_json::json!({})),
    )?;
    require(status == 201, || format!("start: {status} {started}"))?;
    let id = started["id"].as_i64().ok_or(format!("start: {started}"))?;
    let host = started["host"].as_str().unwrap_or_default().to_owned();
    let mut mine = serde_json::Value::Null;
    let ready = wait_for(Duration::from_secs(300), || {
        match api(&me, reqwest::Method::GET, &format!("{base}/mine"), None) {
            Ok((_, now)) => {
                mine = now;
                mine["session"]["session"] == "ready"
            }
            Err(_) => false,
        }
    });
    require(ready, || format!("never ready: {mine}"))?;
    let ends = rfc3339(&mine["session"]["ends_at"])?;
    let left = ends - time::OffsetDateTime::now_utc();
    require(
        left > time::Duration::ZERO && left <= time::Duration::minutes(1),
        || format!("a 1m limit from ready ends in {left}: {mine}"),
    )?;
    // The daemon beside code-server connects with its token and mirrors the
    // server's end.
    let daemon = DaemonForward::open(id)?;
    let (said, mirrored) = daemon.until(20, |s| {
        s["connected"] == true && s["session"]["id"] == id && daemon_ends(s, ends)
    });
    require(mirrored, || {
        format!("the daemon never showed the server's end {ends}: {said}")
    })?;

    let client = ws_client_for(&[&host, WS_OTHER])?;
    let (status, link) = api(
        &me,
        reqwest::Method::POST,
        &format!("/courses/{}/sessions/{id}/open", e.course),
        Some(serde_json::json!({})),
    )?;
    require(status == 200, || format!("open: {status} {link}"))?;
    let url = link["url"].as_str().unwrap_or_default();
    let opened = client.get(url).send().map_err(|x| x.to_string())?;
    let cookie = opened
        .headers()
        .get("set-cookie")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .unwrap_or_default()
        .to_owned();
    require(
        opened.status().as_u16() == 302 && cookie.starts_with("pedagog_ws="),
        || format!("the link {url}: {} {cookie:?}", opened.status()),
    )?;
    let origin = format!("https://{host}:{WS_PORT}");
    let (landed, status) = follow(&client, opened, &cookie)?;
    require(
        landed.starts_with(&format!("{origin}/")) && status == 200,
        || format!("the link {url}, followed as a browser would: {status} at {landed}"),
    )?;
    let healthz = |cookie: Option<&str>| -> Result<u16> {
        let mut request = client.get(format!("https://{host}:{WS_PORT}/healthz"));
        if let Some(cookie) = cookie {
            request = request.header("Cookie", cookie);
        }
        Ok(request.send().map_err(|x| x.to_string())?.status().as_u16())
    };
    let (with, without) = (healthz(Some(&cookie))?, healthz(None)?);
    require(with == 200 && without == 401, || {
        format!("code-server's /healthz: {with} with the cookie, {without} without")
    })?;
    // ForwardAuth answers on the api's internal port only: the api's public
    // port (where its Ingress routes; here, the port-forward) refuses it, even
    // with the live cookie and forged forwarded headers.
    let public = reqwest::blocking::Client::new()
        .get(format!(
            "http://localhost:{}/internal/forward-auth",
            pedagog_e2e::API_PORT
        ))
        .header("X-Forwarded-Host", format!("{host}:{WS_PORT}"))
        .header("X-Forwarded-Uri", "/healthz")
        .header("Cookie", &cookie)
        .send()
        .map_err(|x| x.to_string())?
        .status()
        .as_u16();
    require(public == 404, || {
        format!("/internal/forward-auth through the api's public port: {public}, not 404")
    })?;

    let (status, changed) = api(
        &e.ta,
        reqwest::Method::POST,
        &format!("/courses/{}/sessions/{id}/time", e.course),
        Some(serde_json::json!({"add_minutes": 1, "note": "e2e"})),
    )?;
    require(status == 200, || format!("+1 minute: {status} {changed}"))?;
    let later = rfc3339(&changed["session"]["ends_at"])?;
    require(later - ends == time::Duration::minutes(1), || {
        format!("+1 minute moved the end from {ends} to {later}")
    })?;
    let (said, heard) = daemon.until(15, |s| {
        daemon_ends(s, later)
            && s["notices"]
                .as_array()
                .is_some_and(|n| n.iter().any(|n| n["what"] == "time_added"))
    });
    require(heard, || {
        format!("the daemon never heard of the new end {later}: {said}")
    })?;
    drop(daemon);

    let label = format!("pedagog.io/session={id}");
    let gone = wait_for(Duration::from_secs(240), || {
        ok(&mut kubectl(&[
            "-n",
            SESSIONS_NS,
            "get",
            "pods",
            "-l",
            &label,
            "-o",
            "name",
        ]))
        .is_ok_and(|pods| pods.trim().is_empty())
    });
    let (_, after) = api(&me, reqwest::Method::GET, &format!("{base}/mine"), None)?;
    require(
        gone && after["session"]["state"] == "ended" && after["session"]["ended_how"] == "time",
        || format!("after its end: pod gone {gone}, {after}"),
    )?;
    let routed = wait_for(Duration::from_secs(60), || {
        ok(&mut kubectl(&[
            "-n",
            SESSIONS_NS,
            "get",
            "ingressroutes.traefik.io",
            "-l",
            &label,
            "-o",
            "name",
        ]))
        .is_ok_and(|routes| routes.trim().is_empty())
    });
    require(routed, || {
        "the ended session's route was never deleted".into()
    })?;
    // With its route gone, the catch-all route still serves the host over
    // TLS and asks ForwardAuth: a page load goes to the assignment's page.
    let load = |host: &str, dest: &str| -> Result<(u16, String)> {
        let response = client
            .get(format!("https://{host}:{WS_PORT}/"))
            .header("Cookie", &cookie)
            .header("Sec-Fetch-Dest", dest)
            .send()
            .map_err(|x| format!("{host} ({dest}): {x}"))?;
        let location = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        Ok((response.status().as_u16(), location))
    };
    let page = format!(
        "http://localhost:{}/courses/{}/assignments/{EXAMPLE_ID}",
        pedagog_e2e::API_PORT,
        e.course
    );
    let reloaded = load(&host, "document")?;
    require(reloaded == (302, page.clone()), || {
        format!("a page load of the ended {host}: {reloaded:?}, not 302 to {page}")
    })?;
    let fetched = load(&host, "empty")?;
    require(fetched.0 == 401, || {
        format!("a fetch from the ended {host}: {fetched:?}, not 401")
    })?;
    let other = load(WS_OTHER, "document")?;
    require(other.0 == 401, || {
        format!("a page load of {WS_OTHER}: {other:?}, not 401")
    })?;
    Ok(format!(
        "{host}: ready with a 1m clock, its daemon connected with the server's end, \
         opened by its link (302 + cookie, then 200), ForwardAuth refused on the api's \
         public port, +1 minute from the grader (the daemon heard), its pod stopped at the \
         end; with its pod and route gone, over TLS from the cluster's CA, a page load 302 \
         to {page}, a fetch 401, and {WS_OTHER} 401"
    ))
}

/// Start `me`'s workspace at `base` and wait (up to 5 minutes) for it to be
/// ready: the session's id and what `…/mine` said.
fn start_ready(me: &Persona, base: &str) -> Result<(i64, serde_json::Value)> {
    let (status, started) = api(me, reqwest::Method::POST, base, Some(serde_json::json!({})))?;
    require(status == 200 || status == 201, || {
        format!("start: {status} {started}")
    })?;
    let id = started["id"].as_i64().ok_or(format!("start: {started}"))?;
    let mut mine = serde_json::Value::Null;
    let ready = wait_for(Duration::from_secs(300), || {
        match api(me, reqwest::Method::GET, &format!("{base}/mine"), None) {
            Ok((_, now)) => {
                mine = now;
                mine["session"]["id"] == id && mine["session"]["session"] == "ready"
            }
            Err(_) => false,
        }
    });
    require(ready, || format!("session {id} never ready: {mine}"))?;
    Ok((id, mine))
}

/// `sh -c script` in session `id`'s workspace container, as the student.
fn in_workspace(id: i64, script: &str) -> Result<String> {
    ok(&mut kubectl(&[
        "-n",
        SESSIONS_NS,
        "exec",
        &format!("ws-{id}"),
        "-c",
        "workspace",
        "--",
        "sh",
        "-c",
        script,
    ]))
}

/// A session pod and its volume lost mid-session: the daemon had
/// checkpointed the workspace, so the next start refills it from there;
/// `~/history` is read-only to the student; ending the attempt stores its
/// final copy.
fn session_refills_from_checkpoint(e: &Env) -> Result<String> {
    const FILE: &str = "/home/student/workspace/e2e-refill.txt";
    let me = student("refill");
    let (set, text) = e.prof.says(&[
        "policy",
        "set",
        EXAMPLE_ID,
        "-c",
        &e.course,
        "--for",
        &me.email,
        "--due",
        &at(2),
        "--time-limit",
        "30m",
    ])?;
    require(set, || format!("their own policy: {text}"))?;
    let base = format!("/courses/{}/assignments/{EXAMPLE_ID}/sessions", e.course);
    let (id, _) = start_ready(&me, &base)?;
    let attempt = ok(&mut kubectl(&[
        "-n",
        SESSIONS_NS,
        "get",
        "pod",
        &format!("ws-{id}"),
        "-o",
        r"jsonpath={.metadata.labels.pedagog\.io/attempt}",
    ]))?;
    require(!attempt.trim().is_empty(), || {
        format!("ws-{id} has no attempt label")
    })?;
    let volume = volume_of(id)?;

    let history = in_workspace(
        id,
        "ls -A /home/student/history; \
         if touch /home/student/history/x 2>/dev/null; then echo writable; else echo read-only; fi",
    )?;
    require(history.trim_end().ends_with("read-only"), || {
        format!("~/history for the student: {history}")
    })?;
    in_workspace(id, &format!("printf e2e-refill > {FILE}"))?;
    let written = time::OffsetDateTime::now_utc() - time::Duration::seconds(1);
    let daemon = DaemonForward::open(id)?;
    // Every 2 minutes if anything changed.
    let (said, saved) = daemon.until(200, |s| {
        rfc3339(&s["files"]["checkpoint"]["at"]).is_ok_and(|at| at >= written)
    });
    require(saved, || {
        format!("no checkpoint after the file was written at {written}: {said}")
    })?;
    drop(daemon);

    // The volume goes with the pod: its delete waits until the pod's gone.
    ok(&mut kubectl(&[
        "-n",
        SESSIONS_NS,
        "delete",
        "pvc",
        &volume,
        "--wait=false",
    ]))?;
    ok(&mut kubectl(&[
        "-n",
        SESSIONS_NS,
        "delete",
        "pod",
        &format!("ws-{id}"),
        "--timeout=120s",
    ]))?;
    let lost = wait_for(Duration::from_secs(120), || {
        let pvc = kubectl(&["-n", SESSIONS_NS, "get", "pvc", &volume, "-o", "name"])
            .output()
            .is_ok_and(|o| !o.status.success());
        let stopped = api(&me, reqwest::Method::GET, &format!("{base}/mine"), None)
            .is_ok_and(|(_, m)| m["session"]["session"] == "stopped");
        pvc && stopped
    });
    require(lost, || format!("{volume} or session {id} never went"))?;

    let (again, _) = start_ready(&me, &base)?;
    require(again != id, || format!("the same session {id} again"))?;
    let refilled = in_workspace(again, &format!("cat {FILE}"))?;
    require(refilled == "e2e-refill", || {
        format!("{FILE} after the refill: {refilled:?}")
    })?;

    let (status, ended) = api(
        &me,
        reqwest::Method::POST,
        &format!("/courses/{}/sessions/{again}/end", e.course),
        Some(serde_json::json!({})),
    )?;
    require(status == 200, || format!("end: {status} {ended}"))?;
    let query = format!(
        "SELECT count(*) FROM workspace_snapshots WHERE attempt_id = {} AND kind = 'final'",
        attempt.trim()
    );
    let mut finals = String::new();
    let taken = wait_for(Duration::from_secs(120), || {
        finals = sql(&query).unwrap_or_default();
        finals == "1"
    });
    require(taken, || {
        format!("the final copy: {finals:?} of attempt {attempt}")
    })?;
    Ok(format!(
        "session {id} checkpointed {FILE}; with its pod and {volume} deleted, session {again} \
         refilled it from the checkpoint; ~/history read-only ({}); the end stored one final copy",
        history.lines().count().saturating_sub(1)
    ))
}

/// The attempt volume session `id`'s pod mounts.
fn volume_of(id: i64) -> Result<String> {
    let volume = ok(&mut kubectl(&[
        "-n",
        SESSIONS_NS,
        "get",
        "pod",
        &format!("ws-{id}"),
        "-o",
        "jsonpath={.spec.volumes[*].persistentVolumeClaim.claimName}",
    ]))?;
    let volume = volume.trim().to_owned();
    require(!volume.is_empty(), || format!("ws-{id} mounts no volume"))?;
    Ok(volume)
}

/// A database reset or restore hands an attempt id out again (#261): the
/// new attempt gets a volume of its own, not the old one's files. Simulated
/// by deleting a stopped attempt's row and rewinding the id sequence to it;
/// alone, so no other check takes the id meanwhile.
fn reused_attempt_id_gets_a_new_volume(e: &Env) -> Result<String> {
    const FILE: &str = "/home/student/workspace/e2e-reused-id.txt";
    let base = format!("/courses/{}/assignments/{EXAMPLE_ID}/sessions", e.course);
    let started = |name: &str| -> Result<(Persona, i64, String, String)> {
        let me = student(name);
        let (set, text) = e.prof.says(&[
            "policy",
            "set",
            EXAMPLE_ID,
            "-c",
            &e.course,
            "--for",
            &me.email,
            "--due",
            &at(2),
            "--time-limit",
            "30m",
        ])?;
        require(set, || format!("{name}'s own policy: {text}"))?;
        let (id, _) = start_ready(&me, &base)?;
        let attempt = ok(&mut kubectl(&[
            "-n",
            SESSIONS_NS,
            "get",
            "pod",
            &format!("ws-{id}"),
            "-o",
            r"jsonpath={.metadata.labels.pedagog\.io/attempt}",
        ]))?;
        let volume = volume_of(id)?;
        Ok((me, id, attempt.trim().to_owned(), volume))
    };

    let (first, id, attempt, volume) = started("reused-id-a")?;
    in_workspace(id, &format!("printf e2e-reused-id > {FILE}"))?;
    ok(&mut kubectl(&[
        "-n",
        SESSIONS_NS,
        "delete",
        "pod",
        &format!("ws-{id}"),
        "--timeout=120s",
    ]))?;
    let stopped = wait_for(Duration::from_secs(120), || {
        api(&first, reqwest::Method::GET, &format!("{base}/mine"), None)
            .is_ok_and(|(_, m)| m["session"]["session"] == "stopped")
    });
    require(stopped, || format!("session {id} never stopped"))?;
    sql(&format!(
        "DELETE FROM attempts WHERE id = {attempt}; \
         SELECT setval('attempts_id_seq', {attempt}, false);"
    ))?;

    let (_, again, reused, other) = started("reused-id-b")?;
    // The old volume has no attempt now: it's only clutter.
    let _ = ok(&mut kubectl(&[
        "-n",
        SESSIONS_NS,
        "delete",
        "pvc",
        &volume,
        "--wait=false",
    ]));
    require(reused == attempt, || {
        format!("attempt {reused}, not the rewound {attempt}: the check didn't reuse an id")
    })?;
    require(other != volume, || {
        format!("attempt {attempt} got {volume} again")
    })?;
    let seen = in_workspace(
        again,
        &format!("if [ -e {FILE} ]; then echo found; else echo absent; fi"),
    )?;
    require(seen.trim() == "absent", || {
        format!("the new attempt {attempt} sees the old one's {FILE}: {seen:?}")
    })?;
    Ok(format!(
        "attempt id {attempt} was handed out again; the new attempt mounted {other}, not {volume}, \
         and didn't see the old attempt's file"
    ))
}

/// A submit from the workspace, through its daemon (`POST /v1/submit`, what
/// `pedagog submit` calls): `submission_dir` without its rebuildable
/// folders (the daemon leaves them out; jobs drops any that come) becomes a submission graded like an upload, against the
/// attempt's build, with a `submit` copy of the whole workspace beside it.
fn session_submits_and_grades(e: &Env) -> Result<String> {
    const WS: &str = "/home/student/workspace";
    let me = student("submitter");
    let (set, text) = e.prof.says(&[
        "policy",
        "set",
        EXAMPLE_ID,
        "-c",
        &e.course,
        "--for",
        &me.email,
        "--due",
        &at(2),
        "--time-limit",
        "30m",
    ])?;
    require(set, || format!("their own policy: {text}"))?;
    let base = format!("/courses/{}/assignments/{EXAMPLE_ID}/sessions", e.course);
    let (id, _) = start_ready(&me, &base)?;
    ok(&mut kubectl(&[
        "-n",
        SESSIONS_NS,
        "cp",
        "-c",
        "workspace",
        &path(&format!("{EXAMPLE}/solution/linked_list.py")),
        &format!("ws-{id}:{WS}/linked_list.py"),
    ]))?;
    in_workspace(
        id,
        &format!(
            "mkdir -p {WS}/__pycache__ {WS}/.venv/bin && \
             printf pyc > {WS}/__pycache__/linked_list.cpython-312.pyc && \
             printf venv > {WS}/.venv/bin/python"
        ),
    )?;

    let daemon = DaemonForward::open(id)?;
    let r = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|x| x.to_string())?
        .post(format!("{}/v1/submit", daemon.1))
        .send()
        .map_err(|x| x.to_string())?;
    let status = r.status().as_u16();
    let text = r.text().map_err(|x| x.to_string())?;
    drop(daemon);
    let done: serde_json::Value =
        serde_json::from_str(&text).map_err(|x| format!("{x}: {status} {text}"))?;
    require(status == 201, || format!("submit: {status} {text}"))?;
    let files = done["files"].as_array().cloned().unwrap_or_default();
    require(
        files.iter().any(|f| f == "linked_list.py")
            && !files.iter().any(|f| {
                f.as_str()
                    .is_some_and(|f| f.contains("__pycache__") || f.contains(".venv"))
            })
            && done["snapshot"]["kind"] == "submit",
        || format!("the receipt: {text}"),
    )?;
    let submission = done["submission_id"]
        .as_i64()
        .ok_or_else(|| format!("no submission_id: {text}"))?;

    let mut run = String::new();
    let graded = wait_for(Duration::from_secs(300), || {
        run = sql(&format!(
            "SELECT g.status || ' ' || coalesce(g.score = g.total, false)
                    || ' ' || (g.build_id = a.build_id) || ' ' || s.source
                    || ' ' || s.counts_as_attempt
               FROM grading_runs g JOIN submissions s ON s.id = g.submission_id
               JOIN attempts a ON a.id = s.attempt_id
              WHERE g.submission_id = {submission} AND g.reason = 'submission'"
        ))
        .unwrap_or_default();
        run.starts_with("graded") || run.starts_with("error")
    });
    require(graded && run == "graded true true workspace false", || {
        format!(
            "submission {submission}'s run (status, full marks, the attempt's build, source, counts_as_attempt): {run:?}"
        )
    })?;
    let copy = sql(&format!(
        "SELECT kind FROM workspace_snapshots WHERE submission_id = {submission}"
    ))?;
    require(copy == "submit", || {
        format!("submission {submission}'s copy: {copy:?}")
    })?;
    Ok(format!(
        "session {id} submitted {} file(s) through its daemon (__pycache__ and .venv left \
         out); submission {submission} graded full marks against the attempt's build, with a \
         submit copy",
        files.len()
    ))
}

/// The `pedagog` command in a workspace's terminal: `pedagog submit
/// --watch` submits through the daemon and follows grading to the results;
/// `pedagog attempts` lists the submission; `pedagog end --yes` ends the
/// attempt as the student.
fn session_command_submits_and_watches(e: &Env) -> Result<String> {
    const WS: &str = "/home/student/workspace";
    // By name, as a student types it: the workspace links it into /usr/local/bin.
    const PEDAGOG: &str = "pedagog";
    let me = student("commander");
    let (set, text) = e.prof.says(&[
        "policy",
        "set",
        EXAMPLE_ID,
        "-c",
        &e.course,
        "--for",
        &me.email,
        "--due",
        &at(2),
        "--time-limit",
        "30m",
    ])?;
    require(set, || format!("their own policy: {text}"))?;
    let base = format!("/courses/{}/assignments/{EXAMPLE_ID}/sessions", e.course);
    let (id, _) = start_ready(&me, &base)?;
    ok(&mut kubectl(&[
        "-n",
        SESSIONS_NS,
        "cp",
        "-c",
        "workspace",
        &path(&format!("{EXAMPLE}/solution/linked_list.py")),
        &format!("ws-{id}:{WS}/linked_list.py"),
    ]))?;

    let said = in_workspace(id, &format!("cd {WS} && {PEDAGOG} submit --watch 2>&1"))?;
    let submission = first_number_after(&said, "as submission")
        .and_then(|n| n.parse::<i64>().ok())
        .ok_or_else(|| format!("pedagog submit --watch said: {said}"))?;
    require(
        said.contains("  linked_list.py\n")
            && said.contains("Following its grading")
            && said.contains(&format!("Submission {submission} · "))
            && said.lines().any(|l| {
                l.strip_prefix("Score: ")
                    .and_then(|s| s.split_once(" / "))
                    .is_some_and(|(got, of)| got == of.split(' ').next().unwrap_or(""))
            }),
        || format!("pedagog submit --watch, full marks: {said}"),
    )?;
    let listed = in_workspace(id, &format!("{PEDAGOG} attempts 2>&1"))?;
    require(
        listed.contains("Attempt 1 (this one)") && listed.contains(&format!("#{submission}")),
        || format!("pedagog attempts: {listed}"),
    )?;
    let ended = in_workspace(id, &format!("{PEDAGOG} end --yes 2>&1"))?;
    require(ended.contains("Your session has ended."), || {
        format!("pedagog end --yes: {ended}")
    })?;
    let how = sql(&format!(
        "SELECT a.state || ' ' || a.ended_how FROM attempts a
           JOIN workspace_sessions w ON w.attempt_id = a.id WHERE w.id = {id}"
    ))?;
    require(how == "ended student", || {
        format!("session {id}'s attempt after pedagog end: {how:?}")
    })?;
    Ok(format!(
        "pedagog submit --watch in session {id}'s workspace: submission {submission} \
         followed to full marks; pedagog attempts listed it; pedagog end --yes ended the \
         attempt as the student"
    ))
}

/// A session with no tab stops for idle, and its daemon sends one last
/// checkpoint (with what the student wrote) before the pod goes. Its
/// heartbeat is set 11 minutes back, which is what the controller's idle
/// stop reads, rather than waiting the 10 minutes.
fn session_idle_checkpoints(e: &Env) -> Result<String> {
    let me = student("idle");
    let (set, text) = e.prof.says(&[
        "policy",
        "set",
        EXAMPLE_ID,
        "-c",
        &e.course,
        "--for",
        &me.email,
        "--due",
        &at(2),
        "--time-limit",
        "30m",
    ])?;
    require(set, || format!("their own policy: {text}"))?;
    let base = format!("/courses/{}/assignments/{EXAMPLE_ID}/sessions", e.course);
    let (id, _) = start_ready(&me, &base)?;
    // An odd size, so the checkpoint's bytes can only add up with it.
    in_workspace(
        id,
        "head -c 70001 /dev/zero | tr '\\0' 'i' > /home/student/workspace/e2e-idle.txt",
    )?;
    let there = in_workspace(
        id,
        "cd /home/student/workspace && find . -type f | wc -l && find . -type f -exec cat {} + | wc -c",
    )?;
    let there: Vec<i64> = there
        .split_whitespace()
        .filter_map(|n| n.parse().ok())
        .collect();
    require(there.len() == 2, || {
        format!("the workspace's files: {there:?}")
    })?;

    let mut mine = serde_json::Value::Null;
    let idle = wait_for(Duration::from_secs(60), || {
        // Again each time: a heartbeat the daemon passes on moves it forward.
        let _ = sql(&format!(
            "UPDATE workspace_sessions SET last_heartbeat = now() - interval '11 minutes' \
             WHERE id = {id} AND stopped_at IS NULL"
        ));
        match api(&me, reqwest::Method::GET, &format!("{base}/mine"), None) {
            Ok((_, now)) => {
                mine = now;
                mine["session"]["session"] == "stopped"
            }
            Err(_) => false,
        }
    });
    require(idle && mine["session"]["stop_reason"] == "idle", || {
        format!("never stopped for idle: {mine}")
    })?;

    let query = format!(
        "SELECT w.files, w.bytes FROM workspace_snapshots w \
           JOIN workspace_sessions s ON s.attempt_id = w.attempt_id \
          WHERE s.id = {id} AND w.kind = 'checkpoint' AND w.deleted_at IS NULL \
            AND w.created_at >= s.stopped_at"
    );
    let mut saved = String::new();
    let label = format!("pedagog.io/session={id}");
    let mut pods = String::new();
    let done = wait_for(Duration::from_secs(75), || {
        saved = sql(&query).unwrap_or_default();
        pods = ok(&mut kubectl(&[
            "-n",
            SESSIONS_NS,
            "get",
            "pods",
            "-l",
            &label,
            "-o",
            "name",
        ]))
        .unwrap_or_else(|x| x);
        !saved.is_empty() && pods.trim().is_empty()
    });
    let want = format!("{}|{}", there[0], there[1]);
    require(done && saved == want, || {
        format!(
            "after the idle stop: checkpoint {saved:?} (want files|bytes {want}), pods {pods:?}"
        )
    })?;
    Ok(format!(
        "session {id} stopped for idle; its last checkpoint ({} files, {} bytes, with \
         e2e-idle.txt) came after the stop, then its pod went",
        there[0], there[1]
    ))
}

/// Every terminal's shell, as the workspace's policy.json has it: named bash,
/// so VS Code adds its shell integration.
const TERMINAL: &str = "/usr/local/lib/pedagog-terminal/bash";

/// A terminal in session `id`'s workspace, as code-server opens one:
/// `pedagog-terminal ARGS`, typed `input`. Wait for it with [`closed`].
fn terminal(id: i64, args: &[&str], input: &str) -> Result<std::process::Child> {
    use std::io::Write;
    let pod = format!("ws-{id}");
    let mut all = vec![
        "-n",
        SESSIONS_NS,
        "exec",
        "-i",
        &pod,
        "-c",
        "workspace",
        "--",
        TERMINAL,
    ];
    all.extend_from_slice(args);
    let mut child = kubectl(&all)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|x| format!("kubectl exec {TERMINAL}: {x}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(input.as_bytes())
            .map_err(|x| format!("typing in {TERMINAL}: {x}"))?;
    }
    Ok(child)
}

/// A terminal as VS Code opens one with its shell integration (code-server's
/// own script, `--init-file`, `VSCODE_INJECTION`, in a pseudo-terminal:
/// bash reads no `--init-file` without one), `line` typed in it: what it
/// printed, which has to carry VS Code's marks for that line.
fn integrated(id: i64, line: &str) -> Result<String> {
    use std::io::Write;
    let script = in_workspace(
        id,
        "find /usr/lib/code-server -name shellIntegration-bash.sh | head -n 1",
    )?;
    let script = script.trim();
    require(!script.is_empty(), || {
        "code-server has no shellIntegration-bash.sh".into()
    })?;
    let pod = format!("ws-{id}");
    let mut child = kubectl(&[
        "-n",
        SESSIONS_NS,
        "exec",
        "-i",
        &pod,
        "-c",
        "workspace",
        "--",
        "env",
        "VSCODE_INJECTION=1",
        "script",
        "-qfec",
        &format!("{TERMINAL} --init-file '{script}'"),
        "/dev/null",
    ])
    .stdin(std::process::Stdio::piped())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped())
    .spawn()
    .map_err(|x| format!("kubectl exec {TERMINAL}: {x}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(format!("{line}\nexit\n").as_bytes())
            .map_err(|x| format!("typing in {TERMINAL}: {x}"))?;
    }
    let said = closed(child)?;
    for mark in [
        "\x1b]633;A".to_owned(),
        "\x1b]633;C".to_owned(),
        "\x1b]633;D".to_owned(),
        format!("\x1b]633;E;{line}"),
    ] {
        require(said.contains(&mark), || {
            format!("VS Code's mark {mark:?} isn't in {said:?}")
        })?;
    }
    require(!said.contains("\x1b]6973;"), || {
        format!("the record's marks reached the terminal: {said:?}")
    })?;
    require(!said.contains("bash: "), || {
        format!("a message in a terminal with VS Code's shell integration: {said:?}")
    })?;
    Ok(said)
}

/// What a [`terminal`] printed, once it's closed.
fn closed(child: std::process::Child) -> Result<String> {
    let out = child
        .wait_with_output()
        .map_err(|x| format!("waiting for {TERMINAL}: {x}"))?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    require(out.status.success(), || {
        format!(
            "{TERMINAL} failed: {text}{}",
            String::from_utf8_lossy(&out.stderr)
        )
    })?;
    Ok(text)
}

/// Give `me` their own policy on the example: due in 2 hours, a 30-minute
/// limit, and `extra` (limits, or `params`).
fn own_session_policy(e: &Env, me: &Persona, extra: serde_json::Value) -> Result<()> {
    let mut body = serde_json::json!({"due": at(2), "time_limit": "30m"});
    if let (Some(body), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
        body.extend(extra.clone());
    }
    let (status, said) = api(
        &e.prof,
        reqwest::Method::PUT,
        &format!(
            "/courses/{}/assignments/{EXAMPLE_ID}/policy/students/{}",
            e.course, me.email
        ),
        Some(body),
    )?;
    require(status == 200, || {
        format!("their own policy: {status} {said}")
    })
}

/// The attempt of session `id`.
fn attempt_of(id: i64) -> Result<String> {
    let attempt = sql(&format!(
        "SELECT attempt_id FROM workspace_sessions WHERE id = {id}"
    ))?;
    require(!attempt.is_empty(), || {
        format!("session {id} has no attempt")
    })?;
    Ok(attempt)
}

/// Wait (up to 200 s: the daemon saves it with each checkpoint) for the
/// daemon to have saved its terminal record after `since` with `terminals`
/// in it; then its text in `~/history`.
fn record_saved(
    id: i64,
    daemon: &DaemonForward,
    since: time::OffsetDateTime,
    terminals: u64,
) -> Result<String> {
    let (said, saved) = daemon.until(200, |s| {
        rfc3339(&s["record"]["saved_at"]).is_ok_and(|at| at >= since)
            && s["record"]["terminals"].as_u64() >= Some(terminals)
    });
    require(saved, || {
        format!("no terminal record with {terminals} terminals saved after {since}: {said}")
    })?;
    let path = said["record"]["path"].as_str().unwrap_or_default();
    require(path.starts_with("/home/student/history/"), || {
        format!("the record's text: {said}")
    })?;
    in_workspace(id, &format!("cat {path}"))
}

/// The record's text from `heading` to the next blank-line heading.
fn section<'a>(text: &'a str, heading: &str) -> &'a str {
    let from = text
        .find(&format!("\n{heading}\n"))
        .map_or(text.len(), |i| i + heading.len() + 2);
    let rest = &text[from..];
    let to = rest
        .match_indices("\n\n")
        .find(|(i, _)| {
            rest[i + 2..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_uppercase())
        })
        .map_or(rest.len(), |(i, _)| i);
    &rest[..to]
}

/// A session's terminal record (step 8c): policy.json locks every terminal
/// and task to pedagog-terminal, which the student can't change; two
/// terminals at once (one like a debug run), a task, and a program outside
/// a terminal (as the Testing panel runs pytest) are recorded, the last only
/// in the outside list; output past the student's 2MB limit keeps its head
/// and tail; the record goes with the checkpoint to the api and `~/history`.
fn terminals_are_recorded(e: &Env) -> Result<String> {
    let me = student("terminals");
    own_session_policy(e, &me, serde_json::json!({"terminal_output_limit": "2MB"}))?;
    let base = format!("/courses/{}/assignments/{EXAMPLE_ID}/sessions", e.course);
    let (id, _) = start_ready(&me, &base)?;
    let since = time::OffsetDateTime::now_utc() - time::Duration::seconds(1);

    let policy = in_workspace(id, "cat /etc/vscode/policy.json")?;
    let policy: serde_json::Value =
        serde_json::from_str(&policy).map_err(|x| format!("{x}: {policy}"))?;
    require(
        policy["TerminalDefaultProfileLinux"] == "pedagog"
            && policy["TerminalProfilesLinux"]["pedagog"]["path"] == TERMINAL
            && policy["TerminalAutomationProfileLinux"]["path"] == TERMINAL,
        || format!("policy.json doesn't lock the terminal to {TERMINAL}: {policy}"),
    )?;
    let locked = in_workspace(
        id,
        &format!(
            "for f in /etc/vscode/policy.json {TERMINAL}; do \
               if [ -w \"$f\" ] || [ -w \"$(dirname \"$f\")\" ]; then echo \"$f writable\"; fi; \
             done"
        ),
    )?;
    require(locked.trim().is_empty(), || {
        format!("the student can change the terminal: {locked}")
    })?;

    let one = terminal(
        id,
        &[],
        "echo e2e-first-one\nsleep 3\nsh -c 'sleep 2' e2e-inside\n\
         bash\n echo e2e-nested\nexit\n\
         head -c 3000000 /dev/zero | tr '\\0' x | fold -w 100\necho e2e-first-two\nexit\n",
    )?;
    // The debugger runs its program in a terminal of its own.
    let debug = terminal(
        id,
        &[],
        "sleep 1\npython3 -c 'print(\"e2e-debug-\" + \"ran\")'\nsleep 3\nexit\n",
    )?;
    let task = terminal(id, &["-c", "echo e2e-task-ran"], "")?;
    integrated(id, "echo e2e-integrated")?;
    in_workspace(
        id,
        "exec python3 -c 'import time; time.sleep(3)' e2e-outside",
    )?;
    let (one, debug, task) = (closed(one)?, closed(debug)?, closed(task)?);
    require(
        !one.contains("bash: ") && !debug.contains("bash: ") && !task.contains("bash: "),
        || format!("a message in a terminal: {one:?}"),
    )?;
    require(
        one.contains("e2e-first-two")
            && debug.contains("e2e-debug-ran")
            && task.contains("e2e-task-ran"),
        || {
            format!(
                "the terminals said {:?}, {debug:?}, {task:?}",
                one.lines().last()
            )
        },
    )?;
    // VS Code's tab title: the wrapper's command line reads as the program
    // in front in its terminal.
    let busy = terminal(id, &[], "sleep 6\nexit\n")?;
    std::thread::sleep(Duration::from_secs(3));
    let titles = in_workspace(
        id,
        "for p in /proc/[0-9]*; do \
           if [ \"$(cat $p/comm 2>/dev/null)\" = pedagog ]; then tr '\\0' '\\n' < $p/cmdline | head -n 1; fi; \
         done",
    )?;
    closed(busy)?;
    require(titles.lines().any(|t| t == "sleep"), || {
        format!("the wrappers' command lines, for their tabs: {titles:?}")
    })?;
    // Outside a recorded terminal, a shell gets no hook from /etc/bash.bashrc.
    let outside_hook = in_workspace(
        id,
        "bash -ic 'declare -F __pedagog_mark || echo no-hook' 2>/dev/null",
    )?;
    require(outside_hook.trim() == "no-hook", || {
        format!("a shell outside a recorded terminal: {outside_hook:?}")
    })?;
    // Something to checkpoint, which the record goes with.
    in_workspace(id, "date > /home/student/workspace/e2e-terminals.txt")?;

    let daemon = DaemonForward::open(id)?;
    let text = record_saved(id, &daemon, since, 3)?;
    drop(daemon);
    let (commands, output, outside) = (
        section(&text, "Commands"),
        section(&text, "Output"),
        section(&text, "Programs run outside a terminal"),
    );
    let gap = "of output left out (past the limit)";
    require(
        commands.contains("$ echo e2e-first-one")
            && commands.contains("$ echo e2e-task-ran")
            && commands.contains("$ echo e2e-integrated")
            && commands.contains("$ echo e2e-nested")
            && commands.contains("e2e-debug-"),
        || format!("the commands: {commands}"),
    )?;
    require(
        output.contains("e2e-first-one")
            && output.contains("e2e-first-two")
            && output.contains("e2e-debug-ran")
            && output.contains("e2e-task-ran")
            && output.contains(gap),
        || {
            format!(
                "the output's head and tail: {}",
                &output[..output.len().min(2000)]
            )
        },
    )?;
    require(text.len() < 2_200_000, || {
        format!("{} bytes past a 2MB limit", text.len())
    })?;
    require(
        outside.contains("e2e-outside") && !outside.contains("e2e-inside"),
        || format!("programs outside a terminal: {outside}"),
    )?;
    let attempt = attempt_of(id)?;
    let row = sql(&format!(
        "SELECT terminals >= 3, commands >= 3, outside >= 1, finished \
           FROM terminal_records WHERE attempt_id = {attempt}"
    ))?;
    require(row == "t|t|t|f", || {
        format!("attempt {attempt}'s terminal_records row: {row:?}")
    })?;
    let (status, ended) = api(
        &me,
        reqwest::Method::POST,
        &format!("/courses/{}/sessions/{id}/end", e.course),
        Some(serde_json::json!({})),
    )?;
    require(status == 200, || format!("end: {status} {ended}"))?;
    let query = format!("SELECT finished FROM terminal_records WHERE attempt_id = {attempt}");
    let mut finished = String::new();
    let done = wait_for(Duration::from_secs(120), || {
        finished = sql(&query).unwrap_or_default();
        finished == "t"
    });
    require(done, || {
        format!("attempt {attempt}'s record never finished: {finished:?}")
    })?;
    Ok(format!(
        "policy.json locks every terminal to {TERMINAL}, not writable by the student; \
         VS Code's shell integration works in a recorded terminal (its marks, ours taken out) \
         and its tab's title follows the program in front; \
         two terminals at once, a task and a program outside one recorded ({} bytes, \
         the 3MB of output kept to its head and tail); the outside list has only the \
         program outside; the end finished the record",
        text.len()
    ))
}

/// The daemon's peak memory (`VmHWM`, kB) in session `id`, read through the
/// pod's shared process list.
fn daemon_peak_kb(id: i64) -> Result<u64> {
    let said = in_workspace(
        id,
        "for p in /proc/[0-9]*; do \
           if [ \"$(tr '\\0' ' ' < $p/cmdline 2>/dev/null)\" = '/usr/local/bin/pedagog-daemon ' ]; \
           then grep VmHWM $p/status; fi; \
         done",
    )?;
    first_number_after(&said, "VmHWM:")
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| format!("the daemon's peak memory: {said:?}"))
}

/// The daemon's memory limit (128Mi), in kB.
const DAEMON_LIMIT_KB: u64 = 128 * 1024;

/// A session pod killed mid-session keeps the record it had checkpointed:
/// the next pod carries on from it, and both pods' terminals are in it.
/// The record is near the 10MB cap, so each daemon's peak memory through
/// its saves (and the second's reading it back) is reported.
fn terminal_record_survives_a_killed_pod(e: &Env) -> Result<String> {
    let me = student("killed");
    own_session_policy(e, &me, serde_json::json!({}))?;
    let base = format!("/courses/{}/assignments/{EXAMPLE_ID}/sessions", e.course);
    let (id, _) = start_ready(&me, &base)?;
    let since = time::OffsetDateTime::now_utc() - time::Duration::seconds(1);
    // About 9.7MB with the terminal's line ends: just under the cap.
    closed(terminal(
        id,
        &[
            "-c",
            "echo e2e-before-kill; head -c 9500000 /dev/zero | tr '\\0' x | fold -w 100",
        ],
        "",
    )?)?;
    in_workspace(id, "date > /home/student/workspace/e2e-killed.txt")?;
    let daemon = DaemonForward::open(id)?;
    record_saved(id, &daemon, since, 1)?;
    drop(daemon);
    let first_peak = daemon_peak_kb(id)?;
    // Typed after the checkpoint, so lost with the pod.
    closed(terminal(id, &["-c", "echo e2e-lost-with-the-pod"], "")?)?;

    ok(&mut kubectl(&[
        "-n",
        SESSIONS_NS,
        "delete",
        "pod",
        &format!("ws-{id}"),
        "--grace-period=0",
        "--force",
    ]))?;
    let stopped = wait_for(Duration::from_secs(120), || {
        api(&me, reqwest::Method::GET, &format!("{base}/mine"), None)
            .is_ok_and(|(_, m)| m["session"]["session"] == "stopped")
    });
    require(stopped, || format!("session {id} never stopped"))?;

    let (again, _) = start_ready(&me, &base)?;
    require(again != id, || format!("the same session {id} again"))?;
    let since = time::OffsetDateTime::now_utc() - time::Duration::seconds(1);
    closed(terminal(again, &["-c", "echo e2e-after-kill"], "")?)?;
    in_workspace(again, "date >> /home/student/workspace/e2e-killed.txt")?;
    let daemon = DaemonForward::open(again)?;
    let text = record_saved(again, &daemon, since, 2)?;
    drop(daemon);
    let second_peak = daemon_peak_kb(again)?;
    require(first_peak.max(second_peak) < DAEMON_LIMIT_KB, || {
        format!(
            "the daemon's peak {first_peak} kB, then {second_peak} kB, against {DAEMON_LIMIT_KB} kB"
        )
    })?;
    let output = section(&text, "Output");
    require(
        output.contains("e2e-before-kill") && output.contains("e2e-after-kill"),
        || {
            format!(
                "the record after the kill: {}",
                text.chars().take(4000).collect::<String>()
            )
        },
    )?;
    Ok(format!(
        "session {id}'s checkpointed terminal survived its killed pod; session {again} \
         carried on from it ({} bytes, both terminals); the daemon's peak memory with a \
         record near the cap: {first_peak} kB saving it, {second_peak} kB reading it back \
         and saving it (limit {DAEMON_LIMIT_KB} kB){}",
        text.len(),
        if output.contains("e2e-lost-with-the-pod") {
            ""
        } else {
            "; what came after the checkpoint went with the pod"
        }
    ))
}

/// `record_terminals` off: the terminal still works, unrecorded; nothing is
/// saved, nothing's in `~/history`, and the pod's containers keep their own
/// process lists.
fn terminal_records_off_records_nothing(e: &Env) -> Result<String> {
    let me = student("unrecorded");
    own_session_policy(
        e,
        &me,
        serde_json::json!({"params": {"record_terminals": false}}),
    )?;
    let base = format!("/courses/{}/assignments/{EXAMPLE_ID}/sessions", e.course);
    let (id, _) = start_ready(&me, &base)?;
    let said = closed(terminal(id, &["-c", "echo e2e-unrecorded"], "")?)?;
    require(said.trim() == "e2e-unrecorded", || {
        format!("the terminal said {said:?}")
    })?;
    integrated(id, "echo e2e-unrecorded-integrated")?;
    in_workspace(id, "date > /home/student/workspace/e2e-unrecorded.txt")?;
    let since = time::OffsetDateTime::now_utc() - time::Duration::seconds(1);
    let daemon = DaemonForward::open(id)?;
    let (state, checkpointed) = daemon.until(200, |s| {
        rfc3339(&s["files"]["checkpoint"]["at"]).is_ok_and(|at| at >= since)
    });
    drop(daemon);
    require(checkpointed && state["record"].is_null(), || {
        format!("the daemon with record_terminals off: {state}")
    })?;
    let found = in_workspace(id, "find /home/student/history -name terminals.txt | wc -l")?;
    let rows = sql(&format!(
        "SELECT count(*) FROM terminal_records WHERE attempt_id = {}",
        attempt_of(id)?
    ))?;
    let shared = ok(&mut kubectl(&[
        "-n",
        SESSIONS_NS,
        "get",
        "pod",
        &format!("ws-{id}"),
        "-o",
        "jsonpath={.spec.shareProcessNamespace}",
    ]))?;
    require(
        found.trim() == "0" && rows == "0" && shared.trim() != "true",
        || {
            format!(
                "with record_terminals off: {found} terminals.txt, {rows} rows, \
                 shareProcessNamespace {shared:?}"
            )
        },
    )?;
    Ok(format!(
        "session {id} with record_terminals off: the terminal ran, unrecorded, with VS Code's \
         shell integration as in a recorded one; a checkpoint \
         but no record, no terminals.txt, no row; its containers' process lists apart"
    ))
}

/// An exam started from the browser: Start opens a new Pedagog tab, which
/// starts the attempt, waits for the workspace and replaces itself with VS
/// Code through the one-time link; the first tab says it's open in its own
/// tab, and shows the end once the student ends it.
fn session_from_browser(e: &Env) -> Result<String> {
    let me = student("exam");
    let (set, text) = e.prof.says(&[
        "policy",
        "set",
        EXAMPLE_ID,
        "-c",
        &e.course,
        "--for",
        &me.email,
        "--due",
        &at(2),
        "--time-limit",
        "30m",
    ])?;
    require(set, || format!("their own policy: {text}"))?;
    let course = e.course.clone();
    in_browser_with("session-from-browser", true, |c| async move {
        use fantoccini::Locator;
        log_in(&c, &me).await?;
        c.goto(&format!(
            "{}/courses/{course}/assignments/{EXAMPLE_ID}",
            base()
        ))
        .await
        .map_err(cmd)?;
        page_has(&c, Duration::from_secs(30), &["About this exam"]).await?;
        // The exam's files stay inside the workspace.
        let page = c.source().await.map_err(cmd)?;
        for word in ["linked_list.py", "Must include", "What’s submitted"] {
            require(!page.contains(word), || {
                format!("{word:?} shows outside the workspace")
            })?;
        }
        let first = c.window().await.map_err(cmd)?;
        c.wait()
            .at_most(Duration::from_secs(30))
            .for_element(Locator::XPath(
                "//button[starts-with(normalize-space(.), 'Start attempt 1')]",
            ))
            .await
            .map_err(|x| format!("waiting for Start: {x}"))?
            .click()
            .await
            .map_err(cmd)?;
        let tab = until(Duration::from_secs(10), "Start's new tab", || {
            let (c, first) = (&c, &first);
            async move {
                let windows = c.windows().await.map_err(cmd)?;
                windows
                    .into_iter()
                    .find(|w| w != first)
                    .ok_or_else(|| "one tab".to_owned())
            }
        })
        .await?;
        c.switch_to_window(tab.clone()).await.map_err(cmd)?;
        let landed = until(
            Duration::from_secs(300),
            "the new tab to become VS Code",
            || {
                let c = &c;
                async move {
                    let url = c.current_url().await.map_err(cmd)?;
                    let host = url.host_str().unwrap_or_default();
                    require(
                        host.ends_with(".ws.localhost") && url.port() == Some(WS_PORT),
                        || format!("the tab is at {url}"),
                    )?;
                    Ok(host.to_owned())
                }
            },
        )
        .await?;

        c.switch_to_window(first).await.map_err(cmd)?;
        page_has(
            &c,
            Duration::from_secs(30),
            &["Your workspace is open in its own tab", "Open VS Code"],
        )
        .await?;
        let who = me.clone();
        let base_api = format!("/courses/{course}/assignments/{EXAMPLE_ID}/sessions");
        let mine = blocking(move || {
            api(
                &who,
                reqwest::Method::GET,
                &format!("{base_api}/mine"),
                None,
            )
            .map(|(_, m)| m)
        })
        .await?;
        let id = mine["session"]["id"].as_i64().unwrap_or_default();
        require(
            mine["session"]["state"] == "running" && mine["session"]["session"] == "ready",
            || format!("after the tab opened: {mine}"),
        )?;
        let (who, end) = (me.clone(), format!("/courses/{course}/sessions/{id}/end"));
        let (status, ended) = blocking(move || {
            api(
                &who,
                reqwest::Method::POST,
                &end,
                Some(serde_json::json!({})),
            )
        })
        .await?;
        require(status == 200, || format!("end: {status} {ended}"))?;
        page_has(&c, Duration::from_secs(60), &["ended at", "You ended it"]).await?;
        let _ = c.switch_to_window(tab).await;
        let _ = c.close_window().await;
        Ok(format!(
            "Start opened a tab that became VS Code at {landed}; the first tab said it was \
             open in its own tab, then showed the end"
        ))
    })
}

fn session_namespace_closed(_: &Env) -> Result<String> {
    let jobs = "system:serviceaccount:pedagog-builds:pedagog-jobs";
    for (verb, resource, namespace, want) in [
        ("create", "pods", SESSIONS_NS, "yes"),
        ("create", "persistentvolumeclaims", SESSIONS_NS, "yes"),
        ("create", "ingressroutes.traefik.io", SESSIONS_NS, "yes"),
        ("create", "jobs.batch", SESSIONS_NS, "yes"),
        ("create", "secrets", SESSIONS_NS, "yes"),
        ("get", "secrets", SESSIONS_NS, "no"),
        ("create", "pods", "pedagog-system", "no"),
    ] {
        let out = run(&mut kubectl(&[
            "auth", "can-i", verb, resource, "-n", namespace, "--as", jobs,
        ]))?;
        let said = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        require(said == want, || {
            format!("may jobs {verb} {resource} in {namespace}? {said:?}, not {want}")
        })?;
    }
    let client = ws_client()?;
    let _made = ws_up()?;
    ws_routed(&client)?;
    let pod_ip = ok(&mut kubectl(&[
        "-n",
        SESSIONS_NS,
        "get",
        "pod",
        "e2e-ws",
        "-o",
        "jsonpath={.status.podIP}",
    ]))?;
    // In: Traefik reaches the pod (above); a namespace with no policies doesn't.
    let outside = pod_says(
        "default",
        "e2e-ws-outsider",
        &script_pod(
            "e2e-ws-outsider",
            &format!("nc -z -w 3 {pod_ip} 8080 && echo open || echo blocked"),
        ),
    )?;
    require(outside.contains("blocked"), || {
        format!("from the default namespace: {outside}")
    })?;
    // Out: nothing. Policies take a moment to cover a new pod, so wait until
    // CoreDNS's metrics port is blocked first.
    let ip = |namespace: &str, service: &str| {
        ok(&mut kubectl(&[
            "-n",
            namespace,
            "get",
            "svc",
            service,
            "-o",
            "jsonpath={.spec.clusterIP}",
        ]))
    };
    let (dns, api, jobs) = (
        ip("kube-system", "kube-dns")?,
        ip("pedagog-system", "pedagog-api")?,
        ip("pedagog-builds", "pedagog-jobs")?,
    );
    let inside = pod_says(
        SESSIONS_NS,
        "e2e-ws-insider",
        &script_pod(
            "e2e-ws-insider",
            &format!(
                "i=0
while nc -z -w 1 {dns} 9153 && [ $i -lt 30 ]; do i=$((i+1)); sleep 1; done
nc -z -w 3 {dns} 53 && echo dns-open || echo dns-blocked
nc -z -w 3 {api} 8080 && echo api-open || echo api-blocked
nc -z -w 3 {jobs} 8080 && echo jobs-open || echo jobs-blocked
nc -z -w 5 1.1.1.1 80 && echo internet-open || echo internet-blocked"
            ),
        ),
    )?;
    require(
        [
            "dns-blocked",
            "api-open",
            "jobs-blocked",
            "internet-blocked",
        ]
        .iter()
        .all(|w| inside.contains(w)),
        || format!("from a session pod: {inside}"),
    )?;
    Ok(
        "jobs may manage session pods, volumes, routes and Jobs there, and make Secrets \
        but not read them, nor touch other namespaces; in: only Traefik; out: the api \
        only (no DNS, jobs or internet)"
            .into(),
    )
}

fn upload_example_validates(e: &Env) -> Result<String> {
    let (_, out) = e.upload(&path(UPLOAD_EXAMPLE), &["--wait"])?;
    let (dated, dates) = e.prof.says(&[
        "policy", "set", UPLOAD_ID, "--open", "always", "-c", &e.course,
    ])?;
    require(
        out.contains("validation passed: 10.0 / 10.0") && dated,
        || format!("{out} {dates}"),
    )?;
    // Submissions the later checks use.
    let buggy = e.file("buggy-sub");
    copy_dir(&root().join(UPLOAD_EXAMPLE).join("solution"), &buggy)?;
    replace_in(
        &buggy.join("linked_list.py"),
        "raise IndexError(\"pop from empty list\")",
        "return None",
    )?;
    std::fs::create_dir_all(e.file("broken")).map_err(|x| x.to_string())?;
    std::fs::write(e.file("broken/linked_list.py"), "class LinkedList(:\n")
        .map_err(|x| x.to_string())?;
    std::fs::write(e.file("other.py"), "x = 1\n").map_err(|x| x.to_string())?;
    Ok("upload example validates (10/10)".into())
}

/// A build of this run fetched its pytest bundle from Garage (its
/// `fetch-ingredients` init), not from the internet.
fn ingredients_come_from_garage(e: &Env) -> Result<String> {
    // This run's build pods (their names carry the course), newest first.
    let pods = pedagog_e2e::ok(&mut pedagog_e2e::kubectl(&[
        "-n",
        "pedagog-builds",
        "get",
        "pods",
        "-l",
        "app=pedagog-assignment-build",
        "--sort-by=.metadata.creationTimestamp",
        "-o",
        "jsonpath={range .items[*]}{.metadata.name}{\"\\n\"}{end}",
    ]))?;
    let ours: Vec<&str> = pods
        .lines()
        .rev()
        .filter(|p| p.contains(&e.course))
        .collect();
    require(!ours.is_empty(), || {
        "no assignment build pod for this course".into()
    })?;
    for pod in ours {
        let log = pedagog_e2e::ok(&mut pedagog_e2e::kubectl(&[
            "-n",
            "pedagog-builds",
            "logs",
            pod,
            "-c",
            "fetch-ingredients",
        ]))
        .unwrap_or_default();
        if log.contains("fetched toolchain/pedagog-pytest/2/pedagog-pytest-bundle.tar.gz") {
            return Ok(format!(
                "{pod} fetched its pytest bundle from Garage by checksum"
            ));
        }
    }
    Err("no build pod of this course fetched its pytest bundle from Garage".into())
}

fn solution(_: &Env) -> String {
    path(&format!("{UPLOAD_EXAMPLE}/solution"))
}

fn submissions_are_graded(e: &Env) -> Result<String> {
    let (_, out) = e.submit(&student("good"), UPLOAD_ID, &[&solution(e), "--wait"])?;
    require(out.contains("(counts), on time: 10 / 10"), || out.clone())?;
    *e.good_first.lock().map_err(|x| x.to_string())? =
        first_number_after(&out, "submission ").map(str::to_owned);
    let buggy = e.file("buggy-sub").display().to_string();
    let (_, out) = e.submit(&student("buggy"), UPLOAD_ID, &[&buggy, "--wait"])?;
    let names_it = out
        .lines()
        .any(|l| l.contains("pop_front") && l.contains("fail"));
    require(out.contains("9 / 10") && names_it, || out.clone())?;
    Ok("the solution grades 10/10; a buggy one 9/10, naming the failing test".into())
}

/// The buggy submission's failure reaches students sanitized: where and what,
/// without the test's source or object addresses (pedagog-pytest 2.2).
fn errors_are_sanitized(e: &Env) -> Result<String> {
    let results = sql(&format!(
        "SELECT r.results FROM grading_runs r JOIN submissions s ON s.id = r.submission_id
           JOIN assignments a ON a.id = s.assignment_id JOIN users u ON u.id = s.user_id
          WHERE a.course_id = '{}' AND a.slug = '{UPLOAD_ID}' AND u.email LIKE 'e2e-buggy%'
            AND r.status = 'graded' ORDER BY r.id DESC LIMIT 1",
        e.course
    ))?;
    let results: serde_json::Value = serde_json::from_str(&results).map_err(|x| x.to_string())?;
    require(results["sanitizes-errors"] == true, || {
        "the results don't say they sanitize errors".into()
    })?;
    let failing: Vec<&serde_json::Value> = results["tests"]
        .as_array()
        .map(|t| t.iter().filter(|t| t["status"] != "pass").collect())
        .unwrap_or_default();
    require(!failing.is_empty(), || "no failing test".into())?;
    for t in &failing {
        let sanitized = t["error-sanitized"].as_str().unwrap_or_default();
        require(!sanitized.is_empty(), || {
            format!("{} has no sanitized error", t["name"])
        })?;
        require(
            !sanitized.contains("def test_") && !sanitized.contains(" at 0x"),
            || {
                format!(
                    "{}'s sanitized error shows test source or addresses: {sanitized}",
                    t["name"]
                )
            },
        )?;
    }
    let first = failing[0]["error-sanitized"].as_str().unwrap_or_default();
    Ok(format!(
        "students get: {}",
        first.lines().next().unwrap_or_default()
    ))
}

/// Staff take the whole class: `hammer download --all --extract` makes a
/// folder per student with the results file beside graded files, and
/// `hammer results export --tests` has the student's row.
fn class_download_and_export(e: &Env) -> Result<String> {
    let good = student("good");
    let dir = e.file("class");
    let _ = std::fs::remove_dir_all(&dir);
    let (_, out) = e.prof.says(&[
        "download",
        UPLOAD_ID,
        "--all",
        "--extract",
        "-o",
        &dir.display().to_string(),
        "-c",
        &e.course,
    ])?;
    require(out.starts_with("unpacked "), || {
        format!("download --all: {out}")
    })?;
    let folder = std::fs::read_dir(&dir)
        .map_err(|x| x.to_string())?
        .filter_map(|d| d.ok())
        .map(|d| d.path().join(&good.email))
        .find(|p| p.is_dir())
        .ok_or_else(|| format!("no folder for {} in {}", good.email, dir.display()))?;
    require(folder.join(".pedagog/results.yaml").is_file(), || {
        format!("no results file in {}", folder.display())
    })?;
    let csv = e.file("class.csv");
    let (_, saved) = e.prof.says(&[
        "results",
        "export",
        UPLOAD_ID,
        "--tests",
        "-o",
        &csv.display().to_string(),
        "-c",
        &e.course,
    ])?;
    let text = std::fs::read_to_string(&csv).map_err(|x| x.to_string())?;
    require(
        text.lines().next().is_some_and(|h| {
            h.starts_with("email,name,family_name,given_name,kind,status,visible_now")
        }) && text.lines().any(|l| l.starts_with(&good.email)),
        || format!("export ({saved}): {text}"),
    )?;
    Ok(format!("{}; {saved}", out.trim()))
}

/// A downloaded submission's files are dated when they were uploaded.
fn downloads_are_dated(e: &Env) -> Result<String> {
    let submission = e
        .good_first
        .lock()
        .map_err(|x| x.to_string())?
        .clone()
        .ok_or("needs the grading check")?;
    let session = std::fs::read_to_string(student("good").dir().join("pedagog/session.json"))
        .map_err(|x| x.to_string())?;
    let token: serde_json::Value = serde_json::from_str(&session).map_err(|x| x.to_string())?;
    let url = format!(
        "http://localhost:{}/api/courses/{}/submissions/{submission}/download",
        pedagog_e2e::API_PORT,
        e.course
    );
    let bytes = reqwest::blocking::Client::new()
        .get(&url)
        .bearer_auth(token["token"].as_str().unwrap_or_default())
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .and_then(reqwest::blocking::Response::bytes)
        .map_err(|x| x.to_string())?;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes.as_ref()))
        .map_err(|x| format!("not a zip: {x}"))?;
    let names: Vec<String> = zip
        .file_names()
        .filter_map(|n| n.ok().map(|n| n.to_string()))
        .collect();
    require(!names.iter().any(|n| n.contains(".pedagog/")), || {
        format!("a student's own download has no results file: {names:?}")
    })?;
    let stamp = zip
        .by_index(0)
        .map_err(|x| x.to_string())?
        .last_modified()
        .ok_or("no date on the first file")?;
    let mtime = time::PrimitiveDateTime::new(
        time::Date::from_calendar_date(
            i32::from(stamp.year()),
            time::Month::try_from(stamp.month()).map_err(|x| x.to_string())?,
            stamp.day(),
        )
        .map_err(|x| x.to_string())?,
        time::Time::from_hms(stamp.hour(), stamp.minute(), stamp.second())
            .map_err(|x| x.to_string())?,
    )
    .assume_utc()
    .unix_timestamp();
    let age = time::OffsetDateTime::now_utc().unix_timestamp() - mtime;
    require((-2..3600).contains(&age), || {
        format!("the files are dated {mtime}, {age}s ago")
    })?;
    Ok(format!(
        "submission {submission}'s zip is dated {age}s ago (its upload), without a results file"
    ))
}

fn finder_zip_is_cleaned(e: &Env) -> Result<String> {
    use std::io::Write as _;
    let zip_path = e.file("hw1.zip");
    let file = std::fs::File::create(&zip_path).map_err(|x| x.to_string())?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default();
    let source = std::fs::read(root().join(UPLOAD_EXAMPLE).join("solution/linked_list.py"))
        .map_err(|x| x.to_string())?;
    for (name, body) in [
        ("hw1/linked_list.py", source.as_slice()),
        ("hw1/notes.txt", b"my notes".as_slice()),
        ("hw1/.DS_Store", b"junk".as_slice()),
        ("__MACOSX/hw1/._linked_list.py", b"junk".as_slice()),
    ] {
        zip.start_file(name, opts).map_err(|x| x.to_string())?;
        zip.write_all(body).map_err(|x| x.to_string())?;
    }
    zip.finish().map_err(|x| x.to_string())?;
    let (_, out) = e.submit(
        &student("zipped"),
        UPLOAD_ID,
        &[&zip_path.display().to_string(), "--wait"],
    )?;
    let all = [
        "dropped the wrapping folder hw1/",
        "ignored by the assignment's rules: notes.txt",
        "dropped 2 OS file",
        "10 / 10",
    ];
    require(all.iter().all(|w| out.contains(w)), || out.clone())?;
    Ok("zip: wrapping folder, notes.txt and OS clutter dropped; graded 10/10".into())
}

fn refusals(e: &Env) -> Result<String> {
    let (_, out) = e.submit(
        &student("buggy"),
        UPLOAD_ID,
        &[&e.file("other.py").display().to_string()],
    )?;
    let out = flat(&out);
    require(
        out.contains("422") && out.contains("missing required files: linked_list.py"),
        || out.clone(),
    )?;
    let (_, out) = e.submit(&student("good"), EXAMPLE_ID, &[&solution(e)])?;
    let out = flat(&out);
    require(
        out.contains("409") && out.contains("arrives with sessions"),
        || out.clone(),
    )?;
    let (graded, out) = e.submit(
        &student("broken"),
        UPLOAD_ID,
        &[&e.file("broken").display().to_string(), "--wait"],
    )?;
    let out = flat(&out);
    require(
        !graded
            && out.contains("couldn't be graded: the tests couldn't run with your code")
            && out.contains("contact course staff"),
        || out.clone(),
    )?;
    Ok(
        "missing files and workspace uploads are refused; a syntax error is a plain sentence"
            .into(),
    )
}

fn burst_respects_the_quota(e: &Env) -> Result<String> {
    let sol = solution(e);
    for n in 1..=6 {
        let email = format!("e2e-burst{n}@{D}");
        e.submit(&e.prof, UPLOAD_ID, &[&sol, "--for", &email])?;
    }
    let mut most = 0;
    let left = || {
        sql(&format!(
            "SELECT count(*) FROM ({}) r WHERE status IN ('queued', 'grading')",
            e.runs_of("e2e-burst%")
        ))
        .unwrap_or_default()
    };
    wait_for(Duration::from_secs(120), || {
        let running = ok(&mut kubectl(&[
            "-n",
            "pedagog-grading",
            "get",
            "pods",
            "-l",
            "pedagog.io/role=grade",
            "--no-headers",
            "--field-selector=status.phase!=Succeeded,status.phase!=Failed",
        ]))
        .map(|o| o.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0);
        most = most.max(running);
        left() == "0"
    });
    let graded = sql(&format!(
        "SELECT count(*) FROM ({}) r WHERE status = 'graded'",
        e.runs_of("e2e-burst%")
    ))?;
    require(left() == "0" && graded == "6" && most <= 3, || {
        format!("{graded}/6 graded, {} left, {most} at once", left())
    })?;
    Ok(format!(
        "6 submissions drained, at most {most} grading at once (quota: 3)"
    ))
}

fn roles(e: &Env) -> Result<String> {
    let denied = |p: &Persona, args: &[&str]| -> Result<bool> {
        let (ok, out) = p.says(args)?;
        Ok(!ok && !out.contains("cannot reach"))
    };
    let good = student("good");
    let checks = [
        (
            denied(
                &good,
                &["upload", &path(UPLOAD_EXAMPLE), "-c", &e.course, "-q"],
            )?,
            "a student uploaded",
        ),
        (
            denied(&good, &["results", "list", UPLOAD_ID, "-c", &e.course])?,
            "a student listed results",
        ),
        (
            denied(
                &good,
                &["courses", "create", &format!("{}-x", e.course), "Nope"],
            )?,
            "a student created a course",
        ),
        (
            denied(&e.ta, &["results", "release", UPLOAD_ID, "-c", &e.course])?,
            "a grader released results",
        ),
        (
            denied(
                &e.ta,
                &["members", "add", &format!("e2e-x@{D}"), "-c", &e.course],
            )?,
            "a grader added a member",
        ),
        (
            e.ta.says(&["results", "list", UPLOAD_ID, "-c", &e.course])?
                .1
                .contains(&good.email),
            "a grader can't list results",
        ),
    ];
    let wrong: Vec<&str> = checks
        .iter()
        .filter(|(ok, _)| !ok)
        .map(|(_, why)| *why)
        .collect();
    require(wrong.is_empty(), || wrong.join("; "))?;
    Ok("students can't manage; graders see results but can't release or add members".into())
}

fn late_closed_and_on_behalf(e: &Env) -> Result<String> {
    let late = student("late");
    let sol = solution(e);
    e.prof.says(&[
        "policy",
        "set",
        UPLOAD_ID,
        "--due",
        &at(-1),
        "--late-due",
        &at(1),
        "-c",
        &e.course,
    ])?;
    let (_, out) = e.submit(&late, UPLOAD_ID, &[&sol])?;
    require(out.contains("late by"), || format!("late: {out}"))?;
    e.prof.says(&[
        "policy",
        "set",
        UPLOAD_ID,
        "--due",
        &at(-2),
        "--late-due",
        &at(-1),
        "-c",
        &e.course,
    ])?;
    let (_, out) = e.submit(&late, UPLOAD_ID, &[&sol])?;
    require(flat(&out).contains("deadline has passed"), || {
        format!("closed: {out}")
    })?;
    let (_, out) = e.submit(
        &e.prof,
        UPLOAD_ID,
        &[&sol, "--for", &late.email, "--at", "last", "--wait"],
    )?;
    let (_, mine) = late.says(&["results", "show", UPLOAD_ID, "-c", &e.course])?;
    let result = require(
        out.contains(&format!("submitted for {} by {}", late.email, e.prof.email))
            && mine.contains(&format!("submitted by {} on your behalf", e.prof.email)),
        || format!("on behalf: {out} / {mine}"),
    );
    e.prof.says(&[
        "policy",
        "clear",
        UPLOAD_ID,
        "--due",
        "--late-due",
        "-c",
        &e.course,
    ])?;
    result?;
    Ok("late after due, refused after late due, staff submit on a student's behalf".into())
}

/// A student's own due date (an extension) lets them submit on time after
/// the course's has passed; without it they're refused.
fn own_policy(e: &Env) -> Result<String> {
    let late = student("late");
    let sol = solution(e);
    let policy = |args: &[&str]| {
        let mut all = vec!["policy"];
        all.extend_from_slice(args);
        all.extend_from_slice(&["-c", &e.course]);
        e.prof.says(&all)
    };
    policy(&["set", UPLOAD_ID, "--due", &at(-2), "--late-due", &at(-1)])?;
    let (_, set) = policy(&[
        "set",
        UPLOAD_ID,
        "--for",
        &late.email,
        "--due",
        &at(24),
        "--late-due",
        &at(48),
        "--note",
        "extension",
    ])?;
    require(
        set.contains(&late.email) && set.contains("(extension)"),
        || format!("set: {set}"),
    )?;
    let (_, listed) = policy(&["students", UPLOAD_ID])?;
    require(listed.contains(&late.email), || {
        format!("students: {listed}")
    })?;
    let (_, mine) = e.submit(&late, UPLOAD_ID, &[&sol])?;
    let on_time = !mine.contains("late by") && !flat(&mine).contains("deadline has passed");
    policy(&["clear", UPLOAD_ID, "--for", &late.email])?;
    let (_, after) = e.submit(&late, UPLOAD_ID, &[&sol])?;
    // Not all of it: the open date upload_example_validates set stays, for later checks.
    policy(&["clear", UPLOAD_ID, "--due", "--late-due"])?;
    require(on_time, || format!("with their own date: {mine}"))?;
    require(flat(&after).contains("deadline has passed"), || {
        format!("without: {after}")
    })?;
    Ok("a student's own due date let them submit on time after the course's passed; cleared, they're refused".into())
}

/// With their own `which_attempt_counts: highest` and three attempts, a student's
/// best of three uploads counts, not their latest; a fourth is refused.
fn highest_of_three(e: &Env) -> Result<String> {
    let who = student("highest");
    let policy = |args: &[&str]| {
        let mut all = vec!["policy"];
        all.extend_from_slice(args);
        all.extend_from_slice(&["-c", &e.course]);
        e.prof.says(&all)
    };
    let (_, set) = policy(&[
        "set",
        UPLOAD_ID,
        "--for",
        &who.email,
        "--attempts",
        "3",
        "--which-attempt-counts",
        "highest",
        "--note",
        "e2e",
    ])?;
    require(set.contains(&who.email), || format!("set: {set}"))?;
    let buggy = e.file("buggy-sub").display().to_string();
    let mut ids = Vec::new();
    let mut left = Vec::new();
    for files in [&buggy, &solution(e), &buggy] {
        let (_, out) = e.submit(&who, UPLOAD_ID, &[files, "--wait"])?;
        left.extend(
            out.lines()
                .filter(|l| l.contains("attempts left"))
                .map(|l| l.trim().to_owned()),
        );
        ids.push(
            first_number_after(&out, "submission ")
                .ok_or_else(|| out.clone())?
                .to_owned(),
        );
    }
    let (_, fourth) = e.submit(&who, UPLOAD_ID, &[&solution(e)])?;
    let (_, list) = e.prof.says(&[
        "results",
        "list",
        UPLOAD_ID,
        "--search",
        "e2e-highest",
        "-c",
        &e.course,
    ])?;
    policy(&["clear", UPLOAD_ID, "--for", &who.email])?;
    let best = &ids[1];
    require(
        list.contains(&format!("#{best} ")) && !list.contains(&format!("#{} ", ids[2])),
        || format!("the best of {ids:?} should count: {list}"),
    )?;
    require(
        left == [
            "2 of 3 attempts left",
            "1 of 3 attempts left",
            "no attempts left",
        ],
        || format!("attempts left after each: {left:?}"),
    )?;
    let fourth = flat(&fourth);
    require(
        fourth.contains("403") && fourth.contains("you've used all 3 of your attempts"),
        || format!("a fourth: {fourth}"),
    )?;
    Ok(format!(
        "of {ids:?}, the best (#{best}) counts, not the latest; a fourth is refused"
    ))
}

fn regrade_and_notice(e: &Env) -> Result<String> {
    let v2 = e.file("v2");
    copy_dir(&root().join(UPLOAD_EXAMPLE), &v2)?;
    let tests = v2.join("tests/test_linked_list.py");
    let mut text = std::fs::read_to_string(&tests).map_err(|x| x.to_string())?;
    text.push_str(
        "\n\n@rubric_item(\"pop_front shrinks the list\", points=1, id=\"pop-shrinks\")
@number(6)
def test_pop_shrinks(score: Score):
    items = LinkedList()
    items.append(1)
    items.append(2)
    items.pop_front()
    assert len(items) == 1
    score.award()
",
    );
    std::fs::write(&tests, text).map_err(|x| x.to_string())?;
    let good = student("good");
    let before = latest_mail(&good.email, "results updated")?;
    let (_, out) = e.upload(
        &v2.display().to_string(),
        &["--regrade", "--notify", "changed", "--wait"],
    )?;
    let build = first_number_after(&out, "build ")
        .ok_or_else(|| out.clone())?
        .to_owned();
    wait_for(Duration::from_secs(180), || {
        sql(&format!("SELECT count(*) FROM grading_runs WHERE build_id = {build} AND status IN ('queued', 'grading')"))
            .is_ok_and(|n| n == "0")
    });
    let regrade = sql(&format!(
        "SELECT score || '/' || total || ' ' || notify || ' ' || (changes->'added')::text
           FROM ({}) r WHERE reason = 'regrade' AND build_id = {build}",
        e.runs_of(&good.email)
    ))?;
    require(regrade == r#"11/11 true ["pop-shrinks"]"#, || {
        format!(
            "regrade of {} against build {build}: '{regrade}'",
            good.email
        )
    })?;
    let mail = mail_after(
        &good.email,
        "results updated",
        before.as_ref(),
        Duration::from_secs(90),
    )?;
    Ok(format!(
        "regraded 11/11 with pop-shrinks added; notice arrived: {}",
        mail.subject
    ))
}

/// Staff send a student's submission at a time before the student's own
/// latest: it counts all the same (by activation), and the History says so.
fn sent_for_earlier_counts(e: &Env) -> Result<String> {
    let good = student("good");
    let earlier = at(-1);
    let (_, out) = e.submit(
        &e.prof,
        UPLOAD_ID,
        &[
            &solution(e),
            "--for",
            &good.email,
            "--at",
            &earlier,
            "--wait",
        ],
    )?;
    let sent = first_number_after(&out, "submission ")
        .ok_or_else(|| out.clone())?
        .to_owned();
    let (_, list) = e.prof.says(&[
        "results", "list", UPLOAD_ID, "--search", "e2e-good", "-c", &e.course,
    ])?;
    require(list.contains(&format!("#{sent} (activated)")), || {
        format!("sent at {earlier}, it should count: {list}")
    })?;
    let (_, history) = e.prof.says(&[
        "results",
        "history",
        UPLOAD_ID,
        "--for",
        &good.email,
        "-c",
        &e.course,
    ])?;
    require(
        history.contains(&format!("#{sent} sent by"))
            && history.contains(&format!("#{sent} counts (activated by")),
        || format!("history: {history}"),
    )?;
    Ok(format!(
        "#{sent}, sent at {earlier}, counts; the History lists it"
    ))
}

/// One staff member's change reaches another's open page: the grader's
/// event stream hears `student` when the instructor activates a submission.
fn staff_hear_activations(e: &Env) -> Result<String> {
    use std::io::{BufRead, BufReader};
    let first = e
        .good_first
        .lock()
        .map_err(|x| x.to_string())?
        .clone()
        .ok_or("needs the grading check")?;
    let session = std::fs::read_to_string(e.ta.dir().join("pedagog/session.json"))
        .map_err(|x| x.to_string())?;
    let token: serde_json::Value = serde_json::from_str(&session).map_err(|x| x.to_string())?;
    let url = format!(
        "http://localhost:{}/api/courses/{}/assignments/{UPLOAD_ID}/events",
        pedagog_e2e::API_PORT,
        e.course
    );
    let stream = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|x| x.to_string())?
        .get(&url)
        .bearer_auth(token["token"].as_str().unwrap_or_default())
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|x| x.to_string())?;
    let heard = std::thread::spawn(move || {
        BufReader::new(stream)
            .lines()
            .map_while(std::result::Result::ok)
            .find(|l| l.contains(r#""what":"activated""#))
    });
    std::thread::sleep(Duration::from_secs(1));
    e.prof
        .says(&["submissions", "activate", &first, "-c", &e.course])?;
    let line = heard
        .join()
        .map_err(|_| "the stream reader stopped".to_owned())?
        .ok_or("the grader's stream never heard the activation")?;
    Ok(format!("the grader heard it: {line}"))
}

/// An identical re-upload without a regrade makes results outdated (they
/// still count); regrading one student brings theirs back on the current build.
fn outdated_and_regrade_one(e: &Env) -> Result<String> {
    let good = student("good");
    let (_, out) = e.upload(&e.file("v3").display().to_string(), &["--wait"])?;
    require(out.contains("will be outdated once build"), || {
        format!("upload without --regrade: {out}")
    })?;
    let list = || {
        e.prof.says(&[
            "results", "list", UPLOAD_ID, "--search", "e2e-good", "-c", &e.course,
        ])
    };
    let (_, before) = list()?;
    require(before.contains("outdated (build "), || {
        format!("after the upload: {before}")
    })?;
    let (_, regraded) = e.prof.says(&[
        "regrade",
        UPLOAD_ID,
        "--for",
        &good.email,
        "--tell",
        "never",
        "--wait",
        "-c",
        &e.course,
    ])?;
    require(
        regraded.contains("queued a regrade") && regraded.contains("(build "),
        || format!("regrade: {regraded}"),
    )?;
    let (_, after) = list()?;
    require(!after.contains("outdated (build "), || {
        format!("after the regrade: {after}")
    })?;
    Ok(format!(
        "outdated after an identical upload; {}",
        regraded.lines().last().unwrap_or_default()
    ))
}

/// What students see is the tests' own: a new version whose `many` test
/// waits for release hides it (and its points) until then.
fn visibility_and_release(e: &Env) -> Result<String> {
    let good = student("good");
    let v3 = e.file("v3");
    copy_dir(&e.file("v2"), &v3)?;
    let tests = v3.join("tests/test_linked_list.py");
    replace_in(&tests, "    HIDDEN,", "    AFTER_PUBLISH, HIDDEN,")?;
    replace_in(
        &tests,
        "@rubric_item(\"handles a thousand elements\"",
        "@visibility(score=AFTER_PUBLISH)\n@rubric_item(\"handles a thousand elements\"",
    )?;
    let (_, out) = e.upload(&v3.display().to_string(), &["--regrade", "--wait"])?;
    let build = first_number_after(&out, "build ")
        .ok_or_else(|| out.clone())?
        .to_owned();
    wait_for(Duration::from_secs(180), || {
        sql(&format!("SELECT count(*) FROM grading_runs WHERE build_id = {build} AND status IN ('queued', 'grading')"))
            .is_ok_and(|n| n == "0")
    });
    let (_, before) = good.says(&["results", "show", UPLOAD_ID, "-c", &e.course])?;
    let released = latest_mail(&good.email, "results released")?;
    let (_, out) = e
        .prof
        .says(&["results", "release", UPLOAD_ID, "-c", &e.course])?;
    let (_, after) = good.says(&["results", "show", UPLOAD_ID, "-c", &e.course])?;
    require(
        before.contains("9 / 9 now · 11 points total")
            && before.contains("handles a thousand elements · 2 points · results when released")
            && after.contains("11 / 11"),
        || format!("before: {before} / after: {after}"),
    )?;
    let mail = mail_after(
        &good.email,
        "results released",
        released.as_ref(),
        Duration::from_secs(90),
    )?;
    require(out.contains("emailing"), || out.clone())?;
    Ok(format!(
        "a test marked after_publish hides until release (9/9), then shows (11/11); {}",
        mail.subject
    ))
}

fn activation(e: &Env) -> Result<String> {
    let good = student("good");
    let first = e
        .good_first
        .lock()
        .map_err(|x| x.to_string())?
        .clone()
        .ok_or("needs the grading check")?;
    let buggy = e.file("buggy-sub").display().to_string();
    e.submit(&good, UPLOAD_ID, &[&buggy, "--wait"])?;
    e.prof
        .says(&["submissions", "activate", &first, "-c", &e.course])?;
    let (_, counting) = e.prof.says(&[
        "results", "list", UPLOAD_ID, "--search", "e2e-good", "-c", &e.course,
    ])?;
    let (_, out) = e.submit(&good, UPLOAD_ID, &[&solution(e), "--wait"])?;
    let newer = first_number_after(&out, "submission ")
        .unwrap_or("?")
        .to_owned();
    let (_, latest) = e.prof.says(&[
        "results", "list", UPLOAD_ID, "--search", "e2e-good", "-c", &e.course,
    ])?;
    require(
        counting.contains(&format!("#{first} ")) && latest.contains(&format!("#{newer} ")),
        || format!("activation: {counting} / {latest}"),
    )?;
    Ok(format!(
        "submission {first} counts once activated; {newer} once submitted"
    ))
}

/// Log in through the web UI in headless Chrome: the email, the code from
/// Mailpit, then your courses. Exercises the page boot under its CSP, the
/// session cookie and the X-Pedagog header together.
/// Run `check` against a fresh headless Chrome in a session of its own, driven
/// by its own chromedriver on a free port (restarted once if it can't be
/// reached). If it fails, a screenshot, the page's source and chromedriver's
/// log go to the failed check's evidence (`target/e2e-artifacts/<check>/`).
fn in_browser<F>(name: &str, check: impl FnOnce(fantoccini::Client) -> F) -> Result<String>
where
    F: std::future::Future<Output = Result<String>>,
{
    in_browser_with(name, false, check)
}

/// [`in_browser`], with `any_cert` letting the browser accept the session
/// hosts' certificates (signed by the cluster's own CA).
fn in_browser_with<F>(
    name: &str,
    any_cert: bool,
    check: impl FnOnce(fantoccini::Client) -> F,
) -> Result<String>
where
    F: std::future::Future<Output = Result<String>>,
{
    // One browser at a time, so the browser checks don't load the runner together.
    static BROWSER_IN_USE: Mutex<()> = Mutex::new(());
    let _turn = BROWSER_IN_USE.lock().unwrap_or_else(|p| p.into_inner());
    let log = root().join(format!("target/{name}-chromedriver.log"));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|x| x.to_string())?;
    let connect = || -> Result<(Chromedriver, fantoccini::Client)> {
        let mut driver = Chromedriver::start(&log)?;
        let c = runtime.block_on(browser(&mut driver, any_cert))?;
        Ok((driver, c))
    };
    let (driver, c) = match connect() {
        Ok(started) => started,
        Err(first) => {
            println!("{name}: {first}\nrestarting chromedriver once");
            connect().map_err(|again| format!("{first}\nand after a restart: {again}"))?
        }
    };
    let result = runtime.block_on(async {
        let outcome = check(c.clone()).await;
        if outcome.is_err() {
            browser_evidence(name, &c).await;
        }
        let _ = c.close().await;
        outcome
    });
    if result.is_ok() {
        let _ = std::fs::remove_file(&driver.log);
    } else if let Some(dir) = evidence_dir() {
        keep(
            &dir,
            "chromedriver",
            std::fs::copy(&driver.log, dir.join(format!("{name}-chromedriver.log"))),
        );
    }
    result
}

/// The page a browser check failed on: its screenshot and source.
async fn browser_evidence(name: &str, c: &fantoccini::Client) {
    let Some(dir) = evidence_dir() else { return };
    match c.screenshot().await {
        Ok(png) => keep(
            &dir,
            "a screenshot",
            std::fs::write(dir.join(format!("{name}.png")), png),
        ),
        Err(x) => eprintln!("warning: no screenshot of {name}: {x}"),
    }
    match c.source().await {
        Ok(page) => keep(
            &dir,
            "the page",
            std::fs::write(dir.join(format!("{name}.html")), page),
        ),
        Err(x) => eprintln!("warning: no page source of {name}: {x}"),
    }
}

/// A chromedriver of one browser check, stopped (and waited for) when dropped.
struct Chromedriver {
    child: std::process::Child,
    port: u16,
    log: std::path::PathBuf,
}

impl Chromedriver {
    /// Start one and wait (up to 20 seconds) until its status says it's ready.
    fn start(log: &std::path::Path) -> Result<Chromedriver> {
        let program = std::env::var("CHROMEDRIVER")
            .map_err(|_| "CHROMEDRIVER isn't set (run through `cargo xtask e2e`)")?;
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .map_err(|x| format!("couldn't find a free port for chromedriver: {x}"))?
            .port();
        let out = std::fs::File::create(log).map_err(|x| format!("{}: {x}", log.display()))?;
        let err = out.try_clone().map_err(|x| x.to_string())?;
        let child = std::process::Command::new(program)
            .arg(format!("--port={port}"))
            .stdout(out)
            .stderr(err)
            .spawn()
            .map_err(|x| format!("couldn't start chromedriver: {x}"))?;
        let mut driver = Chromedriver {
            child,
            port,
            log: log.to_path_buf(),
        };
        let status = format!("http://127.0.0.1:{port}/status");
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(2))
            .build()
            .map_err(|x| x.to_string())?;
        let mut last = String::from("no answer");
        let ready = wait_for(Duration::from_secs(20), || {
            if matches!(driver.child.try_wait(), Ok(Some(_))) {
                return true;
            }
            match client
                .get(&status)
                .send()
                .and_then(|r| r.text())
                .map_err(|x| x.to_string())
                .and_then(|t| {
                    serde_json::from_str::<serde_json::Value>(&t).map_err(|x| format!("{x}: {t}"))
                }) {
                Ok(v) if v["value"]["ready"] == true => true,
                Ok(v) => {
                    last = v.to_string();
                    false
                }
                Err(x) => {
                    last = x;
                    false
                }
            }
        });
        if matches!(driver.child.try_wait(), Ok(Some(_))) {
            return Err(driver.failed(format!("it exited before it was ready: {last}")));
        }
        if !ready {
            return Err(driver.failed(format!("not ready within 20s: {last}")));
        }
        Ok(driver)
    }

    /// Why it can't be reached, with the end of its log.
    fn failed(&mut self, why: String) -> String {
        let exited = match self.child.try_wait() {
            Ok(Some(status)) => format!(" (chromedriver exited: {status})"),
            _ => String::new(),
        };
        let log = std::fs::read_to_string(&self.log).unwrap_or_default();
        let tail: Vec<&str> = log.lines().rev().take(15).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        format!(
            "couldn't reach chromedriver on port {}{exited}: {why}\nits log ends:\n{}",
            self.port,
            tail.join("\n")
        )
    }
}

impl Drop for Chromedriver {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Run blocking code (Mailpit's helpers use reqwest's blocking client) from
/// the browser check's async code.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|x| x.to_string())?
}

/// A session on a ready `driver`, retried for up to 30 seconds: starting
/// Chrome is slow on a runner busy with builds.
async fn browser(driver: &mut Chromedriver, any_cert: bool) -> Result<fantoccini::Client> {
    let mut caps = serde_json::Map::new();
    if any_cert {
        caps.insert("acceptInsecureCerts".into(), true.into());
    }
    caps.insert(
        "goog:chromeOptions".into(),
        serde_json::json!({"args": ["--headless=new", "--disable-gpu", "--window-size=1280,900"]}),
    );
    let url = format!("http://127.0.0.1:{}", driver.port);
    let until = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let why = match fantoccini::ClientBuilder::rustls()
            .map_err(|x| x.to_string())?
            .capabilities(caps.clone())
            .connect(&url)
            .await
        {
            Ok(c) => return Ok(c),
            Err(x) => x.to_string(),
        };
        if std::time::Instant::now() >= until || matches!(driver.child.try_wait(), Ok(Some(_))) {
            return Err(driver.failed(why));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Where the browser checks open the web UI: the api's (the deployed bundle),
/// or `cargo xtask web-dev`'s with `--web-dev`, so a web change needs no deploy.
fn base() -> String {
    std::env::var("PEDAGOG_E2E_WEB")
        .unwrap_or_else(|_| format!("http://localhost:{}", pedagog_e2e::API_PORT))
}

fn cmd(x: fantoccini::error::CmdError) -> String {
    x.to_string()
}

/// Wait for an element, saying which one in the error.
async fn element(
    c: &fantoccini::Client,
    within: Duration,
    css: &str,
) -> Result<fantoccini::elements::Element> {
    c.wait()
        .at_most(within)
        .for_element(fantoccini::Locator::Css(css))
        .await
        .map_err(|x| format!("waiting for {css}: {x}"))
}

/// Poll `read` every 250 ms for up to `within` until it gives `Ok`; `Err` is
/// what it saw instead, reported with `what` it waited for if time runs out.
async fn until<T, F>(within: Duration, what: &str, mut read: impl FnMut() -> F) -> Result<T>
where
    F: std::future::Future<Output = Result<T>>,
{
    let until = Instant::now() + within;
    loop {
        let saw = match read().await {
            Ok(v) => return Ok(v),
            Err(saw) => saw,
        };
        if Instant::now() >= until {
            return Err(format!(
                "waited {}s for {what}; last saw: {saw}",
                within.as_secs()
            ));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Wait until the page's source has each of `words`.
async fn page_has(c: &fantoccini::Client, within: Duration, words: &[&str]) -> Result<()> {
    until(
        within,
        &format!("the page to show {words:?}"),
        || async move {
            let page = c.source().await.map_err(cmd)?;
            let missing: Vec<&&str> = words.iter().filter(|w| !page.contains(**w)).collect();
            require(missing.is_empty(), || format!("no {missing:?}"))
        },
    )
    .await
}

/// Log `who` in through the login page, with the code from Mailpit.
async fn log_in(c: &fantoccini::Client, who: &Persona) -> Result<()> {
    use fantoccini::Locator;
    c.goto(&format!("{}/login", base())).await.map_err(cmd)?;
    let email = element(c, Duration::from_secs(30), "#login-email").await?;
    email.send_keys(&who.email).await.map_err(cmd)?;
    let to = who.email.clone();
    let before = blocking(move || latest_mail(&to, "login code")).await?;
    c.find(Locator::Css("button[type=submit]"))
        .await
        .map_err(cmd)?
        .click()
        .await
        .map_err(cmd)?;
    let code_box = element(c, Duration::from_secs(30), "#login-code").await?;
    let to = who.email.clone();
    let mail =
        blocking(move || mail_after(&to, "login code", before.as_ref(), Duration::from_secs(30)))
            .await?;
    let code = mail
        .subject
        .rsplit(' ')
        .next()
        .unwrap_or_default()
        .to_owned();
    code_box.send_keys(&code).await.map_err(cmd)?;
    c.find(Locator::Css("button[type=submit]"))
        .await
        .map_err(cmd)?
        .click()
        .await
        .map_err(cmd)?;
    c.wait()
        .for_element(Locator::XPath("//h1[text()='Home']"))
        .await
        .map_err(|x| format!("waiting for Home after logging in: {x}"))?;
    Ok(())
}

fn web_login(e: &Env) -> Result<String> {
    let course = e.course.clone();
    in_browser("web-login", |c| async move {
        log_in(&c, &student("good")).await?;
        // The course list loads after the heading.
        c.wait()
            .at_most(Duration::from_secs(30))
            .for_element(fantoccini::Locator::Css(&format!(
                "a[href$='/courses/{course}']"
            )))
            .await
            .map_err(|x| {
                format!("the course {course} isn't on Home (waited 30s for its link): {x}")
            })?;
        c.goto(&format!("{}/courses/{course}", base()))
            .await
            .map_err(cmd)?;
        c.wait()
            .for_element(fantoccini::Locator::XPath("//h1[text()='Assignments']"))
            .await
            .map_err(|x| format!("waiting for the assignments: {x}"))?;
        element(&c, Duration::from_secs(10), "ul[aria-label=Assignments] li").await?;
        Ok(
            "logged in through the browser (code from Mailpit); courses and assignments shown"
                .into(),
        )
    })
}

fn web_submit(e: &Env) -> Result<String> {
    let course = e.course.clone();
    let file = root()
        .join(UPLOAD_EXAMPLE)
        .join("solution/linked_list.py")
        .display()
        .to_string();
    in_browser("web-submit", |c| async move {
        log_in(&c, &student("browser")).await?;
        c.goto(&format!(
            "{}/courses/{course}/assignments/{UPLOAD_ID}",
            base()
        ))
        .await
        .map_err(cmd)?;
        let input = element(
            &c,
            Duration::from_secs(30),
            "input[type=file]:not([webkitdirectory])",
        )
        .await?;
        input.send_keys(&file).await.map_err(cmd)?;
        element(&c, Duration::from_secs(10), "ul.filelist li").await?;
        element(
            &c,
            Duration::from_secs(10),
            "button.btn-primary:not([disabled])",
        )
        .await?
        .click()
        .await
        .map_err(cmd)?;
        let receipt = element(&c, Duration::from_secs(60), ".alert-pass .strong").await?;
        let said = receipt.text().await.map_err(cmd)?;
        require(said.starts_with("Submitted at"), || {
            format!("the receipt says {said:?}")
        })?;
        // Graded while the page is open: the results come in without a reload.
        // Full marks, out of however many points the current build has.
        let score = element(&c, Duration::from_secs(300), ".score .big").await?;
        let got = score.text().await.map_err(cmd)?;
        let of = element(&c, Duration::from_secs(5), ".score .of")
            .await?
            .text()
            .await
            .map_err(cmd)?;
        require(
            of == format!("/ {got}") || of.starts_with(&format!("/ {got} now")),
            || format!("the score shown is {got} {of}"),
        )?;
        // The history refetches apart from the score, so it can lag behind it.
        let graded = format!("{got} / {got}");
        until(
            Duration::from_secs(30),
            &format!("the history row to say {graded} and Counts"),
            || {
                let (c, graded) = (&c, &graded);
                async move {
                    let row = c
                        .find(fantoccini::Locator::Css("#hist-h + .card li"))
                        .await
                        .map_err(cmd)?
                        .text()
                        .await
                        .map_err(cmd)?;
                    require(row.contains(graded) && row.contains("Counts"), || {
                        format!("the history row says {row:?}")
                    })
                }
            },
        )
        .await?;
        Ok(format!(
            "a student submits in the browser, watches it grade live, and sees {got}/{got} in results and history"
        ))
    })
}

/// pedagog-pytest 3's nested parts, end to end. A sign error in the buggy
/// submission's null_space() fails "A·v = 0" under every matrix, five levels
/// down. Matrix C's part is hidden until release, so it stays out of the
/// totals (28 of the 32 points) and its failure isn't shown until then.
fn nested_feedback(e: &Env) -> Result<String> {
    let who = student("nested");
    let (_, out) = e.upload(&path(NESTED_EXAMPLE), &["--wait"])?;
    let (dated, dates) = e.prof.says(&[
        "policy", "set", NESTED_ID, "--open", "always", "-c", &e.course,
    ])?;
    require(
        out.contains("validation passed: 34.0 / 32.0") && dated,
        || format!("{out} {dates}"),
    )?;
    let buggy = e.file("nested-buggy");
    copy_dir(&root().join(NESTED_EXAMPLE).join("solution"), &buggy)?;
    replace_in(
        &buggy.join("linalg.py"),
        "v[p] = -r[i][free]",
        "v[p] = r[i][free]",
    )?;
    let (_, out) = e.submit(&who, NESTED_ID, &[&buggy.display().to_string(), "--wait"])?;
    require(out.contains("26.5 / 28 now · 32 points total"), || {
        out.clone()
    })?;
    const HELD: &str = "C (shown when results are released)";
    const FAILED: &str = "A·v isn't zero for vector 1";
    let (_, before) = who.says(&["results", "show", NESTED_ID, "-c", &e.course])?;
    let under_null_space = before
        .lines()
        .skip_while(|l| !l.contains("B (more columns than rows)"))
        .skip_while(|l| !l.contains("Null space"))
        .any(|l| l.contains(FAILED));
    require(
        before.contains("26.5 / 28 now · 32 points total")
            && under_null_space
            && !before.contains(HELD),
        || format!("before release: {before}"),
    )?;

    let course = e.course.clone();
    let page = in_browser("nested-feedback", |c| async move {
        log_in(&c, &who).await?;
        c.goto(&format!(
            "{}/courses/{course}/assignments/{NESTED_ID}",
            base()
        ))
        .await
        .map_err(cmd)?;
        let score = element(&c, Duration::from_secs(60), ".score .big").await?;
        let got = score.text().await.map_err(cmd)?;
        let of = element(&c, Duration::from_secs(5), ".score .of")
            .await?
            .text()
            .await
            .map_err(cmd)?;
        require(got == "26.5" && of.starts_with("/ 28 "), || {
            format!("the score shown is {got} {of}")
        })?;
        // The failing branch is open down to the check; the rest stay closed.
        // Five levels down, a part says its path instead of indenting further
        // (in a closed branch here: it has no failure). Read in one script:
        // the page redraws when its background refetch lands. The parts can
        // render after the score, so read until they show.
        let c = &c;
        let open = until(
            Duration::from_secs(30),
            "the failing branch open down to its check",
            || async move {
                let read = c
                    .execute(
                        r#"const text = (q) => [...document.querySelectorAll(q)].map((e) => e.textContent);
                        return [text("details.sub[open] > summary"),
                                text("details.sub[open] .isteps .msg"),
                                text(".subs.deep .path"),
                                document.body.textContent];"#,
                        vec![],
                    )
                    .await
                    .map_err(cmd)?;
                let texts = |i: usize| -> Vec<String> {
                    read[i]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|t| t.as_str().map(str::to_owned))
                        .collect()
                };
                let (names, messages, paths) = (texts(0), texts(1), texts(2));
                let page = read[3].as_str().unwrap_or_default().to_owned();
                let opened = |name: &str| names.iter().any(|n| n.contains(name));
                let message = messages.first().cloned().unwrap_or_default();
                let path = paths.first().cloned().unwrap_or_default();
                require(
                    opened("Null space")
                        && opened("A·v = 0 for each vector")
                        && !opened("Column space")
                        && message.contains(FAILED)
                        && path.contains("Column space › The basis spans col(A)")
                        && !page.contains(HELD),
                    || format!("open: {names:?}; message: {message:?}; path: {path:?}"),
                )?;
                Ok(names.len())
            },
        )
        .await?;
        Ok(format!("{open} open rows"))
    })?;

    let (released, out) = e
        .prof
        .says(&["results", "release", NESTED_ID, "-c", &e.course])?;
    require(released, || out.clone())?;
    let who = student("nested");
    let (_, after) = who.says(&["results", "show", NESTED_ID, "-c", &e.course])?;
    require(after.contains("29.5 / 32") && after.contains(HELD), || {
        format!("after release: {after}")
    })?;
    Ok(format!(
        "nested parts validate (34/32 with extra credit); a failure five levels down reaches hammer and the page ({page}); a part hidden until release stays out of the totals (26.5/28), then joins them (29.5/32)"
    ))
}

/// The staff checks' assignment: the upload example under another id, so its
/// builds don't disturb the upload lane's.
const STAFF_ID: &str = "linked-list-staff";

/// A copy of the upload example as `STAFF_ID`, in a folder named for it.
fn staff_copy(e: &Env) -> Result<PathBuf> {
    let dir = e.file(STAFF_ID);
    if !dir.exists() {
        copy_dir(&root().join(UPLOAD_EXAMPLE), &dir)?;
        replace_in(
            &dir.join("assignment.yml"),
            &format!("id: {UPLOAD_ID}"),
            &format!("id: {STAFF_ID}"),
        )?;
    }
    Ok(dir)
}

fn staff_builds(e: &Env) -> Result<Vec<i64>> {
    let ids = sql(&format!(
        "SELECT b.id FROM assignment_builds b JOIN assignments a ON a.id = b.assignment_id
          WHERE a.course_id = '{}' AND a.slug = '{STAFF_ID}' ORDER BY b.id",
        e.course
    ))?;
    Ok(ids.lines().filter_map(|l| l.trim().parse().ok()).collect())
}

fn staff_current(e: &Env) -> Result<Option<i64>> {
    Ok(sql(&format!(
        "SELECT current_build_id FROM assignments WHERE course_id = '{}' AND slug = '{STAFF_ID}'",
        e.course
    ))?
    .trim()
    .parse()
    .ok())
}

/// An instructor uploads an assignment in the browser (an archive with the
/// folder inside), follows its build live to current, and opens its page.
fn staff_web_upload(e: &Env) -> Result<String> {
    staff_copy(e)?;
    let archive = e.file(&format!("{STAFF_ID}.tar.gz"));
    ok(std::process::Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(e.work.as_path())
        .arg(STAFF_ID))?;
    let (course, prof) = (e.course.clone(), Persona::new("prof", &e.prof.email));
    let archive = archive.display().to_string();
    in_browser("staff-upload", |c| async move {
        log_in(&c, &prof).await?;
        c.goto(&format!("{}/courses/{course}/upload", base()))
            .await
            .map_err(cmd)?;
        element(&c, Duration::from_secs(30), "input[accept]")
            .await?
            .send_keys(&archive)
            .await
            .map_err(cmd)?;
        element(
            &c,
            Duration::from_secs(10),
            "button[type=submit]:not([disabled])",
        )
        .await?
        .click()
        .await
        .map_err(cmd)?;
        let started = element(&c, Duration::from_secs(60), "#pr-h")
            .await?
            .text()
            .await
            .map_err(cmd)?;
        let build = first_number_after(&started, "Build")
            .ok_or_else(|| format!("the upload page says {started:?}"))?
            .to_owned();
        // Built, validated and current, live: the last step is done.
        element(&c, Duration::from_secs(900), ".steps li:last-child.done").await?;
        c.goto(&format!(
            "{}/courses/{course}/assignments/{STAFF_ID}/builds/{build}",
            base()
        ))
        .await
        .map_err(cmd)?;
        let kv = element(&c, Duration::from_secs(30), "dl.kv")
            .await?
            .text()
            .await
            .map_err(cmd)?;
        require(kv.contains(&prof.email), || {
            format!("the build page doesn't say who uploaded: {kv:?}")
        })?;
        page_has(
            &c,
            Duration::from_secs(30),
            &["Build log ·", "Validation log ·", "As expected"],
        )
        .await
        .map_err(|x| format!("the build page lacks its logs or the reference results: {x}"))?;
        Ok(format!(
            "an instructor uploads an archive in the browser; build {build} goes current live; its page has who, both logs and the reference results"
        ))
    })
}

/// An instructor makes the earlier build current in the browser, then one
/// whose image was cleaned up, which is built again and becomes current.
fn staff_make_current(e: &Env) -> Result<String> {
    let dir = staff_copy(e)?;
    let (_, out) = e.upload(&dir.display().to_string(), &["--wait"])?;
    require(out.contains("validation passed"), || out.clone())?;
    let builds = staff_builds(e)?;
    let (first, second) = match builds.as_slice() {
        [.., a, b] => (*a, *b),
        _ => return Err(format!("expected two builds, got {builds:?}")),
    };
    require(staff_current(e)? == Some(second), || {
        format!("build {second} should be current after the second upload")
    })?;
    let make = |build: i64| {
        let (course, prof) = (e.course.clone(), Persona::new("prof", &e.prof.email));
        move |c: fantoccini::Client| async move {
            log_in(&c, &prof).await?;
            c.goto(&format!(
                "{}/courses/{course}/assignments/{STAFF_ID}",
                base()
            ))
            .await
            .map_err(cmd)?;
            c.wait()
                .at_most(Duration::from_secs(30))
                .for_element(fantoccini::Locator::XPath(&format!(
                    "//tr[.//a[text()='build {build}']]//button"
                )))
                .await
                .map_err(|x| format!("waiting for build {build}'s make current button: {x}"))?
                .click()
                .await
                .map_err(cmd)?;
            element(&c, Duration::from_secs(10), ".dialog-f .btn-primary")
                .await?
                .click()
                .await
                .map_err(cmd)?;
            element(&c, Duration::from_secs(60), ".dialog-b [role=status]")
                .await?
                .text()
                .await
                .map_err(cmd)
        }
    };
    let said = in_browser("staff-make-current", make(first))?;
    require(
        said.contains(&format!("Build {first} is current now")),
        || said.clone(),
    )?;
    require(staff_current(e)? == Some(first), || {
        format!("build {first} isn't current: {:?}", staff_current(e))
    })?;

    // As if the nightly cleanup deleted build `second`'s image.
    sql(&format!(
        "UPDATE assignment_builds SET image_deleted_at = now() WHERE id = {second}"
    ))?;
    let said = in_browser("staff-rebuild", make(second))?;
    let rebuild: i64 = first_number_after(&said, "as build")
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| format!("the dialog says {said:?}"))?;
    let became = wait_for(Duration::from_secs(900), || {
        staff_current(e).ok().flatten() == Some(rebuild)
    });
    let of = sql(&format!(
        "SELECT rebuild_of FROM assignment_builds WHERE id = {rebuild}"
    ))?;
    require(became && of.trim() == second.to_string(), || {
        format!("rebuild {rebuild} (of {of}) didn't become current")
    })?;
    Ok(format!(
        "build {first} made current in the browser; build {second}, its image gone, rebuilt as {rebuild} and current"
    ))
}

/// An instructor opens the Results tab, keeps only late submissions, and
/// opens the late student's peek.
fn web_results(e: &Env) -> Result<String> {
    let (course, prof) = (e.course.clone(), Persona::new("prof", &e.prof.email));
    let late = student("late").email;
    // Lateness follows the current dates: everything so far arrived after this due.
    e.prof.says(&[
        "policy",
        "set",
        UPLOAD_ID,
        "--due",
        &at(-1),
        "--late-due",
        &at(1),
        "-c",
        &e.course,
    ])?;
    let said = in_browser("web-results", |c| async move {
        use fantoccini::Locator;
        log_in(&c, &prof).await?;
        c.goto(&format!(
            "{}/courses/{course}/assignments/{UPLOAD_ID}/results",
            base()
        ))
        .await
        .map_err(cmd)?;
        element(&c, Duration::from_secs(30), ".titem").await?;
        let everyone = c.find_all(Locator::Css(".titem")).await.map_err(cmd)?.len();
        element(&c, Duration::from_secs(5), "button[aria-label=Filter]")
            .await?
            .click()
            .await
            .map_err(cmd)?;
        element(&c, Duration::from_secs(5), ".pop-menu input[type=checkbox]")
            .await?
            .click()
            .await
            .map_err(cmd)?;
        // The late row was there before the filter too: wait for the others to go.
        let page = &c;
        let rows = until(Duration::from_secs(10), "only late rows", || async move {
            let rows = page.find_all(Locator::Css(".titem")).await.map_err(cmd)?;
            require(!rows.is_empty(), || "no rows".into())?;
            for r in &rows {
                let text = r.text().await.map_err(cmd)?;
                require(text.contains("late"), || {
                    format!("a row without a late badge: {text}")
                })?;
            }
            Ok(rows)
        })
        .await?;
        let row = c
            .wait()
            .at_most(Duration::from_secs(10))
            .for_element(Locator::XPath(&format!(
                "//button[contains(@class,'titem')][.//*[text()='{late}']]"
            )))
            .await
            .map_err(|x| format!("waiting for {late}'s row among the late: {x}"))?;
        row.click().await.map_err(cmd)?;
        let peek = element(
            &c,
            Duration::from_secs(10),
            ".tri-peek .card-head, .inpeek .card-head",
        )
        .await?
        .text()
        .await
        .map_err(cmd)?;
        require(peek.contains(&late), || format!("the peek shows {peek:?}"))?;
        element(
            &c,
            Duration::from_secs(10),
            &format!("a[href$='/students/{}']", late.replace('@', "%40")),
        )
        .await?;
        Ok(format!(
            "Results lists {everyone} rows; only late keeps {} with {late}; its peek opens",
            rows.len()
        ))
    });
    e.prof.says(&[
        "policy",
        "clear",
        UPLOAD_ID,
        "--due",
        "--late-due",
        "-c",
        &e.course,
    ])?;
    said
}

/// An instructor, on the late student's page: makes the earlier submission
/// count, undoes it, puts the counting one's time back to its arrival, and
/// reads both in the History.
fn web_student(e: &Env) -> Result<String> {
    let (course, prof) = (e.course.clone(), Persona::new("prof", &e.prof.email));
    // Two fresh submissions on the current build, so the earlier one isn't outdated.
    let sol = solution(e);
    for _ in 0..2 {
        e.submit(&student("late"), UPLOAD_ID, &[&sol, "--wait"])?;
    }
    let late = student("late").email;
    in_browser("web-student", |c| async move {
        use fantoccini::Locator;
        log_in(&c, &prof).await?;
        let page = format!(
            "{}/courses/{course}/assignments/{UPLOAD_ID}/students/{}",
            base(),
            late.replace('@', "%40")
        );
        c.goto(&page).await.map_err(cmd)?;
        let click = |css: &'static str| {
            let c = c.clone();
            async move {
                element(&c, Duration::from_secs(30), css)
                    .await?
                    .click()
                    .await
                    .map_err(cmd)
            }
        };
        click(".picker").await?;
        click(".pick-menu .srow:not(.on)").await?;
        click("button[aria-label='Make this submission count']").await?;
        let said = element(&c, Duration::from_secs(30), ".alert[role=status]")
            .await?
            .text()
            .await
            .map_err(cmd)?;
        require(said.contains("It counts now"), || {
            format!("activating said {said:?}")
        })?;
        click(".alert[role=status] button").await?;
        c.wait()
            .at_most(Duration::from_secs(30))
            .for_element(Locator::XPath("//*[@role='status'][contains(., 'Undone')]"))
            .await
            .map_err(|x| format!("waiting for the undo: {x}"))?;

        c.goto(&page).await.map_err(cmd)?;
        click("button[aria-label='Change counted time']").await?;
        click(".dialog-b .btn-ghost").await?;
        let retimed = element(&c, Duration::from_secs(30), ".dialog-b [role=status]")
            .await?
            .text()
            .await
            .map_err(cmd)?;
        require(retimed.contains("It counts at"), || {
            format!("retiming said {retimed:?}")
        })?;
        click(".dialog-f .btn-primary").await?;

        click(".staff-card:last-of-type > summary").await?;
        for line in ["made #", "undid an activation", "counted time"] {
            c.wait()
                .at_most(Duration::from_secs(30))
                .for_element(Locator::XPath(&format!(
                    "//ul[@class='hist-list']/li[contains(., '{line}')]"
                )))
                .await
                .map_err(|x| format!("waiting for {line:?} in the History: {x}"))?;
        }
        Ok("made an earlier submission count in the browser, undid it, moved a counted time back to its arrival; the History lists each".into())
    })
}

/// With Results open, a regrade (from `hammer`) shows as "Regrading" and then
/// as a score again, without the page reloading.
fn web_live(e: &Env) -> Result<String> {
    let (course, prof) = (e.course.clone(), Persona::new("prof", &e.prof.email));
    let late = student("late").email;
    in_browser("web-live", |c| async move {
        use fantoccini::Locator;
        log_in(&c, &prof).await?;
        c.goto(&format!(
            "{}/courses/{course}/assignments/{UPLOAD_ID}/results",
            base()
        ))
        .await
        .map_err(cmd)?;
        element(&c, Duration::from_secs(30), ".titem").await?;
        // Gone if the page reloads.
        c.execute("window.__stayed = true; return null;", vec![])
            .await
            .map_err(cmd)?;
        let row = |extra: &str| {
            format!("//button[contains(@class,'titem')][.//*[text()='{late}']]{extra}")
        };
        let (who, by) = (late.clone(), prof.clone());
        let c2 = course.clone();
        let regraded = blocking(move || {
            by.says(&[
                "regrade", UPLOAD_ID, "--for", &who, "--tell", "never", "-c", &c2,
            ])
        })
        .await?;
        require(regraded.1.contains("queued a regrade"), || {
            format!("regrade: {}", regraded.1)
        })?;
        c.wait()
            .at_most(Duration::from_secs(30))
            .for_element(Locator::XPath(&row("[.//*[contains(., 'Regrading')]]")))
            .await
            .map_err(|x| format!("waiting for the row to say Regrading: {x}"))?;
        c.wait()
            .at_most(Duration::from_secs(180))
            .for_element(Locator::XPath(&row(
                "[not(.//*[contains(., 'Regrading')])][.//*[contains(@class,'tscore')][contains(., '/')]]",
            )))
            .await
            .map_err(|x| format!("waiting for the row's new score: {x}"))?;
        let stayed = c
            .execute("return window.__stayed === true;", vec![])
            .await
            .map_err(cmd)?;
        require(stayed == serde_json::Value::Bool(true), || {
            "the page reloaded".to_owned()
        })?;
        Ok("a regrade showed as Regrading, then as a score, on an open Results tab without a reload".into())
    })
}

/// An instructor imports a roster in the browser (preview, then import), then
/// drops the new student and restores them.
fn web_members(e: &Env) -> Result<String> {
    let (course, prof) = (e.course.clone(), Persona::new("prof", &e.prof.email));
    let newbie = format!("e2e-newbie-{}@{D}", std::process::id());
    let csv = e.file("roster.csv");
    std::fs::write(
        &csv,
        format!(
            "email,name\n{newbie},\"Newman, Bea\"\n{},\n",
            student("good").email
        ),
    )
    .map_err(|x| x.to_string())?;
    let csv = csv.display().to_string();
    in_browser("web-members", |c| async move {
        use fantoccini::Locator;
        log_in(&c, &prof).await?;
        c.goto(&format!("{}/courses/{course}/members", base()))
            .await
            .map_err(cmd)?;
        let click = |css: String| {
            let c = c.clone();
            async move {
                element(&c, Duration::from_secs(30), &css)
                    .await?
                    .click()
                    .await
                    .map_err(cmd)
            }
        };
        let by_text = |text: &'static str| {
            let c = c.clone();
            async move {
                c.wait()
                    .at_most(Duration::from_secs(30))
                    .for_element(Locator::XPath(&format!("//button[contains(., '{text}')]")))
                    .await
                    .map_err(|x| format!("waiting for {text}: {x}"))?
                    .click()
                    .await
                    .map_err(cmd)
            }
        };
        by_text("Import roster").await?;
        element(&c, Duration::from_secs(10), "input[type=file]")
            .await?
            .send_keys(&csv)
            .await
            .map_err(cmd)?;
        by_text("Preview").await?;
        let preview = element(&c, Duration::from_secs(30), ".dialog-b [role=status]")
            .await?
            .text()
            .await
            .map_err(cmd)?;
        require(
            preview.contains("1 person would be added")
                && preview.contains("1 person already enrolled"),
            || format!("the preview says {preview:?}"),
        )?;
        click(".dialog-f .btn-primary".into()).await?;
        c.wait()
            .at_most(Duration::from_secs(30))
            .for_element(Locator::XPath("//*[contains(., 'Imported')]/following-sibling::ul[contains(., '1 person added')] | //ul[@role='status'][contains(., '1 person added')]"))
            .await
            .map_err(|x| format!("waiting for the import's result: {x}"))?;
        by_text("Close").await?;
        c.goto(&format!("{}/courses/{course}/members", base()))
            .await
            .map_err(cmd)?;
        let row = "//button[contains(@class,'mitem')][.//*[contains(., 'Bea Newman')]]".to_owned();
        c.wait()
            .at_most(Duration::from_secs(30))
            .for_element(Locator::XPath(&row))
            .await
            .map_err(|x| format!("waiting for Bea Newman's row: {x}"))?
            .click()
            .await
            .map_err(cmd)?;
        by_text("Drop").await?;
        click(".dialog-f .btn-danger".into()).await?;
        c.wait()
            .at_most(Duration::from_secs(30))
            .for_element(Locator::XPath(
                "//*[@role='status'][contains(., 'Dropped')]",
            ))
            .await
            .map_err(|x| format!("waiting for the drop: {x}"))?;
        click("button[aria-label='Show dropped members']".into()).await?;
        c.wait()
            .at_most(Duration::from_secs(30))
            .for_element(Locator::XPath(&format!(
                "{row}[.//*[contains(., 'dropped')]]"
            )))
            .await
            .map_err(|x| format!("waiting for the dropped badge: {x}"))?;
        by_text("Restore").await?;
        c.wait()
            .at_most(Duration::from_secs(30))
            .for_element(Locator::XPath(
                "//*[@role='status'][contains(., 'Restored')]",
            ))
            .await
            .map_err(|x| format!("waiting for the restore: {x}"))?;
        Ok(format!(
            "imported {newbie} in the browser (preview first), dropped and restored them"
        ))
    })
}

/// An instructor gives the late student a later due date on the Policies tab;
/// after the course's deadline, that student's submission is on time.
/// Opens a Policies popup's line by its name, showing its choices.
async fn row(c: &fantoccini::Client, name: &str) -> Result<()> {
    c.wait()
        .at_most(Duration::from_secs(10))
        .for_element(fantoccini::Locator::XPath(&format!(
            "//*[@role='dialog']//button[contains(@class, 'lrow')][.//span[@class='lrow-name'][contains(., '{name}')]]"
        )))
        .await
        .map_err(|x| format!("waiting for the {name} line: {x}"))?
        .click()
        .await
        .map_err(cmd)
}

fn web_policies(e: &Env) -> Result<String> {
    let late = student("late");
    let sol = solution(e);
    let policy = |args: &[&str]| {
        let mut all = vec!["policy"];
        all.extend_from_slice(args);
        all.extend_from_slice(&["-c", &e.course]);
        e.prof.says(&all)
    };
    let (set, out) = policy(&["set", UPLOAD_ID, "--due", &at(-2), "--late-due", &at(-1)])?;
    require(set, || format!("setting the course's dates: {out}"))?;
    let (course, prof, email) = (
        e.course.clone(),
        Persona::new("prof", &e.prof.email),
        late.email.clone(),
    );
    let said = in_browser("web-policies", |c| async move {
        log_in(&c, &prof).await?;
        c.goto(&format!(
            "{}/courses/{course}/assignments/{UPLOAD_ID}/policies",
            base()
        ))
        .await
        .map_err(cmd)?;
        c.wait()
            .at_most(Duration::from_secs(30))
            .for_element(fantoccini::Locator::XPath(
                "//button[contains(., 'Add a student')]",
            ))
            .await
            .map_err(|x| format!("waiting for Add a student: {x}"))?
            .click()
            .await
            .map_err(cmd)?;
        element(
            &c,
            Duration::from_secs(10),
            ".dialog input[aria-label=Student]",
        )
        .await?
        .send_keys(&email)
        .await
        .map_err(cmd)?;
        c.wait()
            .at_most(Duration::from_secs(10))
            .for_element(fantoccini::Locator::XPath(&format!(
                "//*[@role='dialog']//li[@role='option'][contains(., '{email}')]"
            )))
            .await
            .map_err(|x| format!("waiting for {email} among the students: {x}"))?
            .click()
            .await
            .map_err(cmd)?;
        element(&c, Duration::from_secs(10), ".dialog .picked").await?;
        row(&c, "Due").await?;
        c.wait()
            .at_most(Duration::from_secs(10))
            .for_element(fantoccini::Locator::XPath(
                "//*[@role='radiogroup'][@aria-label='Due']//label[contains(., 'A time')]/input",
            ))
            .await
            .map_err(|x| format!("waiting for Due's choices: {x}"))?
            .click()
            .await
            .map_err(cmd)?;
        element(&c, Duration::from_secs(10), "input[aria-label='Due: time']").await?;
        c.execute(
            "const d = new Date(Date.now() + 86400000), p = n => String(n).padStart(2, '0');
             const i = document.querySelector(\"input[aria-label='Due: time']\");
             i.value = `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}`;
             i.dispatchEvent(new Event('input', { bubbles: true })); return null;",
            vec![],
        )
        .await
        .map_err(cmd)?;
        row(&c, "Late until").await?;
        element(
            &c,
            Duration::from_secs(10),
            "input[aria-label='Late until: time']",
        )
        .await?;
        element(&c, Duration::from_secs(10), ".dialog-f .btn-primary")
            .await?
            .click()
            .await
            .map_err(cmd)?;
        element(&c, Duration::from_secs(30), ".dialog-b [role=status]")
            .await?
            .text()
            .await
            .map_err(cmd)
    });
    let result = said.and_then(|said| {
        require(said.contains("has their own policy now"), || {
            format!("the popup said {said:?}")
        })?;
        let (_, out) = e.submit(&late, UPLOAD_ID, &[&sol])?;
        require(
            !out.contains("late by") && !flat(&out).contains("deadline has passed"),
            || format!("with their own date: {out}"),
        )
    });
    policy(&["clear", UPLOAD_ID, "--for", &late.email])?;
    policy(&["clear", UPLOAD_ID, "--due", "--late-due"])?;
    result?;
    Ok("gave a student a later due date on the Policies tab; past the course's deadline, their submission was on time".into())
}

/// Staff follow a real build's log: lines arrive while it's still running,
/// the stream ends with the phase, and the stored log is the same log;
/// `upload --wait --logs` prints each phase's lines.
fn build_log_streams(e: &Env) -> Result<String> {
    use std::io::BufRead;
    const ID: &str = "live-logs";
    let dir = e.file(ID);
    copy_dir(&root().join(UPLOAD_EXAMPLE), &dir)?;
    replace_in(
        &dir.join("assignment.yml"),
        &format!("id: {UPLOAD_ID}"),
        &format!("id: {ID}"),
    )?;
    let dir = dir.display().to_string();
    let (_, out) = e.upload(&dir, &[])?;
    let build = first_number_after(&out, "build ")
        .ok_or_else(|| format!("no build: {out}"))?
        .to_owned();
    let status = || {
        sql(&format!(
            "SELECT build_status FROM assignment_builds WHERE id = {build}"
        ))
        .unwrap_or_default()
    };

    let mut follow = e
        .prof
        .hammer(&["builds", "log", ID, &build, "-c", &e.course, "--follow"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|x| x.to_string())?;
    let stdout = follow.stdout.take().ok_or("no stdout")?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout)
            .lines()
            .map_while(|l| l.ok())
        {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let first = rx
        .recv_timeout(Duration::from_secs(300))
        .map_err(|_| "no line within 5 minutes".to_owned())?;
    let while_first = status();
    let mut lines = vec![first];
    while let Ok(line) = rx.recv_timeout(Duration::from_secs(900)) {
        lines.push(line);
    }
    let ended = follow.wait_with_output().map_err(|x| x.to_string())?;
    require(ended.status.success(), || {
        format!(
            "following failed: {}",
            String::from_utf8_lossy(&ended.stderr)
        )
    })?;
    require(while_first == "running", || {
        format!("the first line came when the build was '{while_first}'")
    })?;
    wait_for(Duration::from_secs(120), || status() != "running");
    let after = status();
    require(after == "succeeded", || {
        format!("the build is '{after}' after its log ended")
    })?;
    let (stored_ok, stored) = e
        .prof
        .says(&["builds", "log", ID, &build, "-c", &e.course])?;
    require(
        stored_ok && stored.lines().next() == Some(lines[0].as_str()),
        || format!("the stored log doesn't start like the followed one: {stored}"),
    )?;
    // Kaniko colours its log; piped, hammer prints it without the codes.
    require(
        !stored.contains('\u{1b}') && !lines.iter().any(|l| l.contains('\u{1b}')),
        || format!("colour codes in a piped log: {stored}"),
    )?;
    require(stored.lines().count() == lines.len(), || {
        format!(
            "followed {} lines, stored {}",
            lines.len(),
            stored.lines().count()
        )
    })?;

    let (passed, out) = e.upload(&dir, &["--wait", "--logs"])?;
    let again = first_number_after(&out, "build ").unwrap_or_default();
    let (_, log) = e
        .prof
        .says(&["builds", "log", ID, again, "-c", &e.course])?;
    let (_, validation) = e.prof.says(&[
        "builds",
        "log",
        ID,
        again,
        "-c",
        &e.course,
        "--phase",
        "validation",
    ])?;
    let shows = |log: &str| log.lines().next().is_some_and(|l| out.contains(l));
    require(passed && shows(&log) && shows(&validation), || {
        format!("--logs didn't print both phases' logs: {out}")
    })?;
    Ok(format!(
        "build {build}'s {} log lines followed live (the first while it ran); --wait --logs printed build {again}'s",
        lines.len()
    ))
}

type Check = fn(&Env) -> Result<String>;

/// A check: what it builds on, its lane (checks in a lane share state, such as
/// an assignment's dates, so they run in order; lanes run side by side), and
/// whether it must run alone (it restarts jobs, or measures the cluster).
struct Spec {
    name: &'static str,
    check: Check,
    needs: &'static [&'static str],
    lane: &'static str,
    alone: bool,
}

const fn spec(
    name: &'static str,
    check: Check,
    needs: &'static [&'static str],
    lane: &'static str,
) -> Spec {
    Spec {
        name,
        check,
        needs,
        lane,
        alone: false,
    }
}

const fn alone(
    name: &'static str,
    check: Check,
    needs: &'static [&'static str],
    lane: &'static str,
) -> Spec {
    Spec {
        alone: true,
        ..spec(name, check, needs, lane)
    }
}

const WORKSPACE: &str = "workspace";
const NETWORK: &str = "network";
const UPLOAD: &str = "upload";
const BROWSER: &str = "browser";
const STAFF: &str = "staff";
const NESTED: &str = "nested";
const SESSIONS: &str = "sessions";
const LOGS: &str = "logs";

const CHECKS: &[Spec] = &[
    spec("example_validates", example_validates, &[], WORKSPACE),
    spec(
        "session_image_has_no_grading_files",
        session_image_has_no_grading_files,
        &["example_validates"],
        WORKSPACE,
    ),
    spec(
        "reupload_rebuilds",
        reupload_rebuilds,
        &["example_validates"],
        WORKSPACE,
    ),
    spec(
        "buggy_solution_fails",
        buggy_solution_fails,
        &["example_validates"],
        WORKSPACE,
    ),
    spec(
        "newer_upload_supersedes",
        newer_upload_supersedes,
        &["example_validates"],
        WORKSPACE,
    ),
    alone(
        "build_resumes_after_restart",
        build_resumes_after_restart,
        &["newer_upload_supersedes"],
        WORKSPACE,
    ),
    spec("egress_deny", egress_deny, &[], NETWORK),
    spec("egress_allow", egress_allow, &[], NETWORK),
    spec("session_route", session_route, &[], SESSIONS),
    spec(
        "session_namespace_closed",
        session_namespace_closed,
        &[],
        SESSIONS,
    ),
    spec(
        "session_runs_out",
        session_runs_out,
        &["example_validates"],
        SESSIONS,
    ),
    spec(
        "session_refills_from_checkpoint",
        session_refills_from_checkpoint,
        &["example_validates"],
        SESSIONS,
    ),
    spec(
        "session_idle_checkpoints",
        session_idle_checkpoints,
        &["example_validates"],
        SESSIONS,
    ),
    alone(
        "reused_attempt_id_gets_a_new_volume",
        reused_attempt_id_gets_a_new_volume,
        &["example_validates"],
        SESSIONS,
    ),
    spec(
        "terminals_are_recorded",
        terminals_are_recorded,
        &["example_validates"],
        SESSIONS,
    ),
    spec(
        "terminal_record_survives_a_killed_pod",
        terminal_record_survives_a_killed_pod,
        &["example_validates"],
        SESSIONS,
    ),
    spec(
        "terminal_records_off_records_nothing",
        terminal_records_off_records_nothing,
        &["example_validates"],
        SESSIONS,
    ),
    spec(
        "session_from_browser",
        session_from_browser,
        &["example_validates"],
        SESSIONS,
    ),
    spec(
        "session_submits_and_grades",
        session_submits_and_grades,
        &["example_validates"],
        SESSIONS,
    ),
    spec(
        "session_command_submits_and_watches",
        session_command_submits_and_watches,
        &["example_validates"],
        SESSIONS,
    ),
    spec(
        "upload_example_validates",
        upload_example_validates,
        &[],
        UPLOAD,
    ),
    spec(
        "ingredients_come_from_garage",
        ingredients_come_from_garage,
        &["upload_example_validates"],
        UPLOAD,
    ),
    spec(
        "submissions_are_graded",
        submissions_are_graded,
        &["upload_example_validates"],
        UPLOAD,
    ),
    spec(
        "errors_are_sanitized",
        errors_are_sanitized,
        &["submissions_are_graded"],
        UPLOAD,
    ),
    spec(
        "downloads_are_dated",
        downloads_are_dated,
        &["submissions_are_graded"],
        UPLOAD,
    ),
    spec(
        "finder_zip_is_cleaned",
        finder_zip_is_cleaned,
        &["upload_example_validates"],
        UPLOAD,
    ),
    spec(
        "refusals",
        refusals,
        &["example_validates", "upload_example_validates"],
        UPLOAD,
    ),
    alone(
        "burst_respects_the_quota",
        burst_respects_the_quota,
        &["upload_example_validates"],
        UPLOAD,
    ),
    spec("roles", roles, &["submissions_are_graded"], UPLOAD),
    spec(
        "late_closed_and_on_behalf",
        late_closed_and_on_behalf,
        &["upload_example_validates"],
        UPLOAD,
    ),
    spec(
        "own_policy",
        own_policy,
        &["late_closed_and_on_behalf"],
        UPLOAD,
    ),
    spec(
        "highest_of_three",
        highest_of_three,
        &["submissions_are_graded"],
        UPLOAD,
    ),
    spec(
        "regrade_and_notice",
        regrade_and_notice,
        &["submissions_are_graded"],
        UPLOAD,
    ),
    spec(
        "visibility_and_release",
        visibility_and_release,
        &["regrade_and_notice"],
        UPLOAD,
    ),
    spec(
        "activation",
        activation,
        &["submissions_are_graded"],
        UPLOAD,
    ),
    spec(
        "class_download_and_export",
        class_download_and_export,
        &["submissions_are_graded"],
        UPLOAD,
    ),
    spec(
        "staff_hear_activations",
        staff_hear_activations,
        &["activation"],
        UPLOAD,
    ),
    spec(
        "outdated_and_regrade_one",
        outdated_and_regrade_one,
        &["visibility_and_release", "activation"],
        UPLOAD,
    ),
    spec(
        "sent_for_earlier_counts",
        sent_for_earlier_counts,
        &["outdated_and_regrade_one"],
        UPLOAD,
    ),
    spec(
        "web_submit",
        web_submit,
        &["upload_example_validates"],
        UPLOAD,
    ),
    spec(
        "web_results",
        web_results,
        &["late_closed_and_on_behalf", "submissions_are_graded"],
        UPLOAD,
    ),
    spec(
        "web_student",
        web_student,
        &["late_closed_and_on_behalf", "web_results"],
        UPLOAD,
    ),
    spec("web_live", web_live, &["web_student"], UPLOAD),
    spec(
        "web_policies",
        web_policies,
        &["late_closed_and_on_behalf"],
        UPLOAD,
    ),
    spec(
        "web_login",
        web_login,
        &["upload_example_validates"],
        BROWSER,
    ),
    spec("web_members", web_members, &[], BROWSER),
    spec("nested_feedback", nested_feedback, &[], NESTED),
    spec("build_log_streams", build_log_streams, &[], LOGS),
    spec("staff_web_upload", staff_web_upload, &[], STAFF),
    spec(
        "staff_make_current",
        staff_make_current,
        &["staff_web_upload"],
        STAFF,
    ),
];

/// Where failed checks leave their evidence, a directory each.
const ARTIFACTS: &str = "target/e2e-artifacts";

/// The namespaces whose pods and events a failed check's evidence takes in.
const EVIDENCE_NAMESPACES: [&str; 4] = [
    "pedagog-system",
    "pedagog-builds",
    "pedagog-grading",
    SESSIONS_NS,
];

thread_local! {
    /// The check running on this thread (each lane is a thread).
    static CHECK: std::cell::RefCell<Option<&'static str>> = const { std::cell::RefCell::new(None) };
}

/// The running check's evidence directory, made if needed.
fn evidence_dir() -> Option<PathBuf> {
    let check = CHECK.with(|c| *c.borrow())?;
    let dir = root().join(ARTIFACTS).join(check);
    match std::fs::create_dir_all(&dir) {
        Ok(()) => Some(dir),
        Err(x) => {
            eprintln!("warning: no evidence directory {}: {x}", dir.display());
            None
        }
    }
}

/// Evidence is best effort: a failure to keep some is a warning.
fn keep<T>(dir: &Path, what: &str, done: std::io::Result<T>) {
    if let Err(x) = done {
        eprintln!("warning: couldn't keep {what} in {}: {x}", dir.display());
    }
}

/// What the cluster did while a check ran (it started at `since`, `took`
/// ago): the api's and jobs' logs, the logs of pods made since, and events.
fn cluster_evidence(dir: &Path, since: &str, took: Duration) {
    let secs = format!("--since={}s", took.as_secs() + 30);
    let save = |file: &str, args: &[&str]| {
        let text = match run(&mut kubectl(args)) {
            Ok(out) => format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
            Err(x) => x,
        };
        keep(dir, file, std::fs::write(dir.join(file), text));
    };
    save(
        "api.log",
        &["-n", "pedagog-system", "logs", "deploy/pedagog-api", &secs],
    );
    save(
        "jobs.log",
        &["-n", "pedagog-builds", "logs", "deploy/pedagog-jobs", &secs],
    );
    for ns in EVIDENCE_NAMESPACES {
        save(
            &format!("events-{ns}.txt"),
            &["-n", ns, "get", "events", "--sort-by=.lastTimestamp"],
        );
        let pods = ok(&mut kubectl(&[
            "-n",
            ns,
            "get",
            "pods",
            "-o",
            "jsonpath={range .items[*]}{.metadata.name} {.metadata.creationTimestamp}{\"\\n\"}{end}",
        ]))
        .unwrap_or_default();
        for pod in made_since(&pods, since) {
            save(
                &format!("pod-{ns}-{pod}.log"),
                &["-n", ns, "logs", pod, "--all-containers", "--tail=500"],
            );
        }
    }
}

/// Run the chosen checks, lanes side by side; print each with its time.
fn run_checks(
    e: &Env,
    chosen: &[&str],
    already: &[&'static str],
) -> Vec<(&'static str, Outcome, Duration)> {
    let scheduler = Scheduler::default();
    for name in already {
        scheduler.finish(name, Outcome::Passed);
    }
    let chosen: Vec<&str> = chosen
        .iter()
        .copied()
        .filter(|c| !already.contains(c))
        .collect();
    let chosen = chosen.as_slice();
    let mut lanes: Vec<&str> = Vec::new();
    for c in CHECKS.iter().filter(|c| chosen.contains(&c.name)) {
        if !lanes.contains(&c.lane) {
            lanes.push(c.lane);
        }
    }
    let results = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for lane in lanes {
            let (scheduler, results) = (&scheduler, &results);
            scope.spawn(move || {
                for c in CHECKS
                    .iter()
                    .filter(|c| c.lane == lane && chosen.contains(&c.name))
                {
                    if !scheduler.prerequisites_passed(c.needs) {
                        println!("SKIP  {}: a check it builds on didn't pass", c.name);
                        scheduler.finish(c.name, Outcome::Skipped);
                        results.lock().unwrap_or_else(|p| p.into_inner()).push((
                            c.name,
                            Outcome::Skipped,
                            Duration::ZERO,
                        ));
                        continue;
                    }
                    scheduler.enter(c.alone);
                    let started = Instant::now();
                    let since = at(0);
                    CHECK.with(|now| *now.borrow_mut() = Some(c.name));
                    let outcome = (c.check)(e);
                    let took = started.elapsed();
                    if outcome.is_err()
                        && let Some(dir) = evidence_dir()
                    {
                        cluster_evidence(&dir, &since, took);
                    }
                    CHECK.with(|now| *now.borrow_mut() = None);
                    scheduler.leave(c.alone);
                    let outcome = match outcome {
                        Ok(what) => {
                            println!("PASS  {} ({:.0}s): {what}", c.name, took.as_secs_f64());
                            Outcome::Passed
                        }
                        Err(why) => {
                            println!("FAIL  {} ({:.0}s): {why}", c.name, took.as_secs_f64());
                            Outcome::Failed
                        }
                    };
                    scheduler.finish(c.name, outcome);
                    results
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push((c.name, outcome, took));
                }
            });
        }
    });
    results.into_inner().unwrap_or_else(|p| p.into_inner())
}

/// The last run's course and the checks it passed, for `--reuse`.
const LAST_RUN: &str = "target/e2e-last-run";

/// `course` on the first line, then the checks that passed.
fn last_run(text: &str) -> (String, Vec<String>) {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let course = lines.next().unwrap_or_default().to_owned();
    (course, lines.map(str::to_owned).collect())
}

/// The checks a filter names (without what they build on).
fn selected_by_name(filters: &[String]) -> Vec<&'static str> {
    CHECKS
        .iter()
        .map(|c| c.name)
        .filter(|name| filters.is_empty() || filters.iter().any(|f| name.contains(f.as_str())))
        .collect()
}

/// The checks to run: those matching a filter (all without one), and what
/// they build on.
fn selected(filters: &[String]) -> Vec<&'static str> {
    let mut chosen: Vec<&str> = CHECKS
        .iter()
        .map(|c| c.name)
        .filter(|name| filters.is_empty() || filters.iter().any(|f| name.contains(f.as_str())))
        .collect();
    let mut i = 0;
    while i < chosen.len() {
        let needs = CHECKS
            .iter()
            .find(|c| c.name == chosen[i])
            .map_or(&[][..], |c| c.needs);
        for need in needs {
            if !chosen.contains(need) {
                chosen.push(need);
            }
        }
        i += 1;
    }
    chosen
}

fn main() -> ExitCode {
    if std::env::var_os("PEDAGOG_E2E").is_none() {
        eprintln!("kind e2e skipped: run `cargo xtask e2e` against the kind cluster");
        return ExitCode::SUCCESS;
    }
    let filters: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .collect();
    let chosen = selected(&filters);
    // `--reuse`: the last run's course, and the checks it passed count as done
    // unless a filter names them.
    let reuse = std::env::var_os("PEDAGOG_E2E_REUSE").is_some();
    let last = std::fs::read_to_string(root().join(LAST_RUN))
        .ok()
        .filter(|_| reuse);
    let (course, before) = match last.as_deref().map(last_run) {
        Some((c, passed)) => (Some(c), passed),
        None => (None, vec![]),
    };
    let named = selected_by_name(&filters);
    let already: Vec<&'static str> = CHECKS
        .iter()
        .map(|c| c.name)
        .filter(|n| chosen.contains(n) && before.contains(&n.to_string()) && !named.contains(n))
        .collect();
    if !already.is_empty() {
        println!("reusing {} passed check(s)", already.len());
    }
    let e = match Env::setup(course.clone()) {
        Ok(e) => e,
        Err(why) => {
            println!("FAIL  setup: {why}");
            return ExitCode::FAILURE;
        }
    };
    let started = Instant::now();
    if course.is_none() {
        match personas(&e) {
            Ok(what) => println!("PASS  personas: {what}"),
            Err(why) => {
                println!("FAIL  personas: {why}");
                return ExitCode::FAILURE;
            }
        }
    }
    // This run's evidence only.
    let _ = std::fs::remove_dir_all(root().join(ARTIFACTS));
    let results = run_checks(&e, &chosen, &already);
    let mut passed: Vec<String> = before;
    for (name, outcome, _) in &results {
        passed.retain(|p| p != name);
        if *outcome == Outcome::Passed {
            passed.push((*name).to_owned());
        }
    }
    let _ = std::fs::write(
        root().join(LAST_RUN),
        format!("{}\n{}\n", e.course, passed.join("\n")),
    );
    let failed = results
        .iter()
        .filter(|(_, o, _)| *o == Outcome::Failed)
        .count();
    let skipped = results
        .iter()
        .filter(|(_, o, _)| *o == Outcome::Skipped)
        .count();
    let mut slowest: Vec<_> = results.iter().filter(|(_, _, t)| !t.is_zero()).collect();
    slowest.sort_by_key(|(_, _, t)| std::cmp::Reverse(*t));
    println!();
    println!(
        "took {:.0}s; slowest: {}",
        started.elapsed().as_secs_f64(),
        slowest
            .iter()
            .take(5)
            .map(|(n, _, t)| format!("{n} {:.0}s", t.as_secs_f64()))
            .collect::<Vec<_>>()
            .join(", ")
    );
    if skipped > 0 {
        println!("{skipped} check(s) skipped: something they build on failed");
    }
    println!();
    if failed == 0 {
        println!("all checks passed");
        ExitCode::SUCCESS
    } else {
        println!("{failed} check(s) failed");
        ExitCode::FAILURE
    }
}
