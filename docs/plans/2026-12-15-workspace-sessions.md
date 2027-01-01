# Workspace sessions: timed VS Code in the browser

Students open a workspace assignment's VS Code in the browser during its window and work in a **session**, which may have a **time limit**. The same feature serves practice exams, in-person proctored exams and labs. It targets kind first; the Pi cluster comes later.

- **How it was decided:** with the user on 2026-12-15, through the wayfinder map [workspace sessions with time limits](https://github.com/pedagog-org/pedagog/issues/112).
- **Where the detail lives:** each decision below links the ticket that holds it. This plan gists; the tickets decide.
- **Terms:** as defined in `GLOSSARY.md` (this PR adds Session, Sign-in, Attempt, Time limit, Close, Snapshot, Final files and Checkpoint, and rewords Counting submission).
- **Prototypes:**
  - [the staff Sessions tab](https://github.com/pedagog-org/pedagog/tree/prototype/sessions-page/crates/web/prototypes/sessions-page);
  - [what a student sees](https://github.com/pedagog-org/pedagog/tree/prototype/student-session/crates/web/prototypes/student-session).

  Both are on throwaway branches.

## Rationale

- **The workspace platform exists, but sessions don't.** The recipe builds a code-server image (`--auth none`), but:
  - nothing runs it for a student;
  - `crates/daemon` and `crates/cli` are `fn main() {}`;
  - there's no sessions table;
  - intake refuses workspace submissions ("arrive with sessions").
- **The earlier design no longer fits.** It was built on Nomad, Podman, in-container nftables and Safe Exam Browser, and it lives on the tag `archive/m1-code-server` ([what it settled](https://github.com/pedagog-org/pedagog/issues/113#issuecomment-7726105265)). Its ideas carry over (the server keeps time, a public id plus a secret token, routes per session); its stack doesn't.
- **ARCHITECTURE.md contradicts both the archive and the code** on several points:
  - who keeps time;
  - whether submitting ends a session;
  - the storage backend;
  - YAML keys (`duration`, `attempts`, `late_policy`) that `deny_unknown_fields` would refuse.
- **Courses need it now.** The user wants exams, labs and practice exams in VS Code without Safe Exam Browser for now; proctors cover the rest in person.

## Decisions

### The window, time limit and attempts
- **The window is the assignment's dates** ([ticket](https://github.com/pedagog-org/pedagog/issues/116#issuecomment-7726080654)).
  - Sessions start from **open**.
  - The **close** is late due if set, else due.
  - With no dates, sessions can't start.
- **The time limit is optional.** A session ends at the earlier of (first ready + limit) and the close.
  - The clock starts when the workspace is first ready, and keeps running through disconnects.
  - Before a short start, the student is warned how much time they'll get.
  - Changing the class's close or limit recomputes running sessions live. Staff confirm first if it shortens any; anyone already past their new end gets 2 minutes.
- **Attempts** ([ticket](https://github.com/pedagog-org/pedagog/issues/117#issuecomment-7726465033)):
  - An attempt is one fresh try: a new workspace for workspaces, one submission for uploads.
  - `new_attempt: fresh | continue` (default fresh).
  - `pausable`: pausing stops the clock.
  - `submissions_per_attempt` (default unlimited).
- **Counting** ([ticket](https://github.com/pedagog-org/pedagog/issues/127#issuecomment-7727628121)):
  - `which_submission_counts` and `which_attempt_counts`, each `latest | highest`, default `latest`.
  - Highest uses the full score; ties go to the latest; a submission that couldn't be graded counts as 0.
  - Activation lasts until a newer arrival.
  - Under `highest`, a regrade covers every graded submission.
- **What students see of their own files** ([ticket](https://github.com/pedagog-org/pedagog/issues/128#issuecomment-7727705818), renamed in [Renaming Dates to Policies](https://github.com/pedagog-org/pedagog/issues/129#issuecomment-7727784551)):
  - `view_files: visible | after_attempt | after_end | after_publish | hidden`;
  - the current attempt is always visible while it runs.
- **Where these live:**
  - Workspace-only settings sit under `policy.workspace`: `time_limit`, `pausable`, `new_attempt`, `submissions_per_attempt`, `which_submission_counts`, `warnings`, `view_files` and `resources`.
  - `attempts` and `which_attempt_counts` sit at the top of `policy`.
  - Each has a course override (Policies tab, `hammer policy`) and a student's own.
  - Precedence: the student's own, then the course's, then the file's.

### Time while it runs
Detail: [Extra time and changing time while sessions run](https://github.com/pedagog-org/pedagog/issues/120#issuecomment-7726936885) and [The staff sessions page](https://github.com/pedagog-org/pedagog/issues/123#issuecomment-7729231827).

- **Extra time:** a student's own limit is a multiplier (which follows the course) or a fixed length.
  - The close doesn't move; staff set their own close.
  - Staff are warned when someone's limit won't fit their window.
- **Adding time:**
  - Graders and instructors do every session action alike: time, the end, Stop for later, Continue, End, Restart and messages.
  - + time per attempt, or for everyone running. It may pass the close.
  - − time: ending no sooner than now + 2 minutes.
- **Set end time:** a specific end for the attempt (no sooner than now + 2 minutes).
- **Stop for later and Continue:**
  - Stopping closes the workspace and keeps the remaining time.
  - Continue grants that time, N minutes, or until a set time. For the first two, the clock starts when the student next opens the workspace.
- **A message to the student** can go with End and Stop for later. It's shown as the session closes and on their pages, emailed, and kept in History.
- **Every change** goes in the student's History, and the student is notified in VS Code.
- **A crash or lost node:** the clock keeps running ([ticket](https://github.com/pedagog-org/pedagog/issues/131#issuecomment-7730033782)).

### Starting, leaving and ending
- **Starting** ([ticket](https://github.com/pedagog-org/pedagog/issues/132#issuecomment-7730120030)):
  - Start opens VS Code in a tab Pedagog creates.
  - When the cluster is full, starts queue and the clock doesn't run.
  - No pre-pulling or warm pods.
- **Idle:**
  - With no tab connected for 10 minutes, the workspace stops; files are kept, and a timed clock keeps running.
  - Untimed sessions ask "Still working?" every hour and stop after 10 minutes without an answer.
- **Tabs:** the newest tab wins. The older tab closes itself, or stays blank where the browser won't allow that ([ticket](https://github.com/pedagog-org/pedagog/issues/124#issuecomment-7729614094)).
- **Ending:** End session (with confirm), Submit and end, the time limit, or the close.
  - **Nothing is submitted for the student** ([ticket](https://github.com/pedagog-org/pedagog/issues/119#issuecomment-7726729053)).
  - The final workspace is always saved.
  - There's no working grace, but a submit clicked before the end is accepted.
  - Warnings come at `warnings` (default 15, 5, 1 min).
- **A new build** ([ticket](https://github.com/pedagog-org/pedagog/issues/126#issuecomment-7727563603)):
  - Running workspaces keep their build until their next start, unless staff choose "Move running sessions now".
  - New starter files reach only fresh attempts. The current starter files are always read-only in `~/history/starter`.

### Submitting and files
Detail: [Submitting from a workspace](https://github.com/pedagog-org/pedagog/issues/118), with its addenda.

- **Where students submit:** the Pedagog sidebar, the status bar, or `pedagog submit [--watch] [--end]`.
  - Open files are saved first.
  - A preview lists what's submitted, saved only, or not saved.
  - A receipt follows.
- **What's taken:**
  - The files are `submission_dir` minus `.git`, `node_modules`, `.venv`, `__pycache__` and `target`, then the assignment's `submission` rules.
  - Workspace submits skip `strip` and `archives`.
- **Every submit also saves a snapshot** of the whole workspace, minus rebuildable folders and `snapshot.exclude`.
- **Restore:** `pedagog restore --attempt N | --submission N` restores from a snapshot, and can be undone.
- **History folder:** `~/history`, read-only, holding the starter files and each attempt's final files and snapshots.
- **Students are told what goes where** through Explorer marks, the preview, the receipt, and the rules in plain words. **All of this stays inside the workspace:** the app never shows an exam's content.

### Extensions
Superseded by [packages and registries](2026-12-19-packages-and-registries.md): extensions are now packages from a registry, cached or fetched, with an `assignment.lock`. What follows is the earlier decision, kept for the record.

Detail: [VS Code extensions as toolchain add-ons](https://github.com/pedagog-org/pedagog/issues/121#issuecomment-7727376042).

- **Declaring them:** toolchains list `vscode:<id>` addons with versions known to work. Assignments select them (`+vscode:id@version`) or add others in `environment.addons`.
- **Gathering them:** the workspace platform's new param type `collect` (`namespace: vscode`) gathers them into the install list, which is also the policy allowlist.
- **Students' own:** `student_extensions` lets lab students install their own.
- **Files:** each extension is a VSIX from Open VSX, for the image's platform, with its sha256 locked on first fetch, and vended like other ingredients.
- **Packs and dependencies:** no packs for now; dependencies must be listed.

### Inside the workspace
- **A daemon in each pod** ([ticket](https://github.com/pedagog-org/pedagog/issues/130#issuecomment-7729922363)): a Rust sidecar (`crates/daemon`, its own user) holds the session's token and serves the extension and the `pedagog` command on localhost. It:
  - mirrors the server's clock;
  - takes checkpoints, snapshots and submissions;
  - restores, and fills `~/history`;
  - reports code-server's heartbeat.
- **If the daemon is gone at the end,** a Job mounts the volume and takes the final copy.
- **The server is the only clock.** It ends a session by refusing access and stopping the pod.
- **The extension:**
  - Rust via WebAssembly by the wasm-bindgen route, or else a thin TypeScript shell ([research](https://github.com/pedagog-org/pedagog/issues/134#issuecomment-7730157733));
  - Pedagog gets its own sidebar ([ticket](https://github.com/pedagog-org/pedagog/issues/124#issuecomment-7729614094)).
- **Delivery:** the daemon, the command and the extension ship in a `pedagog/daemon` image, not in assignment builds.

### Terminal records
Decided with the user on 2026-12-21 (step 8c).

- **What's recorded:** every terminal's commands and their output, each labelled by terminal and timestamped. They're saved with each checkpoint and finalised at the end of the session, into `~/history` and with the attempt.
- **Layer 1, the terminals:** every terminal opens through a small wrapper, `pedagog shell`, that streams to the daemon, so the student can't edit the record afterwards.
  - The workspace's default terminal profile and its automation profile (the one tasks and the debugger use when they run in a terminal) both point at the wrapper, locked through `policy.json`.
- **Layer 3, programs run outside a terminal:** the daemon samples the process list a few times a second.
  - It skips anything inside a recorded terminal's process tree and records only the rest, by command line and start time, with no output. Examples: pytest from the Testing panel, notebook kernels, debugger runs in the internal console.
  - That list sits under the terminal records, so nothing appears twice.
  - Layer 2 (events from our extension) was dropped: it mostly repeated layer 1.
- **Size:** output is capped at 10 MB per attempt (a course policy). Past the cap, the first and last 1 MB are kept and the gap is marked. Commands are always kept in full. The cap is separate from the 200 MB snapshot cap.
- **Turning it on and off:** a runtime param, `record_terminals` (default on), on the workspace platform, set like the other runtime params. The controller passes it to both the start-up script (terminal profiles) and the daemon (layer 3).
- **Who sees it:** the student (in `~/history` and on their submission page) and the course's staff (session view and submissions).
- **Disclosure:** students are told on About this exam and in the workspace whenever it's on. The wording should be checked against UF's guidance before real students use it.
- **It's a best-effort record, not proctoring.** The caveats are shown to instructors where they turn it on, and in the docs:
  - output that only goes to the debug console, or notebook cell output, isn't recorded (notebooks are saved with their outputs in snapshots);
  - very short programs started outside a terminal can fall between the daemon's samples;
  - if the terminal settings can't be locked by policy, a student could open an unrecorded shell. The code-server fork's checks verify the lock.
- **Tests:** they must cover each caveat, not just the happy path:
  - several terminals at once;
  - a task and a debug run in a terminal;
  - pytest from the Testing panel appearing only in the outside-a-terminal list;
  - the cap's head and tail;
  - a pod killed mid-session keeping what was checkpointed;
  - `record_terminals` off recording nothing;
  - a student trying to change the locked terminal profile.

### Storage
- **Volumes:** each attempt has its own (local-path on kind, Longhorn later), kept while stopped ([ticket](https://github.com/pedagog-org/pedagog/issues/131#issuecomment-7730033782)).
- **Checkpoints:** to Garage every 2 minutes if anything changed, on submit and at the end, keeping the latest only. They refill a lost volume.
- **Retention** ([ticket](https://github.com/pedagog-org/pedagog/issues/133#issuecomment-7730197230)):
  - A volume is deleted once its attempt's final copy is stored, and refilled if the attempt continues.
  - Checkpoints go at the same time.
  - Snapshots and final copies stay with the course, stored with **file-level dedupe**.
  - Admins can delete one student's workspace files, with a reason.

### Protection without Safe Exam Browser
Detail: [What protects a session without Safe Exam Browser](https://github.com/pedagog-org/pedagog/issues/122#issuecomment-7727521775).

- **Its own host per session:** `<assignment>-<4 chars>.ws.<domain>`.
  - A one-time link gives that host its own cookie, which Traefik ForwardAuth checks.
  - The app's sign-in cookie never reaches a pod.
- **A session image without the hidden tests or solution.**
- **`session.network`** (default deny); the api, where the daemon's endpoint lives, is the only other egress. Session pods have no DNS.
- **Hardened pods.**
- **File transfer:** `file_uploads` and `file_downloads`, runtime params of the workspace platform (both default off), shown together as File transfer (see Runtime params).
- **Instructors get a read-only live view** in a second code-server.

### The daemon's endpoint and DNS
Decided with the user on 2026-12-20, while reviewing the infrastructure PR (#165).

- **The daemon's endpoint is on the api, not jobs.**
  - The daemon shares its pod's network with student code, so whatever the daemon can reach, student code can too. jobs' `/internal` routes are unauthenticated.
  - The daemon calls the api with its session-scoped token, and the api's own auth and the student's permissions apply.
  - Session egress allows only the api. There's no route to jobs.
- **Session pods have no DNS.** DNS would be a channel out of an exam ([#149](https://github.com/pedagog-org/pedagog/issues/149)).
  - The controller gives the daemon the api's address in an environment variable.
  - Sessions whose `session.network` allows hosts get Cilium DNS name rules later ([#166](https://github.com/pedagog-org/pedagog/issues/166)).

### Runtime params
Decided with the user on 2026-12-20.

- **Recipe params can be resolved at session start, not only at build.** A param marked `runtime: true` isn't baked into the image. The recipe's start-up script reads it from an environment variable.
- **Layers:** the recipe's default, then `assignment.yml` (`environment.platform.params`), then the course's edit on the Policies tab, then a student's own policy. The controller passes the result to each session's pod.
- **Typed values only** (bool, int, a fixed list), so a start-up script never handles free text.
- **Shown generically:** the Policies tab's Workspace group lists the platform's runtime params from the recipe's `type`, `default`, `info`, `label` and `group`; params that share a `group` show on one line. Pedagog never needs to know what a param means.
- **The workspace platform's first runtime params:**
  - `file_uploads` and `file_downloads` (default off), grouped as File transfer; each maps to its own code-server flag (`--disable-file-uploads`, `--disable-file-downloads`);
  - `terminal` (default on), moved from a build param: the start-up script locks the student's shell at start instead of at build.
- **Build params stay build params** where they must be baked in (e.g. extensions, the port).

### Pages
- **Staff** ([ticket](https://github.com/pedagog-org/pedagog/issues/123#issuecomment-7729231827)):
  - a Sessions tab with a sortable table;
  - filters stepping from icons with counts to a dropdown;
  - shift-click selection for bulk add time and continue;
  - a side panel grouping Time, Workspace and Attempt actions;
  - an edited-by-staff filter and outdated marks;
  - a projector clock window covering before, during and after;
  - `hammer sessions` for the same.
- **Students** ([ticket](https://github.com/pedagog-org/pedagog/issues/124#issuecomment-7729614094)):
  - a countdown to the start;
  - About this exam (the format) and tips on every state;
  - the late-start confirm and getting ready;
  - VS Code as the whole page;
  - the end, stopped-for-later and can-continue pages.

## Design

### Store (migrations from 0024; 0026 and 0027 went to runtime params and upload warnings, so sessions' start at 0028)
`0023` is the students' own policies table (renamed from `student_dates` in its open PR).

- **0024 `attempts`:**
  - **identity and state:** `id`, `assignment_id`, `user_id`, `number`, `build_id`, `state` (`starting | running | stopped | paused | resumable | ended`);
  - **times:** `ready_at` (the clock's start), `added_minutes`, `end_override`, `paused_remaining`, `grant` (JSONB: `{ms}` or `{until}`);
  - **ending:** `ended_at`, `ended_how` (`time | close | student | staff | submit_end`), `message`;
  - **files:** `volume`, `final_manifest`.
  - A unique index on `(assignment_id, user_id, number)`.
  - `submissions.attempt_id` (nullable; uploads leave it null).
- **0028 `workspace_sessions`:** a pod's lifetime for an attempt.
  - Columns: `id`, `attempt_id`, `host` (the 4-character code), `pod`, `created_at`, `ready_at`, `stopped_at`, `stop_reason`, `last_heartbeat`, `token_hash`, `tab_nonce` (for newest tab wins).
  - At most one live row per attempt.
- **0029 `session_queue`:** starts waiting for room (`attempt_id`, `queued_at`), admitted like `run_queue`.
- **0030 History kinds for step 7's staff actions:** `time_added`, `end_set`, `stopped`, `continued`, `ended`, `restarted`.
- **0031 `workspace_snapshots`:**
  - Columns: `id`, `attempt_id`, `kind` (`submit | final | checkpoint`), `manifest` (Garage key), `submission_id`, `created_at`, `deleted_at`, `deleted_by`, `deleted_reason`.
  - File contents live once each in Garage, at `files/sha256/<hex>`.
- **0032 `submission_history` kinds:** the rest: `reset`, `attempt_allowed`, `viewed`, `files_deleted`, `moved_build`.
  - `details` carries from → to, the note and the message.
- **Policy overrides:**
  - `assignments.date_overrides` becomes `policy_overrides`.
  - The students' own table (from the rename) holds the full policy JSON (dates, `attempts`, `which_attempt_counts`, `workspace.*`).
- **Events:** session changes notify on the existing `student` and `assignment` channels (from the results plan's 0021), so the pages reuse that path.

### Core
- **`AssignmentPolicy`** becomes `policy:`, with the `workspace` block and the new top-level keys. An upload with `workspace:` on a non-workspace assignment is refused; stored builds still read `assignment:`.
- **The clock:** `end(attempt, policy, now)` gives the end; `window()` and the fit warning live beside it; tests cover every rule above.
- **Counting:** latest/highest over attempts and their submissions, with ties, couldn't-be-graded and activation.
- **Recipes:**
  - the `collect` param type;
  - namespaced addons (`vscode:id@version`) on toolchains and `environment.addons`;
  - `snapshot.exclude`;
  - the session image as a second build output.

### Jobs
- **Sessions controller** (one replica, under an advisory lock, like admission):
  - admits from `session_queue` against the `pedagog-sessions` quota;
  - creates each attempt's PVC, pod (code-server + daemon + init), Service and IngressRoute (owner-referenced);
  - watches readiness, then sets `ready_at` on the first ready;
  - stops pods at their end, on idle, on staff action, or on a new build when asked;
  - runs the final-copy Job when the daemon is gone;
  - deletes volumes and checkpoints per retention;
  - gives each pod the api's address in an environment variable (no DNS).
- **Intake** takes workspace submissions that the api passes on from the daemon, skipping `strip` and `archives` and dropping the rebuildable folders first.
- **Ingredients:** Open VSX VSIX files, with the sha256 locked on first fetch.

### Api
- **Students:**
  - `POST …/assignments/{a}/sessions` (start, or continue);
  - `GET …/sessions/mine` (state, queue position, end);
  - `POST …/sessions/{id}/end`, `/pause`, `/open` (the one-time link).
- **Staff:**
  - `GET …/assignments/{a}/sessions` (the table rows);
  - `POST …/sessions/{id}/time` (`{add | set_end}`), `/stop`, `/continue`, `/end`, `/reset` (`{keep_time | new_attempt}`), `/restart`, `/view`, `/attempts` (allow another), `/message`;
  - bulk forms of time and continue;
  - `POST …/assignments/{a}/sessions/move` (to the current build).
- **The daemon endpoint** (on the api, not jobs; see The daemon's endpoint and DNS): authenticated by the session-scoped token, with the student's permissions:
  - a live stream of the clock, staff changes and notices;
  - uploads for checkpoints, snapshots and submissions (manifest plus missing blobs);
  - restore manifests;
  - heartbeats.
- **ForwardAuth:** `GET /internal/forward-auth`, on the api's internal port (8081) that no public route reaches, checks the host's cookie against `workspace_sessions` (owner or instructor view, running, before its end, newest tab).
- **Admin:** `DELETE …/attempts/{id}/files` with a reason.
- **Types:** everything is typed in `core::api`, like the results pages.

### Daemon, command and extension
- **Daemon** (`crates/daemon`):
  - talks localhost HTTP to the extension and command;
  - keeps one stream to the api, at the address in its environment (no DNS);
  - walks and tars the files with the snapshot rules, hashing each file;
  - writes `~/history` (read-only to the student) and checkpoints every 2 minutes if anything changed;
  - polls code-server's `/healthz`.
- **Command** (`crates/cli`): `submit [--watch] [--end]`, `end`, `attempts`, `results`, `restore [--undo]`.
- **Extension:**
  - **Route:** the spike decides it. The target is Rust with wasm-bindgen; the fallback is a thin TypeScript shell (a documented exception to CLAUDE.md's Rust-only rule).
  - **Pieces:** sidebar webview, status bar, notifications, file decorations, quick pick, "Still working?".
  - **Host:** `extensionKind: ["workspace"]`.
- **Image:**
  - `pedagog/daemon`, built in CI like `jobs-init`;
  - an init container copies `bin/pedagog` and the extension to `/opt/pedagog`;
  - code-server's `extensions.json` points at it (the spike checks how).

### Infrastructure (kind first)
- **Traefik:** the CRD provider (IngressRoute, middlewares) and ForwardAuth.
- **Hosts:** a `*.ws.localhost` entry point on kind with TLS, and the port mapping.
- **Namespace `pedagog-sessions`:** ResourceQuota, a LimitRange with the defaults (0.25 CPU and 512 MiB requested, 1 CPU and 1.5 GiB limit), and NetworkPolicies:
  - ingress only from Traefik;
  - egress only to the api's pods (the daemon's endpoint), and no DNS; `session.network`'s hosts get Cilium DNS name rules later.
- **RBAC** for `jobs` there: pods, PVCs, Services, IngressRoutes, Jobs.
- **The flag:** `PEDAGOG_SESSIONS` (off by default) gates the start endpoints and pages.

## Alternatives considered

Each ticket holds its own rejected options. The ones that shaped the plan:

- **Safe Exam Browser:** out of scope for now; proctors cover the rest.
- **A separate session window** (starts-from and ends-at dates of its own): rejected for the existing dates.
- **The full limit regardless of the close,** or a separate last-start time: the close cuts the session instead, with a warning.
- **Auto-submitting at the end:** for later (`on_end`); this plan never submits for a student.
- **The server pulling files (exec tar) with no daemon,** or the client uploading files: a daemon holds the token and does the work instead.
- **A path on the app's host** (`/s/<id>/`), or an api reverse proxy: rejected for a host per session, which keeps the app's cookie and origin away from student code.
- **Extensions on a live volume,** changeable without rebuilding: baked and pinned instead. Packs are resolved later, if at all.
- **Pre-pulling and warm pods:** add them if measurements call for it.
- **The board, timeline and grouped-lines layouts** for staff: they lost to the table.
- **A status bar plus a panel tab** in VS Code: it lost to Pedagog's own sidebar.
- **Editing YAML-only settings from the web UI:** out of scope; changes go through a new upload.

## Open questions

- **The extension's route:** decided by the spike ([#134](https://github.com/pedagog-org/pedagog/issues/134)): Rust via wasm-bindgen. See [step 10's plan](2026-12-29-sessions-step-10.md).
- **Saving editors before checkpoints and the final copy:** now step 10's Q6 ([its plan](2026-12-29-sessions-step-10.md)).
- **Closing an older tab's open connection:** decided in [#254](https://github.com/pedagog-org/pedagog/issues/254) (a code-server fork patch); planned in [step 10's plan](2026-12-29-sessions-step-10.md).
- **The resource defaults:** set from the start-time measurements (PR 15).
- **Longhorn and NFS on the Pi:** later, with the Pi cluster.

## Rollback

- **The flag:** `PEDAGOG_SESSIONS=off` hides sessions at any point. Workspace assignments then refuse starts and submissions, as today.
- **Phase A:** reverting the policy PRs drops the new keys. Their migrations' downs drop `attempts` columns from the overrides; uploads go back to latest-counts.
- **Phase B:**
  - Builds stop producing the session image.
  - Extension addons fail to parse in new uploads; stored builds keep working.
- **Phase C:**
  - Each migration has a down: `attempts`, `workspace_sessions`, `session_queue`, `workspace_snapshots`, and the history kinds.
  - The controller deletes its pods, PVCs and routes when stopped; `cargo xtask kind-up` resets kind.
- **Phase D:** web-only. Reverting a page removes it; the api stays.

## Steps (PRs)

Each merges to main once reviewed and green, behind `PEDAGOG_SESSIONS`; each updates `docs/ARCHITECTURE.md` for what it ships ([ticket](https://github.com/pedagog-org/pedagog/issues/125#issuecomment-7730332781)).

0. **The extension spike** (throwaway, `prototype/vscode-wasm-extension`): a minimal Rust wasm-bindgen extension in the code-server image. It shows a status bar item and a sidebar webview, calls a localhost server, and loads from a second folder; it records the route and the size on the map.
0. **The rename of Dates to Policies** in the open PRs (`feat/student-dates`, `feat/web-dates`) before they merge, as decided.

**Phase A: policy and attempts**

1. **Policy keys** (`feat/policy-workspace`):
   - **core:** `policy.workspace`, `attempts`, `which_attempt_counts`, the clock functions, the fit check;
   - **api:** course and student overrides for the new keys, and the fit warning;
   - **web:** the Policies tab's new fields;
   - **`hammer`:** `hammer policy set --time-limit 1.5x --attempts 2 …`;
   - **tests:** core unit tests for every end-time rule (the close cuts, a multiplier follows, an own close, a crossed close after + time); api tests for precedence and the fit warning.
2. **Attempts and counting for uploads** (`feat/attempts-counting`):
   - **store:** 0024 (the `attempts` table and `submissions.attempt_id`);
   - **jobs:** upload attempts limit submissions;
   - **counting:** latest/highest with ties, couldn't-be-graded and activation; the regrade scope under highest;
   - **glossary:** the counting-submission wording lands here (this PR's glossary already has it);
   - **tests:** store tests for latest vs highest, ties, a couldn't-be-graded 0, an activation ended by a newer arrival; the kind e2e uploads three times with `which_attempt_counts: highest`.

**Phase B: builds**

3. **Extensions** now follow [packages and registries](2026-12-19-packages-and-registries.md) (its steps 1–6 replace this one). The earlier version of this step: **Extensions as addons** (`feat/vscode-addons`):
   - **core:** namespaced addons and `collect`;
   - **jobs:** VSIX ingredients from Open VSX (platform builds, the sha256 lock);
   - **recipes:** the workspace platform switches from `extensions.install/allow` to `collect`;
   - **tests:** resolve tests for selection, extras with versions, packs refused, missing dependencies named; the kind e2e builds a workspace with basedpyright.
4. **The session image and recipe params** (`feat/session-image`):
   - **build:** a second output without `/pedagog/tests`, the solution or the grading files;
   - **params:** `snapshot.exclude` and `session.network` parsing;
   - **store:** 0025 records the build's session image (`session_image_ref`); the session image is built first and the grading image `FROM` it (Kaniko runs in turn), tagged `<hash>-session` in the same repository;
   - **tests:** build tests for the image's contents (no tests or solution); a kind e2e check of the image.

**Phase C: sessions**

5. **Runtime params** (`feat/runtime-params`):
   - **core:** `runtime`, `label` and `group` on recipe params; layering (recipe default, `assignment.yml`, course, student) with typed values;
   - **api and web:** the Policies tab's Workspace group lists runtime params generically, with edits for the course and per student;
   - **recipes:** the workspace platform's `file_uploads`, `file_downloads` and `terminal` as runtime params, read by a start-up script (a recipes PR, merged by merge commit);
   - **tests:** layering and refusals in core; the tab's generic rows; the start-up script's flags for each combination.
6. **Infrastructure** (`feat/sessions-infra`):
   - **Traefik:** the CRD provider;
   - **kind:** the `*.ws.localhost` entry point and TLS;
   - **namespace:** `pedagog-sessions` with its quota, LimitRange, NetworkPolicies and RBAC; `xtask kind-up`;
   - **tests:** a kind e2e routes a test pod through an IngressRoute with ForwardAuth.
7. **Sessions core** (`feat/sessions-core`):
   - **store:** 0028 and 0029, and 0030 (the History kinds its staff actions use);
   - **jobs:** the controller (queue, pods, volumes, routes, readiness, ends, idle stop via the daemon's heartbeat, newest tab; the api's address in each pod's environment, since session pods have no DNS);
   - **api:** start, mine, end, the one-time link, ForwardAuth, session-scoped tokens for the daemon endpoint (which lives on the api, not jobs: decided 2026-12-20), and the staff time, stop, continue, end and restart actions with History;
   - **events:** session changes on the existing channels;
   - **tests:**
     - store tests: the queue and one live session per attempt;
     - api tests: ForwardAuth (wrong user, ended, older tab), time changes, the fit warning;
     - kind e2e: start → ready → the clock → + time → the end stops the pod.
8. **The daemon and its image** (`feat/session-daemon`):
   - **daemon:** `crates/daemon`, the `pedagog/daemon` image and its init copy, the token Secret, the daemon endpoint (on the api) and stream;
   - **files:** checkpoints, snapshots with dedupe (0031), restore, `~/history`, the final copy and the fallback Job;
   - **tests:** the daemon's tests for the snapshot rules and dedupe; jobs tests for the fallback Job; the kind e2e kills a pod mid-session and refills from the checkpoint.
8c. **Terminal records** (`feat/terminal-records`), after 8b (see Terminal records):
   - **workspace:** `pedagog shell`, the locked default and automation terminal profiles, and the `record_terminals` runtime param (a recipes PR, merged by merge commit);
   - **daemon:** streaming, checkpointing and finalising records; the outside-a-terminal process list; the 10 MB cap as a course policy;
   - **pages:** the records on the submission page and the session view, the caveats where instructors turn it on, and the disclosure to students;
   - **tests:** every case listed under Terminal records, with a kind e2e for several terminals, a task, the Testing panel and a killed pod.
9. **The `pedagog` command** (`feat/pedagog-cli`): `submit [--watch] [--end]`, `end`, `attempts`, `results`, `restore [--undo]` through the daemon; tests against a fake daemon.
10. **The Pedagog extension and the code-server patch:** replanned on 2026-12-29 in [its own plan](2026-12-29-sessions-step-10.md) (10a–10e). It adds moving the open tab when a session ends and closing an older window (#254). What this step said before:
   - **pieces:** the sidebar (clock, Submit, Submit and end, results, submissions, Restore, What's submitted), the status bar, notifications, Explorer marks, the submit quick pick, "Still working?" and the opened-elsewhere close;
   - **tests:** unit tests on the Rust side; a kind e2e drives code-server headless to submit.
11. **Workspace submissions, retention and admin delete** (`feat/workspace-submissions`):
    - **jobs:** intake for workspace submits;
    - **retention:** volume and checkpoint deletion;
    - **admin:** delete with a reason (0032's `files_deleted`);
    - **access:** `view_files` enforced in downloads, history and restore;
    - **tests:** jobs tests for the rebuildable folders and the skipped strip; api tests for `view_files` and admin delete; a kind e2e submits from a workspace and grades it.

**Phase D: pages**

12. **The staff Sessions tab** (`feat/web-sessions`):
    - **page:** the table, filters, selection, the side panel and every dialog as prototyped; the projector window; live updates;
    - **`hammer sessions`:** `list`, `add-time`, `set-end`, `stop`, `continue`, `end`, `reset`, `allow`, `view`, `move`;
    - **tests:** wasm component tests for sorting, the filter steps, range selection and the dialogs' previews; a kind e2e adds time from the browser and sees the student's end move.
13. **The student pages** (`feat/web-student-sessions`):
    - **page:** the countdown, About this exam, the tips, Start, the late-start confirm, getting ready, the end, stopped-for-later and can-continue pages, and messages;
    - **tests:** wasm component tests for every state, and that nothing about files shows outside the workspace; a kind e2e starts an exam from the browser.
14. **The instructor read-only view** (`feat/session-view`): a second code-server on the student's volume, read-only, no terminal, with notice and History. A kind e2e checks the read-only mount.
15. **Measure and document** (`feat/session-bench`):
    - **measure:** `cargo xtask session-bench` (cold and warm; 1 and 30 sessions) sets the resource defaults;
    - **docs:** ARCHITECTURE.md's session state machine, the clock, storage and the SEB section;
    - **flag:** turns `PEDAGOG_SESSIONS` on by default once it's in use.

## Docs this PR changes

- **This plan.**
- **`GLOSSARY.md`:** adds Session, Sign-in, Attempt, Time limit, Close, Snapshot, Final files and Checkpoint; rewords Counting submission.
