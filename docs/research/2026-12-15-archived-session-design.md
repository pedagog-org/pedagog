# What the archived session design settled, against main

Research for [#113](https://github.com/pedagog-org/pedagog/issues/113) (map
[#112](https://github.com/pedagog-org/pedagog/issues/112)). Facts only: each topic says what the
archive decided, what main says, and whether it still fits pedagog on Kubernetes (kind first,
Traefik, Garage, NetworkPolicy). Verdicts are **still fits**, **superseded** or **open**. No
design proposals.

## Sources

- **Archive:** tag `archive/m1-code-server` (head `b020879`, 2026-06-24), Nomad + rootless
  Podman + Wolfi. Read with `git show archive/m1-code-server:<path>`.
  - `docs/01-prompt-exam-system-overview.md`, `docs/02-design-exam-system.md` (`42d1d1d`,
    reconciled in `edd3500` and `d81001c`).
  - `docs/03-prompt-base-image-daemon.md` (`edd3500`), `docs/07-design-first-steps.md`
    (`0ed7dfa`, results added through `6df017c`).
  - `docs/08-design-dynamic-routing.md` (`d81001c`, `01cb165`).
  - `docs/09-design-cli-manifest-daemon.md` (`d1d3851`).
  - Proof of concept: `deploy/nomad/codebox.nomad.hcl`, `deploy/traefik/{traefik,dynamic}.yml`
    (`6e44533`, `01cb165`, `a6b9f8d`); `images/base/Containerfile` and
    `images/base/rootfs/etc/{runit/boot,runit/1,service/code-server/run}` (`d020074`,
    `5e89408`, `6df017c`, `cf7eec3`, `3698710`, `4e17b21`); `crates/pedagog-daemon/src/main.rs`.
- **Main** at `d92807d` (2026-12-13):
  - `docs/ARCHITECTURE.md` (System Overview, YAML Schema, Network, Assignment Updates,
    Container Lifecycle, SEB Integration, Auth, Infrastructure);
  - `docs/notes/session-identity.md`, `docs/notes/session-routing.md`,
    `docs/notes/code-server.md`, `docs/notes/code-server-image-hardening.md`;
  - `docs/plans/2026-10-13-design-doc-v2.md` §1;
  - `crates/core/src/recipe/policy.rs`, `crates/core/src/recipe/platform.rs`,
    `crates/jobs/src/submissions.rs`, `crates/daemon/src/main.rs`, `crates/k8s/src/lib.rs`,
    `crates/api/src/http.rs`, `crates/store/migrations/0006_accounts.up.sql`;
  - `deploy/base/traefik/deployment.yaml`, `deploy/overlays/{kind,dev,prod}/storage-class.yaml`,
    `deploy/overlays/kind/patches/no-api-ingress.yaml`.
- **Open PR [#108](https://github.com/pedagog-org/pedagog/pull/108)** (`feat/student-dates`,
  head `86ab636`): `crates/api/src/student_dates.rs` and its `policy.rs`. Not on main.
- **Recipes** submodule pinned at `799ffa7`: `platforms/ubuntu-22/workspace.yaml` (the only
  workspace platform).

## Summary

| Topic | Archive | Main | Verdict |
| --- | --- | --- | --- |
| Window and time limit | Window (`open_at`/`close_at`) plus a default time limit; per-session `deadline` | Dates only (`open`, `due`, `late_due`); no time-limit field | Still fits; how they combine is open |
| Starting | Lazy start at login; one active session per student across all assignments | "Student clicks start"; no rule on concurrent sessions | Partly fits; the herd and the one-session rule are open |
| Expiry and auto-submit | Server reaper; final archive; auto-submit only if no explicit submission | Expiry always snapshots and tests; latest submission counts | Archive rule still fits; ARCHITECTURE contradicts it |
| Extra time and live changes | Multiplier or fixed length per student; live grant pushed to the container | Students' own dates (PR #108); nothing live | Still fits; the mechanism is open |
| Reconnects and crashes | Container keeps running; heartbeat; restart on same volume, else restore archive | Same reconnect; reschedule on NFS | Reconnect fits; crash path depends on storage, open |
| Autosave and snapshots | restic every ~2 min + submit + disconnect + deadline, keep-last-1, to S3 | None; Garage (S3) exists; no editor autosave setting | Open |
| Routing | `/s/<id>/`, stripPrefix, add-slash, WebSockets: proven on Traefik 3.1 + Nomad | Notes keep the gotchas; Traefik runs only the Ingress provider | Behaviour fits; the Nomad mechanism is superseded |
| Session identity and tokens | Public `session_id` + secret container token, both directions | Notes keep the split; "session" already names login sessions | Still fits; naming collision is open |
| The daemon | runit PID 1, trusted `pedagog` uid, socket, heartbeat, control endpoint, teardown; never built | `fn main() {}`; image runs as `student` with no supervisor | Open (the map's "not yet specified") |
| Network lockdown | In-container nftables by uid; daemon the only egress | NetworkPolicy per pod (design-doc-v2 §1) | Archive mechanism superseded |
| Grading after | No automated grading in v1; grade the last explicit submission | Grading Jobs exist; workspace submissions refused | Rule fits; grading path open |

---

## 1. Window and time limit

- **Archive decided:**
  - An assignment has a default time limit and an exam window `open_at`/`close_at`
    (`docs/02-design-exam-system.md` §5.3, `42d1d1d`).
  - Each session stores `start_at` and `deadline` "(after accommodations)" (§5.3).
  - The deadline is computed when the session is created, at login, before the container
    starts (§7.1 sequence: "apply accommodation → deadline · create session").
  - The time limit is post-build data on the control-plane record, not in the image manifest
    (`docs/03-prompt-base-image-daemon.md`, "Manifest restructured", `edd3500`).
  - Not settled: whether `close_at` caps a session that starts late (a student starting 30
    minutes before `close_at` with a 2-hour limit). No rule is written.
  - Not settled: whether the clock starts at creation or at first connect. Doc 02 computes the
    deadline at creation and records `connected_at` separately; doc 01 step 5 only says the
    connection time is reported.
- **Main says:**
  - `AssignmentPolicy` has only `dates` (`open`, `due`, `late_due`), each with
    `deny_unknown_fields` (`crates/core/src/recipe/policy.rs` lines 12–62).
  - ARCHITECTURE's YAML example puts `duration: 120m` under `assignment:`; that upload fails to
    parse. So would its `attempts`, `late_policy` and `audit` keys, none of which exist.
  - ARCHITECTURE System Overview: workspace is "long-lived for the duration of the exam window".
  - A course edits the file's dates field by field (`date_overrides`, migration 0010); PR #108
    adds `none` deadlines, `late_due: always` and students' own dates.
- **On Kubernetes:** nothing in the archive's window/limit model depends on Nomad.
- **Contradictions:** ARCHITECTURE's example YAML vs `policy.rs`. The archive's `close_at` has
  no counterpart; main's nearest are `due`/`late_due`, which mean "when submissions are
  accepted".
- **Verdict:** still fits (window + limit + server-computed deadline). Open: what plays
  `close_at`, whether a late start is cut short, and when the clock starts.

## 2. Starting

- **Archive decided:**
  - Lazy provisioning: the container is created on first authentication
    (doc 02 §7.1).
  - At most one active (non-terminal) session per student across **all** assignments; the
    student must "End session" on their dashboard to start another (doc 02 §5.3 invariant;
    doc 01 follow-up #3).
  - Routes appear only after the orchestrator registers the container; the control plane
    should poll until the route is live, or show "starting…" (doc 08 §9).
  - The PoC routes only to a ready container (`check { type = "tcp" }` in
    `deploy/nomad/codebox.nomad.hcl`).
  - Start-of-exam herd: a pre-warm pool or staggered admission is future work (doc 02 §13;
    doc 01 follow-up #3: "future, not v1").
- **Main says:**
  - ARCHITECTURE Container Lifecycle step 1: student clicks start within the window,
    provisioning begins, the student is redirected once ready. States `Pending →
    Provisioning → Ready → Active`.
  - No rule on concurrent sessions. ARCHITECTURE: "Separate limits apply to workspace sessions
    (code-server) and queued grading runs" (Courses & Enrollment).
  - Assignment Updates: a workspace assignment locks once its first session starts.
- **On Kubernetes:** a readiness probe plays the role of the Nomad TCP check; an Ingress or
  route only receives traffic once the pod's Service has ready endpoints. Grading already
  admits runs against a ResourceQuota (`run_queue`, ARCHITECTURE "Admission"), the nearest
  existing pattern for a capacity gate.
- **Contradictions:** "locked after the first session" vs main's build model, where a new
  upload can become the current build at any time.
- **Verdict:** lazy start and "poll until ready" still fit. Open: the one-session-per-student
  invariant, the start-of-exam herd, and what a mid-window build change does to running
  sessions.

## 3. Expiry and auto-submit

- **Archive decided:**
  - The control plane is the only clock. "The daemon only reads the deadline from the CP; it
    never decides when the exam ends" (doc 01 follow-up #3; doc 02 §5.1).
  - A singleton **deadline reaper** (leader election or Postgres advisory lock) ends sessions
    (doc 02 §5.1, §9).
  - At the deadline: final incremental archive → **auto-submit only if no explicit submission
    exists** → teardown (doc 02 §7.4). This answers the worry that a working submission is
    replaced by a broken workspace at the bell (doc 01, "Submission at deadline").
  - Teardown order: the control plane pushes `EndSession`; the daemon archives, auto-submits if
    needed and reports "terminal"; services exit; the volume is destroyed **only after** the
    confirmed terminal archive; `nomad stop` is the backstop (doc 03, "Teardown").
  - Submitting does not end the session. Submissions are versioned; "End session" is a separate
    dashboard action (doc 02 §5.1, §10; `unsubmit` removed).
- **Main says:**
  - Lifecycle step 7: "On submission or time expiry, the daemon signals the platform via the
    API, the workspace is snapshotted, the test suite runs, and the container is torn down."
  - State machine: `Submitted` and `Expired` are both terminal, so a submit ends the session.
  - The daemon enforces "time limits locally as a fallback if the platform signal is not
    received" (The In-Container Daemon).
  - The jobs watchdog marks "sessions past `deadline_at` (`Expired`)".
  - What counts for grading: the latest submission by counted time unless staff activate
    another (ARCHITECTURE Result Visibility, "What counts").
- **On Kubernetes:** `jobs` already runs singleton work under a Postgres advisory lock
  (ARCHITECTURE "Admission", maintenance runs). A pod can be deleted with a grace period, and
  `preStop`/SIGTERM give it time to finish; a Job or pod `activeDeadlineSeconds` is a hard kill,
  not a graceful end.
- **Contradictions:**
  - Who keeps time: archive = server only; ARCHITECTURE = server plus a daemon fallback.
  - Whether submit ends a session: archive = no; ARCHITECTURE = yes (`Submitted` is terminal).
  - What expiry submits: archive = only if none exists; ARCHITECTURE step 7 always snapshots
    and tests at expiry, and with "latest counts" that expiry snapshot would replace an
    earlier explicit submission.
- **Verdict:** the archive's rules (server clock, auto-submit only if none, submit does not end
  the session, destroy only after the final copy is safe) still fit. ARCHITECTURE contradicts
  three of them; which wins is open.

## 4. Extra time and live extensions

- **Archive decided:**
  - Per student and assignment, an accommodation is a **multiplier or a fixed duration**
    (doc 01 "Accommodations"; doc 02 §5.3 `accommodation: (student, assignment) → multiplier |
    fixed_duration`).
  - Staff grant time live from the instructor view (doc 02 §5.1; doc 01 follow-up #3).
  - A changed deadline reaches the container by a pushed `UpdateDeadline` on the
    token-authenticated control endpoint (doc 03; doc 08 §3). Heartbeats carry no commands.
  - Not covered: changing the time for the whole class at once.
- **Main says:**
  - Course-level date edits apply at once and never rebuild (migration 0010; ARCHITECTURE).
  - PR #108 (open): students' own `open`/`due`/`late_due`, set one at a time or by CSV with a
    note, flagged when earlier than the course's (`student_dates.rs`). No duration or
    multiplier.
  - Live updates exist for results pages: a date edit announces `assignment`, a student's
    change announces `student` over server-sent events (ARCHITECTURE Frontend, "Live updates").
- **On Kubernetes:** nothing here depends on Nomad. If the browser learns the deadline from the
  api, the existing event stream is one path; if a container process must know it, something
  has to reach the pod.
- **Contradictions:** none between archive and main; main simply has no time limit yet.
- **Verdict:** still fits (multiplier or fixed length; live changes; server recomputes).
  Open: class-wide live changes, how the new end reaches the browser and the container, and
  how own dates (PR #108) and extra time combine.

## 5. Reconnects and crashes

- **Archive decided:**
  - Reconnect: the container keeps running; the student returns to `/s/<id>/` with the cookie
    or by logging in again; the gate checks "session valid? before deadline?"; work is intact
    (doc 02 §7.2).
  - A new login supersedes the old connection (doc 02 §12, "reconnect supersedes").
  - Liveness: the daemon pushes a heartbeat (~15 s, liveness only) and the control plane scans
    `last_seen` (doc 03; doc 02 §5.1).
  - Recovery: restart a container on the **same named volume** up to X times; if the node or
    volume is lost, restore the latest archive onto a new volume on a healthy node (doc 02
    §7.5, §8 `restart_attempts`).
  - Work lives on the volume, never the container's writable layer; the daemon gets reserved
    memory so archiving survives pressure (doc 02 §8).
- **Main says:**
  - Lifecycle step 6: on disconnect the container stays; the student reconnects to it. States
    `Active ↔ Disconnected`.
  - Persistence: a per-assignment **NFS** volume lets containers be rescheduled "to any node";
    running processes (terminals) are not preserved, only files.
  - Infrastructure says **Longhorn** PVCs, replicated across nodes. Deploy: kind uses
    `rancher.io/local-path` (`reclaimPolicy: Delete`, `WaitForFirstConsumer`); dev and prod use
    Longhorn (1 and 3 replicas, `Retain`).
- **On Kubernetes:** a local-path PVC lives on one node, so its pod can only run there (like
  the archive's "same node, same volume" first step); losing that node loses the volume unless
  a copy exists elsewhere. Longhorn replicas let a pod move nodes. A pod restart keeps its PVC;
  a Deployment or Job recreates a failed pod without a custom reconciler.
- **Contradictions:** ARCHITECTURE says NFS in Persistence and Longhorn in Infrastructure; the
  kind overlay uses neither.
- **Verdict:** reconnect still fits. The crash path is open and depends on the volume type
  (the map's "Saving work and recovering from crashes").

## 6. Autosave and snapshots

- **Archive decided:**
  - Archives are for recovery and forensics, separate from submissions (doc 01 follow-up #2).
  - restic to S3 (MinIO): incremental, encrypted, **keep-last-1**, include/exclude from the
    manifest's `[archive]` (e.g. `target/`, `.venv`) (doc 02 §6; doc 03 replaced
    `.archiveignore` with `[archive]`).
  - Cadence: every ~2 min, on each submit, on disconnect, and at the deadline (doc 02 §6).
  - The volume is destroyed at teardown, after the final archive (doc 02 §6; doc 03).
  - Not covered: the editor's own autosave. Neither the archive's `images/base/settings.json`
    nor main's machine settings set `files.autoSave`, so unsaved editor buffers are not part of
    any snapshot. (Whether code-server's hot-exit backups survive a pod restart was not checked.)
- **Main says:**
  - No snapshots. "Running process state … is not preserved across reconnects — only the
    filesystem" (Persistence).
  - Garage, an S3-compatible store, is deployed and holds uploads, logs and ingredients
    (ARCHITECTURE Assignment Uploads, Ingredient Vendoring).
  - restic is not in any image or crate.
- **On Kubernetes:** Garage takes MinIO's place as the S3 target. Adding restic (or any
  snapshot tool) to the workspace image is a new dependency and needs the user's approval.
- **Contradictions:** none; main is silent.
- **Verdict:** open (cadence, tool, where copies live, how long they are kept, editor
  autosave).

## 7. Routing

- **Archive decided and proved:**
  - Path routing at `/s/<session_id>/`, not subdomains (doc 01 follow-up #2). code-server was
    chosen over openvscode-server because it works under a subpath.
  - PoC passed on Nomad 2.0.3, `nomad-driver-podman` 0.6.4 and Traefik 3.1 (doc 08 §10;
    doc 07 M1.5, `6e44533`): assets load under the subpath, WebSocket upgrade returns 101,
    stopping the container removes the route (404), two sessions route independently;
    re-verified without host networking (`01cb165`).
  - `stripPrefix` is required (relative asset paths). A bare `/s/<id>` must redirect to
    `/s/<id>/` (`add-slash` redirectRegex in `deploy/traefik/dynamic.yml`), ordered before
    `stripPrefix`.
  - `exposedByDefault: false`; `refreshInterval: 5s` in the PoC.
  - `session_id` is interpolated into a `PathPrefix` rule, so it must be a strict URL-safe
    newtype (doc 08 §8).
  - The path is not an authority: `/s/<id>/` sits behind ForwardAuth (SEB) and a short-lived
    `HttpOnly; Secure; SameSite` cookie; the WebSocket is authorized once at the handshake by
    that cookie (doc 02 §4.3).
  - Not covered: ForwardAuth and the cookie were designed but never built in the PoC; the
    health-check gate and control-channel TLS were left open (doc 08 §11).
- **Main says:**
  - `docs/notes/session-routing.md` keeps the shape and gotchas, Nomad parts dropped.
  - `docs/notes/code-server.md` (Auth): code-server runs `--auth none` because "the platform
    middleware verifies the session token on every request"; no such middleware exists.
  - Traefik v3.2.3 runs with **only** `--providers.kubernetesingress`
    (`deploy/base/traefik/deployment.yaml`). There is no session route of any kind.
  - On kind, the api Ingress is deleted and the api is port-forwarded
    (`no-api-ingress.yaml`).
  - The login cookie is `pedagog_session=…; HttpOnly; SameSite=Lax; Path=/` (12 h)
    (`crates/api/src/http.rs` line 260).
  - code-server binds `0.0.0.0:{port}` with `--auth none` and without `--disable-proxy`
    (recipes `799ffa7` `platforms/ubuntu-22/workspace.yaml`); `docs/notes/code-server.md`
    still shows `--bind-addr 127.0.0.1:8080`.
- **On Kubernetes:**
  - Discovery is native: a per-session Service plus route owned by the session's resources is
    garbage-collected with them.
  - Traefik's `stripPrefix`, `redirectRegex` and `forwardAuth` are Middleware objects from its
    CRD provider (`kubernetescrd`), which is not enabled.
  - With `--auth none` on `0.0.0.0`, anything that can reach the pod's port gets the editor, so
    ingress must be limited to Traefik by NetworkPolicy.
  - With `Path=/` on one host, a request to `/s/<id>/` carries the viewer's `pedagog_session`
    cookie to the student's container. A staff member opening a student's session would hand
    their own login token to a container the student controls.
- **Contradictions:** bind address (note vs recipe).
- **Verdict:** the routing behaviour (path, stripPrefix, add-slash, WebSockets, strict
  `SessionId`) still fits; the Nomad tag mechanism is superseded. Open: how routes are made on
  Kubernetes (CRD provider or not), the gate in front of `/s/<id>/` now that SEB is out of
  scope, how routing works on kind with no Ingress, and the cookie exposure above.

## 8. Session identity and tokens

- **Archive decided:**
  - Two values: a **public** `session_id` (route, logs, dashboard; no authority; high
    entropy) and a **secret container token** (only the control plane and that session's
    daemon) (doc 08 §2; doc 02 §14; `d81001c`).
  - Newtypes `SessionId` (loggable) and `ContainerToken` (never `Display`, logged, or in a
    URL/tag).
  - The token authenticates both directions: daemon → server (heartbeat, submit, archive) and
    server → daemon (`EndSession`, `UpdateDeadline`), with the inbound port also restricted to
    the control plane (doc 08 §3). Delivered via Nomad meta → template → tmpfs `0400 pedagog`.
  - The archive went back and forth: doc 01 follow-up #3 said "no inbound to containers";
    doc 03 reversed it to an inbound push; doc 08 settled on token-authenticated inbound push.
- **Main says:**
  - `docs/notes/session-identity.md` keeps the split and says the Kubernetes equivalent of
    nftables is a NetworkPolicy ingress rule.
  - ARCHITECTURE: "injects a session auth token"; the daemon calls the api "authenticated using
    a session token injected at container start".
  - The word **session** already means a login: the `sessions` table (token hash, user, `web` |
    `cli`, expiry; migration 0006), ARCHITECTURE Auth "Sessions", `hammer` "logins, sessions".
    The map defines Session as a student's code-server run.
- **On Kubernetes:** a Secret mounted into one container of the pod, readable only by a uid
  other than `student`, replaces the tmpfs file. Containers in one pod share a network
  namespace but can run as different users with separate filesystems.
- **Contradictions:** the word "session" (login vs workspace).
- **Verdict:** still fits (public id, secret per-session token, never logged). Open: whether
  any inbound channel to the pod is needed, and the naming collision for GLOSSARY.md.

## 9. The daemon

- **Archive decided:**
  - A trusted `pedagog` uid inside the container: holds the token, only process with egress,
    heartbeat out, control endpoint in, Unix socket `/run/pedagog.sock` for the CLI with
    `SO_PEERCRED` roles (student vs instructor) (doc 02 §4.2; doc 03; doc 09 §7).
  - Student CLI verbs: `submit [--dry-run]`, `time`, `archive`, `reset`, `help` (doc 02 §10);
    no built-in test command (doc 03).
  - Submit packages into `/pedagog/staging` (`0700 pedagog`) and posts it (doc 02 §7.3).
  - PID 1 is `runsvdir` supervising code-server and the daemon (doc 07 M2; `6df017c`).
  - Never built: `crates/pedagog-daemon/src/main.rs` on the tag is `fn main() {}`; heartbeat,
    control endpoint and submit were deferred to "M3" (doc 09 §7, §9).
- **Main says:**
  - `crates/daemon/src/main.rs` is `fn main() {}`; no dependencies.
  - ARCHITECTURE: heartbeats, listens for submit and expiry signals, triggers the submission
    flow, enforces time as a fallback; `images/base/entrypoint.sh` "starts code-server + daemon"
    (Base Image Layout). That file does not exist on main.
  - The renderer always emits `USER student` before `ENTRYPOINT` (OS Init Contract), and the
    workspace entrypoint runs code-server directly (no supervisor).
  - design-doc-v2 §1 removed the root entrypoint; `code-server-image-hardening.md` says runit
    is "only useful once the container runs more than one supervised process … Revisit then."
  - `hammer` is a host CLI talking to the api; there is no in-container CLI.
- **On Kubernetes:** a second container in the pod (a sidecar) can run as another uid with its
  own filesystem and see the workspace volume; it shares the pod's network identity, so a
  NetworkPolicy cannot give it egress the student lacks.
- **Contradictions:** ARCHITECTURE's entrypoint.sh and daemon-in-image vs the renderer's
  `USER student` entrypoint.
- **Verdict:** open; this is the map's "The daemon's job, if any". The archive's uid split
  inside one container no longer fits as built (no root entrypoint, no per-uid egress).

## 10. Network lockdown

- **Archive decided:**
  - In-container nftables with uid-owner match: student egress per mode (`default` drop,
    `block`, `open`, `custom`); the daemon's uid always allowed; ruleset loaded at boot under
    `CAP_NET_ADMIN`, then dropped from the bounding set (doc 02 §4.2; doc 09 §6; `cf7eec3`,
    `3698710`, `a6b9f8d`).
  - Ingress not filtered in v1 (doc 09 §6). An `instructor` session type kept the firewall
    editable (`4e17b21`).
  - Threat: no student egress, no port 53 to a recursive resolver (doc 02 §12).
- **Main says:**
  - design-doc-v2 §1: "NetworkPolicy owns enforcement"; the image does nothing network
    related; no `NET_ADMIN`.
  - `environment.network`: `mode: allow | deny` with `host`/`cidr` entries; `host` entries are
    not enforced until an egress proxy exists (ARCHITECTURE Network).
  - Runtime policy is fetched from the platform and applied before handoff; it can change
    without a rebuild (ARCHITECTURE Network; Lifecycle step 3).
  - Test runs get label-selected policies allowing DNS and Garage (`crates/k8s/src/validate.rs`).
  - ARCHITECTURE: "k3s and kind both enforce them".
- **On Kubernetes:** NetworkPolicy works per pod (with port selectors), not per uid. Ingress to
  code-server's port can be limited to Traefik and any other port to the api.
- **Contradictions:** none on main; the archive's mechanism is replaced.
- **Verdict:** the nftables mechanism is superseded. Open: the session pod's egress (what a
  session may reach: DNS, the api, Garage, nothing) and its ingress (Traefik only).

## 11. Grading after

- **Archive decided:**
  - Automated grading and points are v1 non-goals (doc 02 §1).
  - Grade the **last explicit submission**; the deadline auto-submission only if none exists
    (doc 02 §6; doc 02 §12 "Broke working code after submitting").
  - Staff can download archives and submissions and re-submit for a student (doc 02 §5.1).
- **Main says:**
  - Grading runs as Jobs from the pinned build's image on the submission at
    `/pedagog/submission` (ARCHITECTURE Submissions and Grading).
  - Workspace submissions are refused: "its submissions come from the session workspace, which
    arrives with sessions" (`crates/jobs/src/submissions.rs` line 364).
  - Workspace submissions are snapshots of `submission_dir` (default `.` under
    `/home/student/workspace`) (System Overview; recipe param).
  - Staff submit for a student with `--for` (ARCHITECTURE Acceptance).
- **On Kubernetes:** the grading path is already Kubernetes-native; a workspace submission
  only needs to arrive as files like an upload does.
- **Contradictions:** expiry snapshot + "latest counts" vs "auto-submit only if none" (see §3).
- **Verdict:** the archive's rule still fits; how a session submits (who packages, how it
  reaches `jobs`) is open.

---

## Other things found

- ARCHITECTURE says "k3s is used for both local development and production"; the deploy tree
  and the map use kind locally.
- ARCHITECTURE keeps SEB everywhere (System Overview, Lifecycle step 5, SEB Integration, Web UI
  "SEB config download"); the map puts SEB out of scope.
- ARCHITECTURE's Web UI lists "Exam list", "Exam start"; the map says "exam" is never a word in
  the app.
- The archive had an `instructor` session type that opens the student's exact environment
  (`PEDAGOG_USER_TYPE`, `4e17b21`); `code-server-image-hardening.md` marks it "worth
  revisiting when instructor preview/testing of interactive assignments is designed".
