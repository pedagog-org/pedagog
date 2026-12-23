# Pedagog — Architecture

## System Overview

Pedagog is a multi-tenant programming assignment and assessment platform for universities. Instructors define development environments, test suites, and submission policies in a YAML file. Students interact with assignments through a Secure Exam Browser (SEB), either via an ephemeral code-server session or by uploading files for automated testing.

Two assignment platforms (`environment.platform.kind`); the platform decides where submissions come from, one source per assignment:

- **`workspace`** — student gets an ephemeral container with code-server, accessed through SEB. Long-lived for the duration of the exam window. Submissions are snapshots of the session's `submission_dir` (a platform param, default `.` under `/home/student/workspace`).
- **`upload`** — student uploads files or an archive. Platform unpacks and runs the test suite. No session: the platform recipe has no entrypoint or ports.

---

## Roles

Everyone has one **global role**, and one **course role** in each course they're in.

| Global role | Can |
| --- | --- |
| **Admin** | Everything: sets global roles, sees every user and course, and acts as an instructor in any course (logged) |
| **Staff** | Creates courses |
| **Student** | The default; only the course roles they're given |

| Course role | Can |
| --- | --- |
| **Instructor** | Everything in the course: assignments, policies, release, results, and its members |
| **Grader** | Sees the members and every result, and submits; changes nothing (may leave the course) |
| **Student** | Submits and sees their own work |

- Course roles don't depend on global ones: a grad TA can be an instructor without being able to create courses.
- Instructors add instructors, graders and students, and may remove themselves. Removing or demoting another instructor takes an admin, and a course always keeps one active instructor.
- Only admins set global roles; the last admin can't be demoted.

---

## Courses & Enrollment

- A **course** is a per-semester entity (e.g. COP3502 Fall 2026): an id slug like `cop3502-f26` and a display name.
- Staff and admins create courses; the creator teaches it unless they name its instructors.
- **Members** (`memberships`): one row per course and person, with their role, how they joined (`created`, `manual`, `import`), who added them, and when. Adding someone again with another role changes it.
- **Names:** a person has a given, family and preferred name (all optional). Shown as preferred-or-given then family (`users.name`, a generated column), greeted by preferred-or-given, sorted by family then given (one-word names by that word; `core::names`). Only the person sets their preferred name (`PUT /api/me/name`, `hammer name --preferred`); instructors and admins set given and family (`PUT …/members/<email>/name`, `hammer members name`), and admins their own in Edit profile (`PUT /api/me/name` with `given`/`family`; others are refused); imports and `name` as one string split on the comma (`Last, First`), else on the last space. The single name from before the split is kept read-only (`name_before_split`) for one release.
- **Drops are soft**: a dropped member loses access and keeps their history and submissions; adding them again restores them.
- **Roster import** enrolls students from a CSV of `email,name` (setting given and family names, never a preferred one), or Canvas's gradebook export (its SIS login becomes `<login>@<PEDAGOG_LOGIN_DOMAIN>`, default `ufl.edu`; Canvas's points row and test student are skipped). An import only adds; with `sync` it also drops students missing from the file (hammer lists them and asks first). Staff in the file keep their role. Self-registration is not supported.
- **Renaming:** instructors and admins change a course's name and slug. References follow the slug; images and archives stored under the old one keep working, and the old slug answers "renamed to …" (`course_renames`).
- **Choosing a course in `hammer`:** `-c <course>`, else the nearest `course.yml` at or above the working directory (`course:`, and optionally `api:`, which `hammer login` defaults to), else the course saved with `hammer use <course>`.
- **Finding people:** admins list users by role or search, and `show` a user's logins, sessions and courses; course staff `show` a member of their course. Both take part of an email or name; an exact email wins, several matches are listed.
- Each course gets its own Kubernetes namespace for isolation.
- Resource limits are set at the platform level as defaults; admins may raise them per course.
- Separate limits apply to workspace sessions (code-server) and queued grading runs.

---

## Assignment Model

Instructors submit an assignment as a TGZ archive containing:

- `assignment.yml` — the assignment definition
- `starter/` — code provided to the student
- `solution/` — reference implementation (used to validate the assignment at build time; never exposed to students)
- `tests/` — test suite (hidden from students)

### YAML Schema

```yaml
name: pointers-and-memory
platform: workspace        # workspace | upload

environment:
  toolchains:               # every version pinned; see "Toolchains and Addons"
    - gcc:13+gdb:12+valgrind:3   # shorthand: parent, then its addons
    - id: python:3.12            # object form: the version in the id, as in the shorthand
      allow_coexist: true        # same as a trailing ! (python:3.12!)
      addons: [pytest:8]
  packages:                 # from registries; see "Packages in Assignments and Recipes"
    - vscode:rust-lang.rust-analyzer@0.3.3113
    - python:3.12/pypi:numpy@1.26.4              # <toolchain>/ when it belongs to one
    - { id: pypi:sympy, version: 1.13.3, toolchain: python:3.12 }
  editor:                  # workspace platform only
    terminal: true         # now a runtime param (environment.platform.params); see "Runtime params"
    extensions:
      install: [cpptools]        # pre-installed at image build time; always in allowlist
      allow: [vim]               # in allowlist only; student may install from marketplace
  network:                 # runtime egress policy; enforced by the platform, not the image
    mode: deny             # deny (default: no egress) | allow (unrestricted)
    allow:
      - host: mirror.internal
        ports: [80]
      - host: "*.github.com"   # exactly one label: api.github.com, not a.b.github.com
        ports: [443]
      - host: "**.pythonhosted.org"  # any depth: files.pythonhosted.org, a.b.pythonhosted.org
        ports: [443]
      - cidr: 10.0.0.0/8       # omitted ports = all ports
      - cidr: 2001:db8::1/128  # IPv6; IP addresses always go under cidr
  sources:
    student: ./starter/
    solution: ./solution/
    tests: ./tests/

submission:
  # Produce an archive from the student workspace
  pack:
    format: tgz
    from: /home/student/
    select:
      - Cargo.toml
      - Cargo.lock
      - src/**/*.rs

  # OR: submit one or more existing files
  # path:
  #   from: /home/student/
  #   select: [submission.tar.gz]
  #   unpack: true         # unpack the selected file before testing

testing:
  framework: pytest:3      # pytest:<major>: installs the pedagog-pytest helper of that major
  # or, with the framework's own options (written unread to /pedagog/framework.yaml):
  # framework: { id: c-cpp:1, options: { language: c++20 } }
  isolation: process       # process (default) | in-process
  # Planned, not accepted yet (Testing refuses unknown keys):
  # artifacts:             # files collected after the run, e.g. a valgrind log
  #   - { id: valgrind_log, label: Valgrind output, path: /pedagog/results/valgrind.log,
  #       optional: true, visibility: after_end }

session:                   # workspace platform only
  network:                 # a session's egress; same schema as environment.network
    mode: deny             # default: deny all, whatever environment.network allows

snapshot:                  # workspace platform only
  exclude: ["*.bin", /scratch/]   # gitignore-style, like submission.exclude

# Policy suggestions — surfaced in the UI when publishing; instructor may override
policy:
  dates:
    open: "2026-09-01T14:00:00-04:00"
    due: "2026-09-01T16:00:00-04:00"
    late_due: "2026-09-02T16:00:00-04:00"   # absent = late submissions not accepted; `always` = accepted forever
  attempts: 1              # a number or `unlimited` (default unlimited)
  which_attempt_counts: latest  # latest | highest (default latest)
  workspace:               # workspace platform only; refused on an upload assignment
    time_limit: 75m        # 90m, 1h30m; optional (no limit)
    pausable: false        # Pause stops the workspace and the clock (default false)
    new_attempt: fresh     # fresh | continue (default fresh)
    submissions_per_attempt: unlimited      # a number or `unlimited` (default unlimited)
    which_submission_counts: highest        # latest | highest (default latest)
    warnings: [15m, 5m, 1m]                 # the default
    view_files: hidden     # visible | after_attempt | after_end | after_publish | hidden (default visible)
    snapshot_limit: 200MB  # the largest checkpoint or snapshot, after excludes (default 200MB)
    terminal_output_limit: 10MB  # terminal output a terminal record keeps per attempt (default 10MB)
    resources: { cpu: 2, memory: 2Gi }      # over the installation's defaults, up to its caps; optional
  # Planned, not accepted yet (an upload that says them is refused):
  late_policy:
    grace: 15m
    penalty:
      subtract:            # or: multiply: { factor: 0.9, per: day }
        amount: 10
        unit: percent      # percent | points
        per: day           # day | hour
      apply_to: final      # max (reduces max before scoring) | final (subtracted after)
      cap: 50              # max achievable score (%), optional
      except:
        - weekends
        - dates: ["2026-12-25", "2026-01-01"]
```

### The `policy:` Block

The `policy:` block is treated as a **suggestion**. When an instructor publishes an assignment, the UI surfaces these values and may prompt for confirmation or override. This key is intentionally separate from `environment:` to make clear it is not part of the container definition.

The block was called `assignment:` before. Uploads stored under the old name still read it (a rebuild of an older build); a new upload that says `assignment:` is refused with a hint to rename it `policy:`.

Besides `dates`, the block has **limits** (`core::recipe::policy`, values parsed in `core::recipe::limits` with no extra dependency):

- **For every assignment:** `attempts` (a number or `unlimited`) and `which_attempt_counts` (`latest | highest`). An attempt is one fresh try: one submission for an upload, a workspace of its own for a workspace.
- **The `workspace:` group** (workspace assignments only; jobs' upload check refuses it on any other platform): `time_limit`, `pausable`, `new_attempt`, `submissions_per_attempt`, `which_submission_counts`, `warnings`, `view_files`, `snapshot_limit`, `terminal_output_limit` and `resources`.
- Lengths are written in days, hours, minutes and seconds (`90m`, `1h30m`, `45s`); sizes with a unit (`200MB`, `1GiB`). Unknown keys are refused in every group.
- Every key but `resources` has a course override and a student's own (see Assignment Uploads, Policy). Uploads enforce `attempts` and `which_attempt_counts` (see Submissions and Grading); sessions, and with them the workspace group, come later ([plan](plans/2026-12-15-workspace-sessions.md)).
- **Attempts** (`attempts`, migration 0024): a workspace attempt will be a row of its own (number, build, state, clock, files), its submissions pointing at it (`submissions.attempt_id`). An upload is an attempt of its own, so its `attempt_id` stays null.
- **The clock** (`core::clock`, pure): an attempt ends at the earlier of (its workspace's first ready + the effective time limit) and the student's close (`late_due` if set, else `due`), plus any time staff added, which may pass the close; an end staff set wins. With no limit and no close, nothing ends it. It also says what a student starting now would get (the close cuts a late start), and the **fit check**: a time limit longer than the student's window, open to close.

### Network: Build-Time and Runtime

- `environment.network` serves as the **default** for both build time and runtime. It never changes the image: no firewall rules are baked in, and containers never need `NET_ADMIN`.
- At build time: it applies to the validation run (the reference solution against the tests); image build steps themselves keep network access for package installs.
- Omitted, it denies all egress (`mode: deny` with no rules).
- At runtime: the YAML value is the starting point, but the platform UI can override it independently. The current runtime policy is fetched from the platform and applied as a Kubernetes network policy just before handing off the container to the student. It can be updated without a rebuild.
- Schema: `mode: allow | deny`. Under `deny`, each `allow` entry is exactly one of `host` or `cidr` (IPv4/IPv6), plus optional `ports` (TCP; omitted = all ports). `hammer` validates the policy and shows it in `describe`, saying what each wildcard host rule matches.
- Host rules are RFC 1123 hostnames with an optional leading wildcard, matching what Cilium's `toFQDNs.matchPattern` means by the same patterns ([docs](https://docs.cilium.io/en/stable/security/policy/layer3/#dns-based)):
  - `example.com`: exactly that name.
  - `*.example.com`: exactly one label: `a.example.com`, not `a.b.example.com` or `example.com`.
  - `**.example.com`: any depth: `a.example.com` and `a.b.example.com`, not `example.com`.
  - A wildcard anywhere else (`*.*.example.com`, `api-*.example.com`, `***.example.com`) is refused; to allow a domain and its subdomains, list both.
- **Sessions** have their own `session.network` (same schema, default deny), so a lab can reach the internet while validation and grading stay offline. It's parsed, checked and shown by `describe` now; sessions enforce it when they arrive.
- Enforcement: `allow` and `cidr` entries map to Kubernetes NetworkPolicies (k3s and kind both enforce them). `host` entries need an egress proxy (a planned follow-up); until it exists they're accepted but **not enforced**, so those hosts stay unreachable, and `hammer upload` warns about them.

### Assignment Updates

- **Workspace assignments:** changes are allowed freely until the first student session starts. After that, the assignment is locked.
- **Upload assignments:** changes at any time prompt "Rebuild and regrade all existing submissions?"

### Result Visibility

Each test's result has five parts, each with its own visibility: `visible`, `hidden`,
`after_end` (after the deadline, or on release) or `after_publish` (on release):

| Part | What it is |
| --- | --- |
| `score` | points, and pass/fail |
| `feedback` | the checks: each rubric item's steps (the instructor's reasons, and a failed check's assert message) |
| `stdout` | what the test printed (the instructor's channel for e.g. intermediate values) |
| `error` | what went wrong: failures, exceptions, and the values the framework compared |
| `name` | the test's name (independent of `score`; results without it read as `visible`) |

- **Set in the tests only** (`@visibility` in pedagog-pytest): `visible` by default, but
  `error` waits for the deadline (`after_end`), since it can show what a test expects. To
  change what students see, change the tests and upload a new version; nothing is edited
  online, and assignment.yml has no say (a `policy: results:` block is refused).
  `hammer results show <assignment> <student>` says, for each test and part, whether that
  student sees it now and why.
- **Release:** `hammer results release` shows `after_publish` (and `after_end` early).
- **Students** tell four kinds of test apart (`core::view::student_view`):
  - a **visible test**: its score, name and the details its visibility allows;
  - one with **hidden details** (score and name shown; feedback, output and error all
    hidden now): labelled "details after the deadline", "details when results are
    released", or "details hidden" when they come at different times or never;
  - a **score-only test** (its name hidden too): listed by number, "Test 4 · score
    only" ("Unnamed test" without one). A hidden name with details shown is a visible
    test listed by number; a one-item test's item named after it is renamed too, and
    validation warns (`Results::warnings`: on the build page and in `hammer upload`)
    that the details can reveal the name;
  - a **hidden test** (score not shown now) worth points: a locked line per timing,
    each named one by name when its name shows ("handles empty list · 2 points ·
    results when released"), the rest counted ("2 hidden tests and 1 hidden part · 6
    points, plus up to 2 extra credit · results after the deadline"; "results not
    shown" for `hidden`). Hidden parts and extra credit count the same way. A test or
    part worth no points isn't mentioned at all while its score is hidden (nor does it
    keep which submission counts unsaid).

  Totals count what's shown; while some points are hidden, a score also says the real
  total ("8 / 8 now · 10 points total"; `points_total`), and once nothing is it's just
  "10 / 10" (the results page, the list rows, the course list and Home, `hammer results
  show`, and the regrade and results-updated emails: "Score: 1 / 2 now -> 2 / 2 now · 10
  points total", then "Score: 9 / 10 -> 10 / 10"). Their submissions list shows each score on what they can
  see, with a note from the current build's results (`StudentAssignmentPage.scores_note`,
  `core::view::ScoresNote`): "Scores include 2 tests with hidden details and 1
  score-only test." whenever there are any, and, while something worth points is
  hidden, "2 hidden tests (5 points) aren't included: results when released." per
  timing. `hammer results show` says the same. On the web "the deadline" carries the
  student's date as a tooltip (focusable); hammer prints it inline (`MyResults.deadline`).
  The run's notes (`run.notes`, e.g. "Your module _golden was ignored because a test
  helper has that name.") show with their results, graded or not. The trace and the
  run's own output are staff only; a run
  that couldn't be graded is a plain sentence (its code didn't load, it timed out, it
  ran out of memory, it crashed, or a problem on our side).
- **Staff** see everything, each test labelled with whether the student sees each
  part, its name included ("name hidden"), with cumulative score columns (visible, after deadline,
  after release, hidden) and a star on what each student sees now (`hammer results
  list`, `hammer results show <assignment> <student>`). The list has a row for every
  member asked for (active students by default, with or without a submission;
  dropped members and staff on request; or chosen user ids), typed as
  `core::api::ResultsPage`.
- **Outdated results:** results graded on any build other than the current one are
  outdated, even when that build's files are identical. They keep counting until the
  submission is regraded; only staff see the mark (the list, one student's results, a
  count on the overview). Uploading without `--regrade` says how many results will be
  outdated once the build is current, and making a build current without a regrade
  says how many are.
- **While a regrade is in flight** (queued or grading), a submission has no score:
  the list marks it `regrading`, and one student's results show the earlier finished
  run below it. A regrade that can't be graded counts, whatever an older build gave.
- **What counts** (`core::counting`, applied by `store`): by the student's
  `which_attempt_counts` (their own, then the course's, then the current build's file), within
  each attempt by `which_submission_counts`, then across attempts. An upload is its own
  attempt, so only `which_attempt_counts` applies there: it alone decides whether the highest
  counts (the wording, which is named, and the regrade scope). `latest` takes the
  latest by counted time; `highest` the best full score (hidden tests included), as a
  fraction of its total, from each submission's latest finished run. Ties go to the
  later one; one that couldn't be graded counts as 0; one still being graded waits
  unless nothing has finished. Staff may activate another (`hammer submissions activate
  <id>`), until the student submits again (a newer arrival ends it, and the rule picks
  again across all of them). Under `highest`, a student is told which counts (with its
  score as they may see it) once results are released, or before that once every score
  they're graded on is visible to them: each test's `score` visibility, as
  its rubric items and parts tighten it (`after_end` once their end has passed or on
  release, `after_publish` on release, `hidden` never), read from the current build's
  validation results, else any graded run's on that build (the same tests), else
  taken as hidden. Until then they're told only that their highest-scoring submission
  counts, not which: their latest stands for it on their
  pages, unless staff activated one. Their submissions list marks the one the
  rule would pick on the scores they see ("★ Best you can see", `best_you_can_see`
  on the row; `core::counting::best_you_can_see`), with a note that hidden tests
  count too, so the one that counts may be another; once which counts is named,
  the mark goes and "Counts" is on the real one. Staff see which counts and why ("counts · highest
  score"). Activating one graded on an outdated build regrades it first
  (`--tell` says who hears); it counts at once, with no score until then. Undo
  (`POST …/activate/undo`) puts back what counted and drops that regrade if it hasn't
  started. The student sees "Staff chose this submission to count".
- **Counted time:** when a submission counts as sent, for lateness and for which is
  latest; its arrival time never changes. Staff change it to any time up to now, or
  back to when it arrived (`PUT …/submissions/<id>/counted-at`, `hammer retime`); the
  submission then counts (activated if needed), and the student sees who changed it.
  Results aren't regraded.
- **History:** a staff-only audit log per student per assignment
  (`submission_history`, `GET …/results/<email>/history`, `hammer results history`):
  arrivals and who sent them, counted-time changes, activations made, undone or ended
  by a newer arrival, and finished regrades (score before and after, who asked, who's
  told). Each entry is written in the same transaction as the change; it starts with
  migration 0020 (earlier submissions have none).
- **Notices:** students are emailed what they see now, from an outbox in Postgres
  (`notices`):
  - **Regrade:** a finished regrade run marked to tell (above) mails its student (active
    students only, not staff): the score on the tests shown, before and after, and how
    many shown tests' feedback, printed output or errors changed; or the plain sentence
    if it couldn't be graded. Under `changed`, a regrade whose changes the student can't
    see sends nothing.
  - **Release:** releasing mails every active student with a submission that counts,
    without numbers (not when already released).
  - **By hand:** `hammer results notify <assignment> [--for <email>]` (instructors) mails
    the current shown score.
  - **Sending:** the api queues regrade notices every 15 s and sends due ones at most
    `PEDAGOG_MAIL_PER_SECOND` per replica, leasing each for 5 minutes so replicas don't
    double-send; a failed send retries after 1, 5 and 30 minutes, then gives up. Every
    retry is logged as a warning, giving up as an error.

---

## Image Build Pipeline

Building happens in two stages:

1. **OS base image** — platform-managed. Contains the OS and any platform-level configuration. Built in-cluster by the `jobs` service (Kaniko) from the recipes pinned into the installation and pushed to the cluster registry (e.g. `pedagog/ubuntu:22`). Rebuilt when the pinned recipes change (detected at `jobs` startup); its rebuild endpoint (`cargo xtask kind-rebuild`, or `os=<id>` for one) rebuilds them all. Locally, `hammer plan --os <os-id>` (or `cargo xtask build-base`) renders the same Containerfile for podman.
2. **Instructor image** — built when the instructor uploads the assignment archive. Starts FROM the OS base image; installs toolchains, addons, platform components (code-server for `workspace`), and locked extensions declared in `assignment.yml`. The solution is run against the test suite at this step to validate the assignment. Build-time network policy is applied during this step only.

All builds run in-cluster via **Kaniko** — no Docker daemon required. `core` renders the Containerfile from resolved recipes; the `k8s` crate submits it as a Kubernetes Job; `jobs` builds both OS base images and assignment images. Recipes are **pinned to the installation and baked** into the `jobs` image — not git-synced in-cluster; their ingredients are kept in Garage (see Ingredient Vendoring).

### Examples

Example assignments live in [pedagog-org/examples](https://github.com/pedagog-org/examples),
public, MIT for original material (third-party material, such as the UCF HSPT problems,
keeps its own terms and is credited in each example's README). pedagog pins it as an
opt-in submodule at `examples/` (`update = none`, full history): clones and
`git submodule update` skip it, so its judge data stays out of every clone and of the jobs
image, which never reads it (`.containerignore` leaves it out).

- **Validating:** `cargo xtask validate [--since REF | --all | DIR…]` builds examples with podman (the recipes' steps read `/pedagog/recipes` and `/pedagog/ingredients` while building, which `podman build --volume` mounts as Kaniko does, and `docker build` can't), runs each reference solution with the validation Job's capabilities and no network, and judges the results with core's `judge`, as jobs does. It doesn't check Kaniko, network policies or arm64 unless run there. The examples repo's CI runs it on each PR (`--since`) and weekly (`--all`, x86-64 and arm64).
- **Who reads it:** the examples' corpus test (`every_example_resolves_to_full` and the two
  containerfile tests in `core`), the kind e2e, and `cargo xtask review --assignment
  examples/<name>`. jobs' intake tests read a frozen copy, `crates/jobs/testdata/`.
- **Fetching:** `cargo xtask examples` (`git submodule update --init --checkout examples`;
  `--checkout` also moves a checkout left behind the pin). `cargo xtask e2e` and, when a PR
  moves the pointer or `--assignment` names an example, `cargo xtask review` call it.
- **Missing or stale:** the examples' tests skip with a note when it isn't checked out, and
  fail instead with `PEDAGOG_REQUIRE_EXAMPLES` set (CI sets it); they warn when the
  checkout isn't the pinned commit.
- **Merges:** examples PRs that a pedagog pointer references merge with a merge commit,
  never squashed; the repo allows nothing else. Bump pedagog's pointer only to a commit on
  examples' `main`, after recipes when an example needs a new recipe.
- **Publishing:** the repo is public, so a pushed branch is published. No student data and
  nothing from a running course; a port from a course archive gets two reviews (Claude's
  check, then the user's) before anything is pushed.

### Assignment Uploads

Assignments belong to a course: a numeric id keys them, and the `id` in `assignment.yml` is their slug, unique within the course, so courses can reuse an assignment. Instructors upload with `hammer upload <dir>` or the web UI's upload page through the api (`POST /courses/<course>/assignments`), which passes the body and its content type to `jobs`' internal `POST /internal/courses/<course>/assignments` with the uploader; hammer talks only to the api. An upload is a `.tgz` or `.zip`, or the folder's files as multipart (one part per file, named by its relative path, or one archive part). `jobs` unpacks any of them to the files, drops OS clutter (`__MACOSX`, `.DS_Store`, `Thumbs.db`, macOS's `._name` files), strips a single folder around the assignment, and packs the tree deterministically: that's what's checked and stored, so `assignment.yml` ends up at its root.

- **`hammer upload`** checks the directory locally (parses, files present, resolves when `HAMMER_RECIPES`/`--recipes` is set), then packs every regular file except VCS metadata (`.git`, `.hg`, `.svn`). Symlinks and special files are refused.
- **`jobs` is authoritative.** It opens every upload and refuses it when:
  - it isn't a gzipped tar, a zip or multipart, or `assignment.yml` isn't at its root (after stripping one wrapping folder) (400);
  - an entry is absolute, contains `..`, is duplicated, or isn't a regular file or directory (400);
  - it's over 50 MiB compressed, 200 MiB unpacked, or 10 000 entries (413; `PEDAGOG_MAX_UPLOAD_BYTES`, `PEDAGOG_MAX_UNPACKED_BYTES`, `PEDAGOG_MAX_UPLOAD_FILES`);
  - `assignment.yml` doesn't parse, a configured `files:` directory is missing, `testing:` has no tests, or it doesn't resolve against `jobs`' own recipes (422).
- **Identity:** an upload is identified by its *tree hash*, a blake3 over each file's path, executable bit and content. Timestamps, owners, entry order and other mode bits don't count, so uploading identical files again is recognized however they were packed. Archives are stored in Garage at `assignments/<course>/<slug>/<tree-hash>.tgz`, one `assignment_uploads` row per distinct tree.
- **Warnings** (accepted, but reported): `host` network rules that can't be enforced yet, packages that aren't installed yet, an in-process test isolation, a missing reference solution (validation will be skipped), and, for pytest assignments, Python module names that clash (below). They're in the upload's reply and kept with its build (`assignment_builds.upload_warnings`; a rebuild checks the stored upload again and keeps its own). The module names (`core::python`; a module is a `.py` file, or a folder with `.py` files in it, directly in the starter's, solution's or tests' folder):
  - a module in the tests named like one in the starter or the solution (e.g. `tests/linked_list.py`): the tests import their own (pedagog-pytest 3.1.1 puts test helpers first), so every student would be graded against that copy;
  - a starter or solution module named like a standard-library module (e.g. `starter/queue.py`): the tests may get Python's instead, depending on what was imported first. The names are a fixed list compiled in (`STDLIB_MODULES`: the public `sys.stdlib_module_names` of Python 3.12 and 3.15, plus the modules 3.12 removed).
- **Builds:** each accepted upload is rendered FROM the prebuilt OS image and built by Kaniko as `pedagog/assignments/<course>/<slug>:<image-hash>`, where the image hash covers the rendered Containerfile and the tree hash.
  - **The session image:** a workspace build also pushes `…:<image-hash>-session`, recorded on the build (`session_image_ref`; the staff build page names it). It's the whole environment and the starter files, but not `/pedagog/tests` or `/pedagog/solution`; the test framework stays, so students can run tests they're given. Uploads have none.
    - The Containerfile has two stages: `session` ends with the runtime (`USER student`, the entrypoint), and `grading` is `FROM ${SESSION}` plus the tests and solution.
    - In the build pod, an init container runs Kaniko with `--target=session` and pushes the session image. The main container then builds the grading image on that pushed image (`--build-arg SESSION=<ref> --skip-unused-stages`). So the grading image is the session image's own layers plus the tests and solution, whether or not the layer cache is on. Locally (`hammer plan`, podman), `SESSION` just names the stage.
    - A failed build's log joins both Kaniko runs, session image first.
  - The build context is the archive: an initContainer (`pedagog-jobs fetch-context`) downloads it through a short-lived presigned URL, unpacks it with the same checks as intake, and refuses files that don't match the tree hash.
  - Every upload builds, identical files included (the base image or pinned ingredients may have moved), replacing a finished Job of the same image; a newer upload supersedes an attempt still in flight, deleting its Job.
  - Builds have a deadline (`PEDAGOG_ASSIGNMENT_BUILD_DEADLINE`, 30 min by default).
  - Kaniko keeps a layer cache in the registry (`pedagog/cache`; `PEDAGOG_BUILD_CACHE=false` turns it off), so an upload that only changes its files rebuilds just the ASSIGNMENT FILES phase. `RUN` layers are cached by their script text and the layers before them; each layer's pinned ingredients (`ENV PEDAGOG_INGREDIENTS`) come before its steps, so a new pinned file invalidates them.
- **Validation:** after a successful build, a Job from the image runs `/pedagog/bin/run-tests --code /pedagog/solution` (isolation from `testing:`), which uploads `results.yaml` to a presigned PUT (`results/<build uid>/results.yaml`, deleted once it's judged: what it says is on the row); no solution means validation is `skipped`.
  - Test runs (validation, and grading next) live in their own namespace, `pedagog-grading`, with their own ResourceQuota and LimitRange, so a burst of runs can't starve image builds in `pedagog-builds` or the other way round. `jobs` creates them there through a Role in that namespace; the pods only ever see presigned URLs, so no credentials live there.
  - Their init steps (`await-egress`, `fetch-context`, and Kaniko's `fetch-context` and `fetch-ingredients`) run `pedagog/jobs-init`: the same binary as `jobs`, on a minimal base (~66 MB). Build pods never pull the full `pedagog/jobs` image.
  - Network policies take a few seconds to apply to a new pod. Every test-run pod's first initContainer (`pedagog-jobs await-egress`) retries a connection to CoreDNS's metrics port (`kube-dns.kube-system.svc:9153`), which every policy blocks, until it fails; only then does the run start (the pod fails if that takes over 30 s).
  - The pod starts as root with every capability dropped except SETUID, SETGID, CHOWN, FOWNER, DAC_OVERRIDE and KILL (what the launcher uses to drop to `grader`/`runner`), no privilege escalation, the default seccomp profile, and no service account token. This fits Pod Security "baseline", which `pedagog-grading` enforces.
  - Egress follows `environment.network`: label-selected policies that `jobs` installs at startup allow DNS and Garage for every test-run pod (selected by its `pedagog.io/network` label), plus public addresses for `mode: allow` (private, shared `100.64.0.0/10`, link-local and unique-local ranges, so the cluster, node IPs and the LAN, are always excluded, as is anything in `PEDAGOG_BLOCKED_CIDRS`); loopback inside the pod is never filtered; `cidr` rules get a per-run policy owned by the Job. No ingress.
  - `jobs` judges the results: missing, unparseable or inconsistent results are `invalid` (not stored); consistent results where the solution disagrees with the tests are `failed` (stored, with the mismatches); otherwise `passed`. A `passed` or `skipped` build becomes the assignment's current build; a failure never replaces it.
  - Deadline `PEDAGOG_VALIDATION_DEADLINE` (10 min), resources `PEDAGOG_VALIDATION_CPU`/`PEDAGOG_VALIDATION_MEMORY` (1 CPU, 1 GiB).
- **Policy:** the file's `policy:` block (its dates and limits) is saved on each build, so the current build's policy is the file's. The course's policy sits over it on the assignment (`policy_overrides`, edits by group: `{"dates": {...}, "attempts": 2, "which_attempt_counts": "highest", "workspace": {"time_limit": "90m", ...}}`) and applies at once, without building (`…/policy`):
  - **Dates:** `hammer policy show|set|clear` edits `open`, `due` and `late_due` field by field; the merged dates must be in order. A deadline may be set to `none`, which takes away the file's (no due date means no late window). `late_due` may also be `always`: late work is accepted forever, and the assignment never ends, so `after_end` results wait for a release. Every member sees them (and whether the assignment is open, late or closed).
  - **Limits:** the same endpoints and commands edit `attempts`, `which_attempt_counts` and, on a workspace assignment, the workspace group's keys (not `resources`, which is the file's alone), by key as text (`hammer policy set --attempts 2 --time-limit 90m --pausable --warnings 15m,5m,1m …`, `clear --time-limit`). A course's time limit is a length or `none` (no limit, whatever the file says). Workspace keys on any other assignment are refused. `GET …/policy` lists each limit in effect with where it comes from (`course`, `file` or `default`) and the file's value; a workspace assignment's reply says so and carries the file's `resources`.
  - **Students' own policy** (`student_policies`, an extension or accommodation): edits over the course's, group by group (the same JSON) and field by field, with a note and who set them. Instructors and admins set them one at a time (`PUT …/policy/students/<email>`, `hammer policy set --for`) or from a CSV (`email,open,due,late_due,note`, plus any limit columns such as `attempts` or `time_limit`, with a dry run; `hammer policy import`); graders read them (`hammer policy students`). A student's effective dates (their own, else the course's, else the file's) drive their submit refusals, lateness, window, `after_end` visibility and notices; the staff results rows use each student's own and mark them (`own_policy`). Own dates are absolute: they stay when the course's change, and the list flags any now earlier than the course's. A student's own time limit is a length, `none`, or a multiplier (`1.5x`) of the course's limit, which follows the course's changes.
  - **Runtime params:** a workspace build records its platform's runtime params (`assignment_builds.runtime_params`, migration 0026: each one's type, label, group, info, the recipe's default and the file's value). `GET …/policy` lists them in the recipe's order (`params`: the value in effect, from `course`, `file` or `default`, and the file's); `PUT …/policy` and `PUT …/policy/students/<email>` take `"params": {"file_uploads": true}`, each value checked against its param's kind (a value for a param the build doesn't have, or on an assignment without a session, is refused); `DELETE …/policy?fields=params.<name>` (or `params`) drops the course's. Those saves, and a student's own, reply with `warnings` when `web_preview` gets around a limit then in effect (see [Runtime params](#runtime-params)). They're stored in the workspace group (`"workspace": {"params": {...}}`). A student's own value replaces the course's, like any other key; an edit that no longer fits its param (the recipe changed) is passed over. See [Runtime params](#runtime-params).
  - **The fit warning:** for a workspace assignment, staff get the students whose effective time limit is longer than their window (open to their close): in `GET …/policy` (all the course's students; students' own requests leave it out), on each own policy in the list, and in an import's reply. Saving isn't blocked; staff give them their own close.
  - **Release:** `hammer results release [--undo]` or the overview's Released card (`POST`/`DELETE …/release`) shows what's `after_publish` (and `after_end` early); taking it back warns that students may have seen them.
  - **Re-uploads** keep the course's date edits and say at once where they differ from the file's; `hammer upload --take-dates` drops the course's date edits when that build becomes current.
- **Status:** `GET /courses/<course>/assignments/<slug>/builds/<build>` on the api (instructors and graders; `core::api::BuildPage`): its statuses, who started it and when, how long the build and validation took, a failure's reason in a line, validation's problems and warnings, what the tests noted running the reference solution (`validation_notes`, from its `run.notes`), the upload's warnings (`upload_warnings`), each phase's log length, and the reference solution's tests, each with what it declared and whether it went as expected. `…/builds?before=&limit=` pages through every build, newest first. Every build summary (the overview's, the list's, the course's latest) counts the warnings its page shows (`warnings`: the upload's, validation's and the notes). `hammer upload --wait` follows a build and fails on a failed build or validation. `hammer assignments list|show` lists a course's assignments and their recent builds; students see only the list.
- **Logs:** each phase's whole pod log, passed or failed, goes to Garage (`logs/builds/<build uid>/{build,validation}.log.gz`) with its line count on the build, before the phase is marked over (so a page that hears it end finds it); the row keeps only a failure's reason. Staff read a log through the api (`…/builds/<id>/log?phase=build|validation[&tail=n]`, served by `jobs`' `/internal/builds/<id>/log/<phase>`); the stored log is read only when the row has its line count, and otherwise it's the pod's log so far. The nightly cleanup deletes logs 180 days after their build ended.
  - **Live:** `…/log?phase=…&follow` streams a running phase's log as server-sent events (`lines`, `{"lines": [...]}`, then `end`, `{"running": bool}`; `running: false` at once when the phase isn't running). Each viewer gets their own Kubernetes `follow=true` stream from the phase's first line, opened by `jobs` (retrying while the pod is created or initializing) and passed through by the api; nothing is kept in memory, so any `jobs` replica answers, a late viewer sees the whole log, and a restart only drops the connection (pages reconnect and start over). Staff only (instructors and graders), checked when the stream opens. The build page and the upload page show it; `hammer builds log <assignment> <build> [--phase] [--follow]` and `hammer upload --wait --logs` print it.
  - **Colours:** logs are stored and served as the tools wrote them, terminal escape codes included (Kaniko colours its level names). The web log viewer (live and stored) draws SGR colours, bold, dim, italic and underline with the theme's tokens (`components/ansi.rs`; the 16 named colours map to `--fail`, `--pass`, `--warn`, `--info`…, 256-colour and truecolour codes are drawn as given) and drops every other escape sequence, so selecting and copying gives plain text; tests' printed output in results is drawn the same way. The download is the raw log. hammer prints logs through `anstream`: colours in a terminal, plain text to a file or pipe (or with `NO_COLOR`).
- **Making a build current:** instructors make any build that built and passed (or skipped) validation current again (`POST …/builds/<id>/current`, `{"regrade": null|"never"|"changed"|"always"}`). Whatever is going on, it cancels the build in flight (superseded, its Jobs stopped), then switches, queuing a regrade if asked; the course's dates don't change. A build whose image the cleanup deleted is built again from the same stored upload as a new build (`rebuild_of`), which becomes current once it validates. Regrades already queued against the build being replaced still run.
- **Restarts:** at startup `jobs` resumes attempts in flight from what the cluster shows (a vanished build Job fails as "interrupted"; a validation is judged from whatever results were uploaded) and dispatches uploads that never got an attempt.

### `hammer` — Build Tool

`hammer` is a CLI tool (`crates/hammer/`) — a thin wrapper over `core`'s recipe resolution and Containerfile rendering — for local inspection (`plan`) and ingredient vending (`vend`). Recipe resolution/rendering itself lives in `core`, so the `jobs` service renders in-process rather than shelling out. Recipes live in a separate `recipes` repo, pointed to via `HAMMER_RECIPES`.

**Recipe layout:**
```text
$HAMMER_RECIPES/
  os/
    ubuntu-22.yaml
  toolchains/
    ubuntu-22/
      gcc/12.yaml  13.yaml
      clangd/14.yaml
      ...
  platforms/
    ubuntu-22/
      workspace.yaml
      upload.yaml
  lib/
    vend            ← shell function installed by OS init hook
  ingredients/
    .keep
    platform/
      workspace/
        code-server.deb   ← gitignored; populated by `hammer vend`
```

The example assignments that use these recipes are in their own repo (Examples, below).

**Subcommands:**

| Command | Description |
| --- | --- |
| `hammer plan --assignment FILE` | Resolve recipes and print a Containerfile for the assignment image (`FROM` the pre-built base) |
| `hammer plan --os ID` | Print the base OS image Containerfile |
| `hammer plan --format describe` | Print a human-readable tree of phases, layers, steps and runtime instead |
| `hammer plan --show-base` | Self-contained assignment build `FROM` upstream, including the OS layer |
| `hammer plan --registry REG` | Prefix the pre-built base image (`REG/pedagog/ubuntu:22`); upstream images are never prefixed |
| `hammer vend` | Download `ingredients:` assets declared in recipes into `$HAMMER_RECIPES/ingredients/` |
| `hammer vend --platform ID` | Vend a specific platform's assets only |

Both `plan` and `vend` accept `--recipes DIR` (repeatable) to add recipe directories beyond `HAMMER_RECIPES`.

**Build phase order:** BASE (OS init) → PLATFORM → TOOLCHAIN (each followed by its addons, after the toolchains it requires) → ASSIGNMENT (`environment.steps`) → OS CLEANUP → runtime (`EXPOSE`, `USER student`, exec-form `ENTRYPOINT`). See [BUILD-ORDER.md](BUILD-ORDER.md) for what each phase runs and why.

Recipes are validated when loaded: OS arg hooks (`pkg.install`, optional `pkg.remove`) may only reference their declared `args`, every declared toolchain addon must be a real recipe sharing an OS with its parent, and so must every version a toolchain requires; requirements can't form a cycle.

### Platform Runtime

The platform recipe's `entrypoint` is a YAML list rendered as an exec-form `ENTRYPOINT`; each item is interpolated with the platform params, and an item that is exactly one list-valued `{param}` expands into one argument per element. `ports` entries are interpolated the same way and become `EXPOSE` lines, so a single `port` param drives both:

```yaml
hooks:
  build:
    params:
      port: { type: int, default: 8080 }
  entrypoint: [/usr/bin/code-server, --bind-addr, "0.0.0.0:{port}"]
  ports: ["{port}"]
```

#### Runtime params

A platform param marked `runtime: true` isn't baked into the image: it's resolved when a session starts. Its layers are the recipe's `default`, then the assignment file's (`environment.platform.params`), then the course's edit on the Policies tab, then a student's own policy (`core::recipe::runtime::layered`). The session's pod gets each as `PEDAGOG_PARAM_<NAME>` (`session_env`), which the recipe's start-up script reads.

- **Typed only:** `bool`, `int`, or `str` with `values` (one of a fixed list of lowercase words), so a start-up script never handles free text. Each needs a `default` and a `label`; `group` puts params on one line of the tab, `info` explains them.
- **Refused at load:** another type, a name that can't be an environment variable, runtime params on a platform without a session, and any build step, entrypoint or port that uses one (`{terminal}`: its value isn't known at build).
- **Shown generically:** the tab lists them from those fields alone; Pedagog never needs to know what one means.

The workspace platform's are `file_uploads` and `file_downloads` (default off, grouped as File transfer), `web_preview` (default off), `terminal` and `record_terminals` (default on). Its entrypoint is `/usr/local/bin/pedagog-start`, which refuses to start without `true` or `false` for each, adds `--disable-file-uploads`/`--disable-file-downloads` to code-server's arguments for those off, `--disable-proxy` while `web_preview` is off (the port proxy, `/proxy/<port>/`, is then a 403), and makes `/usr/local/bin/pedagog-shell` the shell. That's the student's login shell too: it runs bash only while `PEDAGOG_PARAM_TERMINAL` is `true`. Every terminal, task and debug run starts pedagog-terminal, `/usr/local/lib/pedagog-terminal/bash` (named bash because VS Code adds its shell integration only to a shell of that name): the fork's policy patch makes the terminal-profile settings (`terminal.integrated.profiles.linux`, `defaultProfile.linux`, `automationProfile.linux`) lockable by `policy.json`, and the recipe locks all three to it, so a student's own settings can't point a terminal elsewhere. It gates on `PEDAGOG_PARAM_TERMINAL` like `pedagog-shell`, then runs `/opt/pedagog/bin/pedagog shell` (which records the terminal) while `PEDAGOG_PARAM_RECORD_TERMINALS` is `true`, bash otherwise. See [the daemon's terminal records](#workspace-sessions-current).

- **`web_preview` gets around the other limits.** While it's on, a student can open a web server they run in the workspace in their own browser, and that page runs outside code-server's controls. Every limit it undermines:
  - **Downloads** (`file_downloads` off): a file server (`python3 -m http.server 8000`, opened at `/proxy/8000/`) lets the browser download any file; `file_downloads` off only hides code-server's own Download.
  - **Uploads** (`file_uploads` off): a page with an upload form saves whatever the browser sends, including what the browser fetched from the internet, so files get in even when the workspace has no internet access.
  - **The terminal** (`terminal: false`): a program run some other way (from a notebook, or a debug run in the debug console) can serve a terminal as a web page, which gives a shell anyway.
  - **Terminal records** (`record_terminals` on): a terminal served as a web page (a web terminal, or a second code-server) isn't recorded, since only code-server's own terminals are; the programs it starts are still sampled, so staff see what ran but not what was typed.
  - **Anything else** with a web page runs without the workspace's limits.
  - **Staff in a student's live workspace (a future risk).** Nothing lets staff open a student's running workspace today: they see its files through the api. If a feature ever does, a page the student serves through the port proxy would run in the staff member's browser on the workspace's origin and could act as that staff member there. Any such feature must deal with this first (e.g. force `web_preview` off while staff are in it, or give staff a separate origin).
  - **What it doesn't do:** only the student's own sign-in reaches their workspace (ForwardAuth), the ports aren't exposed outside it, and a proxied page can't read the HttpOnly `pedagog_ws` cookie: it acts only as that student, in their own workspace.
  - **Nothing is blocked:** these bypasses stay as they are; staff are warned instead. Limiting or recording what goes through `/proxy/` is deferred, tracked in [#277](https://github.com/pedagog-org/pedagog/issues/277).
  - **Warned, not refused** (`core::recipe::runtime::web_preview_note`): when `web_preview` is on while any of those four limits is in effect, a warning names each, a `- ` bullet apiece, and how it's got around, with "leave `web_preview` off for exams". The web draws a warning's `- ` lines as a list (`describe::warning_parts`; nothing else is markup, and backticks stay code). It comes with an upload (jobs' `intake`, from the file's values, else the recipe's), and with every save of the course's policy (`PUT`/`DELETE …/policy`) or a student's own (`PUT …/policy/students/<email>`, the values in effect for them), as the reply's `warnings`; reading the policy doesn't carry it. hammer prints it after every `policy set` and `clear` as a warning (its `help:` line as miette's help; hammer can't set params, so it's never narrower). A Policies popup shows it, staying open for Done, only when its save changes a runtime param (the web compares what it sends with what was there); a save of dates or other limits closes as before.
  - **An exception to "shown generically":** this warning is the one place Pedagog reads these params' meaning (`web_preview`, `file_downloads`, `file_uploads`, `terminal`, `record_terminals`), besides `record_terminals` itself (the daemon and the pod's shared process list).

### Toolchains and Addons

Assignments pin every toolchain version; the assignment file is the lockfile. A toolchain recipe declares optional addons with the versions known to work with it:

```yaml
# toolchains/ubuntu-22/gcc/13.yaml
addons:
  gdb: ["12"]
  valgrind: ["3"]
coexist: false           # true if this version installs side by side with other versions
```

An assignment selects addons per toolchain, as `gcc:13+gdb:12` or `{ id: gcc:13, allow_coexist, addons: [gdb:12] }` (the id is read like the shorthand, so `id: gcc:13!` is also allow_coexist; the old `version:` key is refused with how to write it). Resolution:

- Each addon must be a version its parent declares; it is layered right after its parent.
- Exact duplicates (same id and version, top-level or addon) are installed once, at the first occurrence.
- One toolchain at several versions is refused unless each version sets `coexist: true` in its recipe, or is marked with a trailing `!` (`gdb:15!`, or `allow_coexist: true`) on every assignment entry for it. The error lists each version's origins, its parents' declared versions and their overlap, both coexist flags, and a suggested fix.
- A toolchain recipe may **require** others, with the versions it accepts, like `addons:` (`requires: { python: ["3.11", "3.12"], pedagog-pytest: ["3"] }`):
  - The assignment's pick is used if it's an accepted version (with several picks, the newest accepted one). A toolchain the assignment doesn't pick is added at the newest version every toolchain requiring it accepts, passing over yanked ones. A pick at no accepted version is refused, naming what's accepted ("pedagog-c-cpp 1 works with python 3.11, 3.12 or 3.13, but the assignment picks python 3.10"), even when the recipes coexist.
  - Requirements are followed through chains. Required toolchains install before the toolchains requiring them; an addon brings its parent along, so requiring a toolchain's own addon is refused as a cycle.
  - `hammer plan` labels them `required by …`, and `(newest it accepts)` when the assignment didn't pick them.
- A toolchain recipe may be **yanked** (`yanked: [{ reason, note, since }]`, no `versions`: the file is one version), with `alternatives: [python:3.12]` and `cleared` reviews like a package's. Resolution refuses a yanked toolchain and suggests its alternatives, or else the versions that aren't yanked.

### Building and Running a Container Locally

1. **Vendor dev assets** (skip if pulling from source at build time is acceptable):
   ```sh
   HAMMER_RECIPES=/path/to/recipes hammer vend
   ```

2. **Generate the Containerfile:**
   ```sh
   HAMMER_RECIPES=/path/to/recipes hammer plan \
     --assignment /path/to/examples/pointers.yaml \
     --format containerfile \
     --show-base \
     --output Containerfile
   ```

3. **Build the image:**
   ```sh
   podman build \
     -v /path/to/recipes:/pedagog/recipes:ro,z \
     -v /path/to/recipes/ingredients:/pedagog/ingredients:ro,z \
     -f Containerfile \
     -t pedagog/pointers-and-memory:dev
   ```

   > **SELinux tip:** On SELinux-enforcing systems (Fedora, RHEL), bind mounts require
   > the `,z` option to relabel the source for container access. Without it, the build
   > step that reads from `/pedagog/recipes/lib/vend` will fail with "Permission denied".

4. **Run the container:**
   ```sh
   podman run --rm -p 8080:8080 pedagog/pointers-and-memory:dev
   ```

### Ingredient Vendoring

Platform and toolchain recipes may declare `ingredients:` — files their steps install,
each a GitHub release asset or a plain URL, and each pinned by its SHA-256 (required).
An ingredient is one file for every **target** (`sha256` and a source beside `output`),
or one file per target under `files:` (`linux-arm64`, `linux-x64`):

```yaml
# toolchains/ubuntu-22/pedagog-pytest/3.yaml: the same file everywhere
ingredients:
  - output: pedagog-pytest-bundle.tar.gz
    sha256: b82367ec…
    github: { repo: pedagog-org/python-pytest, asset: pedagog-pytest-3.1.0-bundle.tar.gz, tag: v3.1.0 }

# platforms/ubuntu-22/workspace.yaml: one per target
ingredients:
  - output: code-server.deb
    files:
      linux-arm64:
        sha256: 3b1c99d2…
        github: { repo: pedagog-org/code-server, asset: code-server_4.151.0-pedagog.1_arm64.deb, tag: v4.151.0-pedagog.1 }
      linux-x64:
        sha256: fba7fd09…
        github: { repo: pedagog-org/code-server, asset: code-server_4.151.0-pedagog.1_amd64.deb, tag: v4.151.0-pedagog.1 }
```

- **code-server releases:** pedagog runs its fork pedagog-org/code-server
  (`v<upstream>-pedagog.N`), pinned by sha256 in recipes' `platforms/ubuntu-22/workspace.yaml`.
  To merge upstream, cut, audit, publish or roll back a release, see
  [`PEDAGOG-RELEASING.md`](https://github.com/pedagog-org/code-server/blob/main/PEDAGOG-RELEASING.md)
  in the fork.

- **Name release assets exactly:** an exact `asset` downloads straight from the release
  (`github.com/<repo>/releases/download/<tag>/<asset>`). A pattern (`*`) needs GitHub's API
  to resolve, and its anonymous limit (60 requests an hour per address) is shared by CI
  runners and campus networks. `jobs`' tests refuse a pattern in the pinned recipes.

- **A build's target** is its machine's processor. `jobs` builds for its own (it's built
  per processor), and its Kaniko pods carry a `kubernetes.io/arch` nodeSelector so they
  run on nodes like it; `hammer plan` plans for the machine it runs on. A recipe with no
  file for the target fails the upload, naming it ("platform/workspace: code-server.deb
  has no file for linux-x64 (it has linux-arm64)"). `hammer upload`'s local check warns
  about each target a recipe the assignment uses can't build on. Grading and session pods
  aren't pinned yet: every cluster so far has one processor.

- **In the cluster** they live in Garage once per content (`ingredients/sha256/<hex>`),
  shared by every recipe and assignment that pins the same file. `jobs` downloads what its
  recipes pin for its target (checking each sha256; other targets' files aren't kept) at
  startup and every ten minutes, and a build that
  needs one not yet stored fetches it then; after that, builds never reach the internet
  for them. A file no recipe pins any more is deleted by the next pass, unless a build in
  flight declared it (each build records its ingredients). Missing ones are errors
  (GlitchTip), and builds needing them fail with "ingredient X isn't available yet".
  The first pass that leaves none missing logs `ingredients ready`; `cargo xtask
  kind-deploy` waits for it (up to ten minutes) and fails on a pass's errors.
- **A build fetches only what it declares**: its `fetch-ingredients` initContainer
  (`jobs-init`) downloads each through a presigned URL, checks its sha256, and puts it
  where `vend` looks (`/pedagog/ingredients/<type>/<id>/<file>`, or
  `<type>/<id>/<target>/<file>` for one of a file per target). `vend` itself comes in the
  build's ConfigMap, beside the Containerfile; a new `vend` rebuilds the OS base images
  (their build hash covers it), since the os layer installs it.
- **Locally**, `hammer vend` downloads every target's file into
  `$HAMMER_RECIPES/ingredients/<type>/<id>/` (per-target ones in `<target>/` below it)
  for podman builds (`cargo xtask build`). The `ingredients/` directory is gitignored
  (except for `.keep`); only `lib/` and recipe YAMLs are tracked.

Recipe steps check for the vendored file before falling back to the source URL:
```bash
if [ -f "$(vend code-server.deb)" ]; then
  dpkg -i "$(vend code-server.deb)"
else
  curl -fsSL "https://..." -o /tmp/code-server.deb && dpkg -i /tmp/code-server.deb
fi
```

### The `vend` Shell Function

`vend <filename>` resolves a vendored asset path using two env vars that hammer emits as
`ENV` instructions before each recipe section's steps:

- `PEDAGOG_TYPE` — `os`, `platform`, or `toolchain`
- `PEDAGOG_ID` — e.g. `ubuntu-22`, `workspace`, `gcc/12`
- `PEDAGOG_TARGET` — e.g. `linux-x64`, only in a layer pinning a file per target: `vend`
  looks in that target's folder first

A layer whose recipe declares ingredients also renders their pins after those two
(`ENV PEDAGOG_INGREDIENTS="pedagog-pytest-bundle.tar.gz=sha256:fef3…"`). A new pinned file changes the Containerfile, so the image's hash
and the build cache's key for every later step: a rebuild can't reuse a step that
installed the old file.

The function lives at `$HAMMER_RECIPES/lib/vend` and is part of the OS init contract
(see below). Every OS recipe's init hook must install it.

### OS Init Contract

Every OS recipe's `init` hook must fulfill these guarantees before control passes to
platform or toolchain steps. Platform recipes rely on this contract and must not
re-implement it.

| Requirement | Details |
| --- | --- |
| **`student` user** | Created via `useradd -m -s /bin/bash student`. Home at `/home/student`. Shell may be replaced later by the platform (the workspace platform's `pedagog-shell`, which runs bash only while the session's `terminal` param is on). |
| **`grader` and `runner` users** | System users without a login shell, fixed uids: `grader` (900) owns the baked hidden tests and solution (`/pedagog/{tests,solution}`, mode 0700) and runs the test harness; `runner` (901) executes student code under process isolation and can't read grader files. |
| **Workspace directory** | `/home/student/workspace` exists and is owned `student:student`. |
| **Home ownership** | Full `chown -R student:student /home/student` applied after directory creation. |
| **`ca-certificates`** | Installed. Required for TLS in package downloads and API calls. |
| **`curl`** | Installed. Used in platform build steps. |
| **`vend` function** | `install -m755 /pedagog/recipes/lib/vend /usr/local/bin/vend` — makes `vend` available in all subsequent recipe steps. |

Platform and toolchain steps must not depend on anything outside this contract and the
package manager being functional. No layer keeps apt's package index: every step that
installs (the OS install hook too) runs `apt-get update` first and removes
`/var/lib/apt/lists/*` in the same step, since removing it in a later layer wouldn't
shrink the image. Assignment steps that install do the same.

The Containerfile renderer always emits `USER student` immediately before `ENTRYPOINT`,
so the entrypoint always runs as the student user.

### Base Image Layout (in repo)

```text
images/
  base/
    entrypoint.sh    # starts code-server + daemon, performs session handoff
```

The daemon binary is copied into the image from the compiled Rust artifact at build time. The Containerfile is generated by `hammer` from the OS definition and platform recipe — it is not a static file in the repo.

Built images are stored in the cluster's internal registry, tagged by their image hash; each submission records the build it was graded against. The nightly registry cleanup (see Disk) keeps what's in use and removes the rest; a build's session image counts as in use with it. Sessions, when they arrive, will count as in use too. The instructor layer is rebuilt if the assignment is updated (subject to the update rules above).

### Package Registries: the Contract

Packages (VS Code extensions, later Python libraries) come from **registries** (Open VSX,
PyPI), each with a small registry interface Pedagog calls through a versioned Rust contract
([plan](plans/2026-12-19-packages-and-registries.md),
[interfaces](plans/2026-12-20-registry-interfaces.md)). The contract is
`crates/registry` (`pedagog-registry`), small (serde and tokio, unless a feature is on)
because registry interfaces depend on it. Each interface has its own repo, mounted as a
submodule at `registries/<id>`: so far `registries/open-vsx`
(`pedagog-org/registry-open-vsx`). An interface takes the contract crate by a git pin
(`rev`, locked by its `Cargo.lock`), so a contract change means bumping the rev there.
Before that, `cargo xtask registry-dev <id>` builds and tests the interface against this
checkout's `crates/registry` (a cargo `--config` patch of the git source), then restores
its `Cargo.lock`, so nothing changes in the interface's repo.

- **One module per contract version** (`v1`, later `v2`). Each has the types, the
  `Registry` trait, `serve` and `Client`. Everything is async: an interface implements
  `Registry` with `async fn`s whose futures are `Send`, and `Client`'s calls are async
  for every runner. New optional fields (such as the lock answer's `notes` and
  their `label`, or the context's `missing`, which older peers don't send and ignore) and new target or signal
  names don't change the number (unknown names are kept as `Other`); anything that
  breaks an older peer does.
- **Four operations:** `versions` (what exists: pre-release, licence, targets, what it
  requires), `lock` (from what's wanted and the context, the exact files, dependencies
  included, and `notes`: a few lines for people, each optionally about one package and
  what it is (`label`: `extension pack`), such as a pack member the registry doesn't
  have and left out), `verify` (does a downloaded file match its provenance) and `signals` (what
  the registry says: deprecated, delisted, a replacement). Errors are `NotFound`,
  `Incompatible`, `Unavailable { why, retry_after }` (seconds) and `Invalid`; a
  signature that doesn't match is an answer (`Verified::Mismatch`), not an error.
- **Targets** are Pedagog's (`linux-arm64`, `linux-x64`, `any`); the registry maps each
  to its own variant and names it on the file. Toolchain and platform versions
  (`python: 3.12`, `vscode: 1.151.0`) go in the context's `requires`, not the target.
  The context's `missing` (not sent when empty) is the recipe's list of packages the
  registry lacks, each with `why` and an optional `remedy`, for the interface's notes.
  `core`'s ingredient `Target` is to adopt this one.
- **Provenance** is optional: a `kind`, the signing `key`, the `signature` when it's a
  file apart (URL, sha256, size), and opaque `data` only the registry reads. Pedagog
  stores it and passes it back to `verify`.
- **An interface** is `fn main() { pedagog_registry::v1::serve(MyRegistry::new()) }`: one
  request on stdin, one answer on stdout (JSON, which nobody writes by hand), logs on
  stderr, on a single-threaded tokio runtime. Both carry `contract: 1`; another number is
  an error naming both. It exits 0 whenever it answered, errors included, so a non-zero
  exit is a crash.
- **`Client`** runs an interface per call through a `Runner`: a process (`<program>
  <operation>`, for tests and local use) or a container (`<engine> run --rm -i <image>
  <operation>`, the engine from `PEDAGOG_ENGINE`, default podman). `verify` passes the
  file's and the signature's paths; the container runner mounts their folders read-only
  under `/pedagog/verify/<role>` and rewrites the paths. Dropping a call kills its
  process. Crashes, unreadable answers and another contract come back as `CallError`s,
  with the end of the interface's log.
- **Over HTTP**, for interfaces that stay up: with the feature `listen` (axum, tokio),
  `<interface> listen` serves `POST /v1/<operation>`, taking the JSON stdin would and
  answering the JSON stdout would, and `GET /ready`, on `PEDAGOG_LISTEN` (default
  `0.0.0.0:8080`). The registry must be `Send + Sync + 'static`, since calls share it.
  Each call is its own task with a time limit, `PEDAGOG_CALL_DEADLINE` seconds (default
  15): past it the call is dropped, which cancels its upstream requests, and the answer
  is `Unavailable`. A call whose caller hangs up is dropped too, and a panic answers 500.
  `verify` is refused, since it reads files shared with the interface. With the feature
  `http` (reqwest, plain HTTP), `Client::http(url)` calls one through an `HttpRunner`,
  which waits 20 s; a non-2xx status is a crash.
- **On the instance,** an admin turns registries on (`hammer registries list | enable
  <id> [--image REF] [--env K=V]… | upgrade <id> | disable <id>`, through
  `/api/registries`, admins only):
  - `GET /api/registries` lists each registry the recipes define (jobs reads them for
    the api at `/internal/registries`), and any enabled one they no longer define: off,
    starting, ready or failed (with the reason), and whether an update is available (the
    recipes name another digest than the one running).
  - `enable` stores the registry (`registries`: `image`, `env`, `enabled_at`,
    `enabled_by`, `state`, `reason`) from the recipes' image, or `--image` (a local
    build); `env` is the interface's own variables (`PEDAGOG_…` are Pedagog's).
    Enabling one that's on replaces both, and it starts again. `upgrade` runs the
    recipes' image, keeping `env`; `disable` deletes the row. Enabling warns that the
    recipe's `network` hosts aren't enforced yet.
  - jobs' registries controller (a tick, woken by `NOTIFY`; no lock and no connection
    held across a tick, since every step is safe to repeat) keeps a Deployment and a Service (owned by the Deployment) per
    enabled registry in `pedagog-registries`, and deletes those of registries that are
    off. The interface runs `<entrypoint> listen` (`PEDAGOG_LISTEN` `0.0.0.0:8080`,
    `PEDAGOG_CALL_DEADLINE` 15) as the image's non-root user, with a read-only root
    filesystem, an `emptyDir` at `/tmp`, CPU and memory limits and a readiness probe on
    `/ready`; images are pulled if not present. After the rollout, a test call
    (`signals([])` through `HttpRunner`) makes it ready, or failed with the reason; so
    does a stuck rollout (an image that can't be pulled, a crash loop, 5 minutes).
    A failed registry waits for an admin to enable it again.
  - **The fence,** until Cilium: Pod Security `restricted` is enforced; ingress only
    from the api and jobs (its test call) on 8080; egress only DNS to kube-dns (in the
    manifests) and the public internet, without the private, shared, link-local and
    unique-local ranges or `PEDAGOG_BLOCKED_CIDRS` (`to-internet`, which jobs applies
    at startup, as test runs' `mode: allow`, so one setting fences both). jobs may
    manage Deployments and Services there, read pods and apply that policy; nothing
    else.
- **Calls through the instance:** `POST /api/registries/<id>/versions` (`{id}`), `…/lock`
  (`{wanted, context}`) and `…/signals` (`{ids}`) answer `{versions}`, `{locked, notes,
  instance_targets}` and `{signals}`, for admins and course staff (a course's
  instructors and graders) of any course; students get 403. The api calls the
  registry's Service (`PEDAGOG_REGISTRY_URL`, default
  `http://registry-{id}.pedagog-registries.svc:8080`) through `HttpRunner`, so the
  interface's own deadline (15 s, then `Unavailable`) answers before `HttpRunner`'s
  20 s. A registry's errors keep their meaning (not found 404, incompatible 422,
  invalid 400, unavailable 503); an interface that can't be reached, crashes or speaks
  another contract is a 502. A registry that's off (409), starting or failed (503) says
  what to do by role: an admin gets the command (`hammer registries enable <id>`, or
  `list` while starting), course staff are told to ask an admin.
  `instance_targets` is the one target the instance runs: `PEDAGOG_INSTANCE_TARGET`
  (`linux-arm64` or `linux-x64`, checked at startup), or else the api's own processor.
  Clusters that mix architectures aren't supported yet.
- **hammer** asks the same way: `hammer registries versions <id> <package>`, `lock <id>
  <ID[@VERSION]>… [--target T]…` and `signals <id> [<package>…]` call those routes when
  logged in to an instance, so authors pull no interface images and get the answers the
  instance's builds use. `--local` (or `--image REF`, an interface being built), or no
  instance logged in, runs the interface's image here with `Client::container` instead,
  from the recipes' image (`HAMMER_RECIPES`, `--recipes`). Errors say which was used:
  `open-vsx on the instance at <host>: …` or `open-vsx run locally (podman,
  <image>[, since no instance is logged in]): …`.
- **Locking needs no versions:** the contract's `lock` takes exact versions, so hammer
  picks them from `versions` first, the same way on both paths. A bare `ID` takes the
  newest stable version (no pre-releases) that fits the context and has files for each
  target; `ID@VERSION` pins one, and one that doesn't fit is an error naming the newest
  that does. The context's `requires` comes from the recipes: the registry recipe's
  `context.requires` (`vscode: "{platform.vscode}"`) filled from the platform it needs
  (`provides: { vscode: "1.151.0" }`); platforms that disagree, or no recipes, need
  `--requires K=V` (advanced, hidden from `-h`, applied over the recipes' values). The
  targets default to `linux-x64` and `linux-arm64`; `--target` narrows them, and
  through an instance a lock leaving out the instance's target is warned about. The
  context is read from the local recipes (`HAMMER_RECIPES`, `--recipes`) on both paths
  for now; reading the instance's comes with locks (step 5).
  hammer prints what it chose (`ms-python.python@2026.14.0 (newest that fits VS Code
  1.151.0)`), then the lock with the dependencies it pulled in, then the registry's
  notes as warnings, on both paths; a note's later lines are indented under its first:

  ```text
  note: extension pack ms-python.python: ms-python.vscode-pylance is left out.
        Open VSX doesn't have it: Microsoft licenses Pylance only for its own VS Code.
        For the same features, add detachhead.basedpyright (open source, on Open VSX).
  ```
- **`verify` stays local:** a Deployment can't mount the caller's folders, so `verify`
  over HTTP waits for builds from locks. A local build will verify with
  `Client::container`, so it needs podman or docker (`PEDAGOG_ENGINE`) and pulls each
  interface's image once.
- **Not yet:** fencing to only the registry's hosts.

### Packages in Assignments and Recipes

Assignments list packages apart from toolchains (`environment.packages`). Parsing and the
checks against the recipes exist; locks, installs and the registry interfaces come in later
steps of the [plan](plans/2026-12-19-packages-and-registries.md), so builds don't install
packages yet. `hammer plan`, `hammer upload`'s local check and jobs' intake refuse an
invalid list with every problem and its help; intake accepts a valid one with the upload
warning "packages aren't installed yet: <names>" (`hammer plan` shows it too).

- **References:** `<namespace>:<id>@<version>`, with `<toolchain>/` in front when the
  package belongs to one, or the map form. The namespace picks the registry (`vscode` →
  `open-vsx`). Ids and versions are the registry's own text; versions are compared as
  semver where they read as one (`1.2` → `1.2.0`).
- **`recipes/registries/<id>.yaml`:** `namespace`, `contract` (refused unless Pedagog
  speaks it, saying whether to update Pedagog or the interface), `interface` (`image`
  pinned by digest, `build` from a Containerfile in the recipes, or both), `network`
  hosts (host rules as in `environment.network`: `example.com`, `*.example.com` for one
  label, `**.example.com` for any depth), `needs` (`platform:` kind, `toolchain:` id), `context.requires` templates
  (`{platform.<key>}`, `{toolchain.<id>}`), `context.missing` (packages the registry
  lacks: `why`, and an optional `remedy`, each a sentence, passed to the interface for
  its notes) and `install.build`/`install.session`
  commands (`{file}`, `{files}`). A template may only name what `needs` declares, and
  every platform recipe of the needed kind must `provide` the keys it names.
- **`recipes/packages/<registry>/<id>.yaml`:** `licence`, `cached` versions (`depends`,
  and per target `linux-arm64`/`linux-x64`, or one `any`, a file's `url`, `sha256`,
  `size` and opaque `provenance`), `yanked` (`versions`: `*`, one version or a semver
  range; `reason`: `licence`, `security`, `broken`, `end-of-life`; `note`; `since`),
  `cleared` (`signal`, the exact `value` reviewed, `since`, `by`, `note`) and
  `alternatives`. A recipe may only yank or clear.
- **Platform recipes** declare `provides` (`vscode: "1.151.0"`) for registries' context.
- **`resolve_packages`** finds each package's registry and checks it: the platform the
  registry needs; its toolchain, inferred when the assignment selects exactly one
  (addons count), otherwise named; an exact version; no yank; not listed twice for one
  toolchain. Every package's problem is reported, each with a `help()` listing the ways
  to write it (each matching toolchain, the cached versions newest first, the
  alternatives). It returns each package's registry, version, toolchain, whether it's
  cached, and the registry's expanded `context.requires`.

---

## Container Lifecycle

### Workspace Sessions (current)

Behind `PEDAGOG_SESSIONS` (off by default; on in the kind overlay). What's built so far ([plan](plans/2026-12-15-workspace-sessions.md), steps 7, 8a, 8b, 8c, 9 and 11); the extension and the pages come later.

- **Store** (migrations 0028–0030):
  - an **attempt** (`attempts`) is one fresh try: its state (`starting`, `running`, `stopped`, `paused` for staff's Stop for later, `resumable` once they continue it, `ended`), its clock (`ready_at`, the first time its workspace was ready; time added; an end staff set; a Continue's time, given at the next ready) and how it ended;
  - a **session** (`workspace_sessions`) is one pod's lifetime for an attempt: its host's 4-character code, its pod, when it was ready and stopped (and why: `ended`, `idle`, `stopped`, `restarted`, `lost`, `failed`), the daemon's last heartbeat and token hash, the newest tab's cookie hash and a pending one-time link. At most one live (not stopped) session per attempt, and per host;
  - **starts wait** in `session_queue`, oldest first;
  - staff changes (`time_added`, `end_set`, `stopped`, `continued`, `ended`, `restarted`) go in the student's History in the same transaction; an attempt the clock or the student ends is recorded as `ended` too;
  - a trigger announces every attempt's and session's change as the student's (`what: "session"`) on the live-update channel;
  - **copies of the workspace** (migrations 0032–0033): `workspace_snapshots` holds each copy (`checkpoint`, `submit` or `final`; its manifest's object key, file count and bytes; a submit's submission), with at most one checkpoint (the latest replaces it) and one final per attempt; the final's manifest key is also the attempt's `final_manifest`. `workspace_blobs` lists the contents Garage holds, by SHA-256. A build records its `snapshot.exclude` (`assignment_builds.snapshot_exclude`), which its sessions' daemons follow, and its `submission_dir` (`assignment_builds.submission_dir`, NULL for the workspace itself);
  - **terminal records** (migration 0034): `terminal_records` holds each attempt's latest terminal record (its object key, the counts of terminals, commands and programs outside a terminal, and all the output written), replaced with each checkpoint's until the final one, which is kept.
  - **workspace submissions** (migration 0035; 0034 is the terminal records'): a submit from a session is a submission with its `attempt_id`, `source = workspace` and `counts_as_attempt = false` (the attempt is the unit; `submissions_per_attempt` caps them per attempt, checked under the attempt's advisory lock while recording, "you've submitted 3 times this attempt, which is all it takes"). An admin's delete of an attempt's files marks its copies deleted (`deleted_at`, `deleted_by`, `deleted_reason`) and records `files_deleted` (the attempt, how many copies, the reason) in the student's History; the submissions stay.
- **The clock** is the server's alone (`core::clock`): an attempt ends at the earlier of (first ready + the time limit) and the close, plus time added; an end staff set wins. It keeps running while the workspace is stopped, lost or idle; only Stop for later stops it.
- **The sessions controller** (jobs, `sessions.rs`): every 2 s, or when a start is queued or a session stops (ending, reconciling and each admission each take an advisory lock, so one replica does it, in a transaction of their own that their queries run on, so a tick never holds one pooled connection while waiting for another):
  - ends attempts whose end has come (`time` or `close`); their session stops;
  - stops sessions with no tab for 10 minutes (the daemon's heartbeat; the idle clock starts when the session is ready, so one whose tab never connects stops 10 minutes after its start) and those whose pod went away or wasn't ready within 10 minutes; the attempt can be started again;
  - marks a session ready when its pod is, which starts the attempt's clock on its first;
  - deletes every session pod that isn't its live session's (its Service and IngressRoute are owned by the pod and go with it; the attempt's volume stays), except that an ended attempt's pod is kept up to 60 s for its daemon's final copy, and a session stopped for idle keeps its pod up to 60 s for a last checkpoint (while it's still the attempt's latest);
  - admits queued starts while `session-quota` has room, counting each session's daemon (and waits when the API says the quota is exceeded); each admitted session gets a fresh token (32 random bytes), whose blake3 hash the store keeps, set in the transaction that admits it.
- **Final copies** (jobs, `finals.rs`, every 15 s): an attempt that ended in the last 7 days with no final copy, whose pod is gone (or was held its 60 s), gets a Job `ws-final-<attempt uid>` (labelled with the uid, by which the loop knows it, and the attempt's id): the daemon image's `final` step, as the student (uid 1000), mounting the attempt's volume read-only, with a token of its own (the session's token hash is replaced, so its daemon's stops working; the Secret is owned by the Job). It's retried twice within 15 minutes, removed 10 minutes after it finishes, and made again while the final copy is missing.
- **Retention** (jobs, `finals.rs`, the same tick): once an ended attempt's final copy is stored, its volume is deleted (when no pod of its latest session and no final Job still uses it) and its checkpoint row with it; a continued attempt refills from the final copy instead (`GET /api/session/checkpoint` answers with the latest checkpoint, else the final). The copies' contents stay in Garage for now: they're shared by hash across copies, so deleting them waits for a sweep that knows which are still used (#246).
- **A session's objects** (`k8s::sessions`), in `pedagog-sessions`:
  - the attempt's volume (`ws-attempt-<attempt uid>`, 1 GiB by default; its name is stored on the attempt), mounted at `/home/student/workspace`; an empty one (a fresh attempt's, or one whose volume was lost) gets the attempt's checkpoint back, else the starter files, from init containers;
  - `~/history` (`/home/student/history`), an emptyDir (768 MiB) the daemon fills, read-only in the workspace container;
  - the pod `ws-<session>`, with no service account token or service links, and every container without privilege escalation or capabilities:
    - `workspace`: the build's session image (code-server), run as `student` (uid 1000), with the policy's `workspace.resources` (else the namespace's defaults) and the runtime params (`PEDAGOG_PARAM_*`), nothing else; `/opt/pedagog` is mounted read-only. While `record_terminals` is on, the pod shares one process list (`shareProcessNamespace`), so the daemon sees the student's programs (their command lines; it runs as another user, so it can't read their memory or environment), and the daemon is told so (`PEDAGOG_PARAM_RECORD_TERMINALS`);
    - `daemon`: `pedagog/daemon`, as its own user (65532; the pod's `fsGroup`, the student's group, lets it read the token), with 10m CPU and 48 MiB requested (250m and 128 MiB limit: a first copy of 224 MB in 11,000 files measured 2.1 s of CPU and 19 MB, 50,000 small files 7.2 s and 48 MB); only it is told the api's address (`PEDAGOG_API`, resolved by jobs, since session pods have no DNS) and mounts the token (`/var/run/pedagog/token`); it reads the workspace (read-only) and writes `~/history`;
    - init containers: `refill` (`pedagog-daemon refill`, as the student, with the token) fetches the attempt's latest checkpoint into an empty volume (beside it, then moved in, so an interrupted refill starts over; it waits up to 2 minutes for the token to be recorded); `starter` copies the starter files into `~/history/starter`, and into the volume if it's still empty; `tools` (`pedagog-daemon install /opt/pedagog`) copies the `pedagog` command into an emptyDir at `/opt/pedagog/bin` (later the extension too);
  - the token Secret `ws-<session>-token` (immutable), owned by the pod;
  - a Service, and an IngressRoute for `<assignment>-<code>.<domain>` through the `session-auth` ForwardAuth Middleware, with the `ws-tls` certificate.
- **The api** (`sessions.rs`; every endpoint 404s while sessions are off):
  - students: `POST /api/courses/{c}/assignments/{a}/sessions` starts a fresh attempt's workspace or continues the open one's (the current build needs a session image; the dates must accept it; a start the close would cut short needs `confirm_short`); `GET …/sessions/mine` is their latest attempt (its queue position, end and host; when it was queued, stopped and ended; the time saved while stopped for later or granted to continue; staff's message with its author and time) or what a fresh one would give them, with their time limit and attempts used of their limit; `POST /api/courses/{c}/sessions/{id}/open` is a one-time link (60 s) to their ready workspace; `…/end` ends their attempt;
  - staff (graders and instructors alike), each in the student's History: `…/time` adds time, takes it away or sets the end (an earlier end at least 2 minutes from now), saying when the new end passes the close; `…/stop` (stop for later, keeping what's left), `…/continue` (what was left, `minutes` or `until`), `…/end` (with a message) and `…/restart` (a new pod on the same volume and host);
  - the daemon, with its session's token (`Authorization: Bearer`; not a sign-in token) and its student's permissions (a wrong token or a stopped session's is a 401; once the student has left the course, a 403):
    - `GET /api/session/stream`, server-sent events (types in `core::api`): `state` (the session, as its student sees it, and the server's time) first and on every change, `clock` (the server's time) every 10 s, and `notice` when staff (or the clock) change the attempt (its History kind, with staff's message for a stop or an end; their notes stay in History). It follows the live-update channel (the student's changes and the assignment's), re-reading the session on each and every 10 s, and ends after the state that says the session has stopped;
    - `POST /api/session/heartbeat {last_tab}`: when code-server last had a tab, which the idle stop reads;
    - **copies** (`files.rs`; Garage's `pedagog-workspaces` bucket, `files/sha256/<hash>` and `files/manifests/<hash>.json`, with the api's own key `garage-workspaces-key`, which reads and writes only that bucket): `POST /api/session/snapshots {kind, manifest}` answers with the contents Garage lacks, or, once it has them all, stores the copy (201); a checkpoint or submit copy over the course's `snapshot_limit` (200 MB by default, counted after excludes) is a 413 naming the biggest folders. `PUT /api/session/blobs/{sha256}` streams one file's contents, checked against its hash. A stopped session's token may send only its ended attempt's final copy, once, or, stopped for idle, one last checkpoint (still under the limit), or, for 60 s after its attempt's end, a submit made before the end. A `submit` copy comes only with its submission: `POST /api/session/submissions {snapshot, submission, submitted_at}` checks both manifests (the snapshot against `snapshot_limit`, 413; `submission_dir`'s files against the api's upload limit; `submissions_per_attempt`, 409), answers with the contents Garage lacks from either, then reads `submission_dir`'s files from the bucket and sends them to jobs as a `.tar.gz` (executable bits kept; jobs never holds the workspaces key), stores the snapshot as the submission's `submit` copy, and answers with the receipt, when it counts, lateness, the copy and the submissions left (201). It counts now; a submit in the grace counts when it was made. `GET /api/session/snapshots` lists the student's copies at the assignment, `…/snapshots/{id}` is one's manifest, `…/snapshots/{id}/blobs/{sha256}` one of its files, and `GET /api/session/checkpoint` the attempt's latest checkpoint, else its final copy (404 if neither). Copies an admin deleted aren't served; the list keeps their submit and final copies, marked `deleted_at` and with no files, so `~/history` and restoring can say so;
    - **the `pedagog` command's asks** (`command.rs`, a live session only): `POST /api/session/end {submitted?}` ends the attempt as its student (`student`; `submit_end`, Submit and end, when `submitted` is a submission of this attempt's) and answers with the session; `GET /api/session/attempts` lists the student's attempts at the assignment (state, start, end and how it ended, each one's submissions as the student sees them), with the attempts and submissions limits and which counts; `GET /api/session/results[?submission=N]` is the student's own results, as `…/my-results` gives them;
    - **terminal records** (`records.rs`; `terminal-records/<attempt uid>/checkpoint.json` and `…/final.json` in the same bucket; types in `core::terminals`): `PUT /api/session/record {final, record}` saves the attempt's record, capped again to the student's `terminal_output_limit` (10 MB by default; past it, the first and last megabyte, the gap marked; commands and programs always kept), and answers when it was saved and the limit; `GET /api/session/record` is the record so far (an earlier pod's, to carry on from) and the limit. Like copies, a stopped session's token may send only its ended attempt's final record (before its final copy) or, stopped for idle, one more; a final record is never replaced;
  - **`view_files`** (`files.rs`, the policy's `workspace.view_files`): students see an earlier attempt's copies, and download its workspace submissions, only as it allows (`visible`; `after_attempt`, once that attempt ended; `after_end`, once the assignment closed for them; `after_publish`, once results are released; `hidden`, never); their running attempt's are always theirs. Otherwise a 403, "this assignment doesn't show you those files now". Staff see everything;
  - **admin delete:** `DELETE /api/courses/{c}/attempts/{id}/files {reason}` (admins only; the attempt must have ended; a reason is required) deletes an attempt's copies (see the store above) and answers how many;
  - **ForwardAuth**, `GET /internal/forward-auth`, for Traefik, served only on the api's internal port (`PEDAGOG_INTERNAL_LISTEN_ADDR`, 8081, the Service's `internal` port). The public Ingress routes to 8080, where `/internal` doesn't exist (404): a request carrying the one-time link (`?pedagog_link=`) is redeemed for the host's own cookie (`pedagog_ws`, HttpOnly, Secure) and a redirect without the link, absolute on the session's own origin (Traefik resolves a relative `Location` against the api's address); it makes its tab the newest, and older tabs' cookies are turned away. Otherwise the request needs the newest tab's cookie, a ready session and a running attempt before its end; anything else is a 401. The app's sign-in cookie never reaches a session host.
- **Workspace submit intake** (jobs, `POST /internal/attempts/{attempt}/submissions?at=`, a `.tar.gz` of `submission_dir`'s files): graded like an upload but against the attempt's build (not the current one); the rebuildable folders (`.git`, `node_modules`, `.venv`, `__pycache__`, `target`) are dropped first (counted on the receipt as `rebuildable`), then the `submission:` rules apply, with no unpacking and no wrapping-folder strip. `submissions_per_attempt` past its limit is a 409.
- **The daemon** (`crates/daemon`, the `pedagog/daemon` image, built from jobs' Containerfile with `--target daemon`): Pedagog's own process in each session pod. It:
  - keeps one stream to the api (`PEDAGOG_API`), reconnecting with backoff (1 s doubling to a minute, with jitter; a stream silent for 45 s is dropped), and mirrors the session, the server's clock (the difference from its own) and the notices;
  - polls code-server's `/healthz` every 15 s and passes its `lastHeartbeat` (which moves while a tab is connected, not for `/healthz`) on as the heartbeat when it moves;
  - copies the workspace by `core::snapshot`'s rules (`snapshot.exclude`, and rebuildable folders: `.git`, `node_modules`, `.venv`, `__pycache__`, `target`; links aren't followed), rehashing only files whose size or time moved, and sends only the contents the api lacks: a checkpoint every 2 minutes if anything changed (one over the limit, or files it can't read, are warnings in `/v1/state`), a last one when its session stops for idle, and the final copy once the attempt has ended;
  - fills `~/history` with the student's final and submit copies at the assignment (`attempt-<n>/final`, `attempt-<n>/submit-<time>`), each contents kept once (`.files/`) and hard-linked, up to 512 MiB: newest first, the oldest pushed out when it's full (a restore fetches its copy again; the copy being restored from stays). A copy an admin deleted keeps only `DELETED.txt` in its folder ("Deleted by an admin on …"), its files and contents gone;
  - keeps the attempt's **terminal record** while `PEDAGOG_PARAM_RECORD_TERMINALS` is `true` (`record.rs`, `procs.rs`; a best-effort record, not proctoring): each terminal's `pedagog shell` registers with it (`POST /v1/terminals`, its pid; a key to write with) and streams its commands and output (`POST /v1/terminals/{id}`), timestamped and labelled by terminal; it samples `/proc` four times a second and lists programs outside a terminal (not under a registered `pedagog shell`: one is checked to be `pedagog shell` by its command line when it registers, while it waits for the answer, then known by its pid and start time, since it renames its command line after; not code-server's own, not its own user's) by command line (it reads every process's command line through the pod's shared process list, which is accepted: as another user it can't read their environment or memory), first and last time and runs, once one has lasted a sample (no output). The record carries on from an earlier pod's (`GET /api/session/record`), goes to the api with each checkpoint when it changed, and as final before the final copy (or before the idle stop's last checkpoint, as a checkpoint), each time written as text to `~/history/attempt-<n>/terminals.txt`; output past the policy's `terminal_output_limit` keeps its first and last megabyte. Without the param, `/v1/terminals` is a 404 and nothing is sampled. What it misses: output only in the debug console or a notebook's cells, a program that starts and ends between samples, and a task that names its own shell (its command line is listed). `/v1/state` says it's on (terminals and programs counted, when it was saved, its text's path), so the student can be told;
  - serves the `pedagog` command and the extension on `127.0.0.1:7417` (`core::api::local`): `GET /health`, `GET /v1/state` (connected, the session, the clock, whether code-server answers, the notices, the latest checkpoint, the final copy and warnings), `GET /v1/clock` (the server's time, the end, what's left), `GET /v1/restore` (the copies, each with its folder in `~/history`) and `POST /v1/restore` (a copy by id, an attempt's final, a submission's, or `undo`): it keeps the workspace as it is in `~/history/undo` and says what to copy from where and what to remove, which the student's own process applies (the daemon can't write the student's files); with `preview` it only says what it would take, keeping nothing in `undo`. `POST /v1/submit` walks `submission_dir` (`PEDAGOG_SUBMISSION_DIR`, from the build; rebuildable folders dropped, `snapshot.exclude` not applied) and the whole workspace (the snapshot rules), sends both manifests and the contents the api lacks to `POST /api/session/submissions` with the session's time, and answers with the receipt (201), a 413 over the snapshot limit, or the api's refusal. `POST /v1/end`, `GET /v1/attempts` and `GET /v1/results[?submission=N]` go to the api's `/api/session/end`, `…/attempts` and `…/results` with the session's token, the api's status and body passed back as they are (502 when the api can't be reached). A restore's plan names the workspace its paths are relative to; restoring a copy an admin deleted is a 410 that says so.
  - **Trust:** the daemon's localhost API has no gate of its own. Student code runs in the same pod and shares its network, so it can call the daemon exactly as the student could through the command; a gate would only keep out what the student is allowed anyway. So the daemon does only what the student could do themselves, through the api with the student's permissions, and never serves its token. What keeps the token from student code is the container boundary: only the daemon's container mounts the Secret, runs as another user, and has the api's address; the student's container has neither. The daemon never holds object storage (Garage) credentials: files go to the api.
- **`pedagog shell`** (`crates/cli`, `shell.rs`; the `pedagog` command in `/opt/pedagog/bin`): every terminal's shell while the session records terminals. It opens the terminal with the daemon (`POST /v1/terminals`, its own pid, and a task's `-c` command), then runs `/bin/bash` in a pseudo-terminal of its own (`rustix`), passing input, output and the window's size through, and sends the daemon the output (in batches every 200 ms, never cutting a character) and each command line. An interactive shell gets an rcfile: the start-up file bash was given (`--init-file`: VS Code's shell integration, which reads `~/.bashrc` itself and works as in any terminal), else the student's `~/.bashrc`; then a PS0 hook that marks each line from bash's history with a private escape code (`ESC ] 6973 ; shell's pid ; number ; line BEL`), which the wrapper takes out of the output; `HISTCONTROL`, `HISTIGNORE` and `PS0` are read-only, so every line is in history. A bash started in the terminal (`bash`, `bash -l`, one a program starts, as `os.system("bash")`) lists its commands in the same terminal: the workspace's root-owned `/etc/bash.bashrc`, which Ubuntu's bash reads in every interactive shell, runs `pedagog shell --hook $$`, which gives it the same hook only when a recorded terminal's wrapper is among its ancestors (nothing anywhere else, nor in the terminal's own shell, whose rcfile has it), locked at its first prompt (`PROMPT_COMMAND[9]`), after `~/.bashrc`, whose `HISTCONTROL=ignoreboth` would otherwise meet a read-only variable. Not covered, their output still kept: `sh` (dash, which has no PS0), `bash --norc`, and a shell that unsets the hook's `PROMPT_COMMAND` entry before its first prompt (then it isn't locked). It prints a line telling the student the terminal is recorded. VS Code takes a tab's title and shell type from the command line of the foreground process in its terminal (node-pty reads `/proc/<tcgetpgrp>/cmdline`), which is the wrapper, so the wrapper renames its own command line to the first part of the one in front in bash's terminal (`/bin/bash`, `python3`), at most every 100 ms as output comes, the way PostgreSQL and nginx rename theirs: it writes its `argv` memory (`arg_start`–`arg_end` in `/proc/self/stat`) through `/proc/self/mem`, keeping the last byte NUL; a path too long for that room shows its last part, as VS Code would anyway. Under a `pedagog shell` already (a process named `pedagog`, by its `comm`, in its process tree), or when the daemon says terminals aren't recorded (404) or doesn't answer, it's plain bash. Piped input works too: at its end, the terminal gets end of file.
- **The `pedagog` command's other commands** (`crates/cli`; each through the daemon on `127.0.0.1:7417`, over the same small HTTP/1.1 client as `pedagog shell`; refusals print `error:` with the daemon's or the api's words, then a `help:` line that fits):
  - `pedagog submit` (`POST /v1/submit`): what was submitted, what the rules or rebuildable folders left out, the submissions the attempt still takes, that the snapshot can be restored, and whether it counts now (from `/v1/results`); `--watch` follows grading every 2 s to the results; `--end` asks first (unless `--yes`), then ends the session as Submit and end. `--watch` and `--end` don't go together, since ending closes the workspace;
  - `pedagog results [N]`: the submission that counts, or N: its state, or its score and each test as the student may see it (what failed, the error's first lines), and what's hidden until when;
  - `pedagog attempts`: each attempt (state, how it ended) with its submissions, all oldest first (score shown, late, which counts), what's left, and the counting rules in words;
  - `pedagog end [--yes]`: says the time left and the attempt's latest submission (or that it has none: ending doesn't submit), asks, then ends; without a terminal it needs `--yes`;
  - `pedagog restore` lists the copies, oldest first (those an admin deleted say so); `--attempt N`, `--submission N` or `--undo` asks the daemon for the plan and applies it as the student. If it would overwrite or remove the student's files (a file it adds doesn't count), it first previews the plan and asks, naming how many and the first five; `--yes` skips the question, and without a terminal it needs `--yes`. Applying it: files copied out of `~/history` made writable (executable if they were), removed files' emptied folders removed too, and any path outside the workspace refused.
- **Settings:** the api's `PEDAGOG_SESSIONS` and `PEDAGOG_SESSION_DOMAIN` (as jobs'); jobs' `PEDAGOG_SESSIONS`, `PEDAGOG_SESSION_DOMAIN` (e.g. `ws.localhost:18443`; required when on; the port is for links), `PEDAGOG_SESSION_DAEMON_IMAGE` (the `pedagog/daemon` image; required when on; its tag follows jobs' in the prod overlay), `PEDAGOG_SESSION_NAMESPACE`, `PEDAGOG_SESSION_API` (the api's Service, `pedagog-api.pedagog-system.svc:8080`) and `PEDAGOG_SESSION_VOLUME`; the api's `PEDAGOG_S3_*` (Garage's `pedagog-workspaces` bucket and its key, for copies; required when sessions are on).

### Workspace Sessions (earlier design)

The rest of this section and the state machine below are the earlier design, kept until the plan's later steps replace them.

1. Student clicks start in the web UI (within the configured window). Provisioning begins immediately; the student is redirected once the container is ready.
2. The platform mounts the student's persistent NFS volume, injects a session auth token, and starts code-server and the daemon inside the container.
3. The current runtime network policy is fetched from the platform and applied as a k8s network policy before the container is handed off.
4. Traefik routes the student to their container's code-server instance.
5. The SEB Browser Exam Key is verified on every request — requests not originating from a correctly configured SEB instance are rejected.
6. On disconnect, the container remains running. The student reconnects to the same container.
7. On submission or time expiry, the daemon signals the platform via the API, the workspace is snapshotted, the test suite runs, and the container is torn down. The platform is responsible for NFS teardown.

### Workspace Session State Machine

```text
Pending → Provisioning → Ready → Active ↔ Disconnected
                                        → Submitted
                                        → Expired
                                        → Terminated
```

- `Pending` — student clicked start; session record created, provisioning not yet started
- `Provisioning` — container being created, NFS volume mounted, code-server and daemon starting; student waiting for redirect
- `Ready` — container up; redirect sent; waiting for first connection
- `Active` — student connected and working; daemon heartbeat live
- `Disconnected` — student connection dropped; container still running; waiting for reconnect
- `Submitted` — student triggered submission; test suite ran; results collected; container torn down
- `Expired` — `deadline_at` passed; container torn down by watchdog
- `Terminated` — manually killed by instructor or admin

### Submission-Only Mode

1. Student uploads files or an archive via the web UI.
2. A job row is written to the DB and a `NOTIFY` is fired. A runner picks it up via `SELECT ... FOR UPDATE SKIP LOCKED` and begins processing.
3. A container is provisioned from the assignment image, the submission is mounted (and unpacked if configured), the test suite runs, and results are collected.
4. The container is torn down immediately after the run.

### Submission Job State Machine

```text
Queued → Claimed → Provisioning → Running → Collecting → Completed
                                                        → Failed
                                                        → TimedOut
```

- `Queued` — job row created; no runner has claimed it
- `Claimed` — a runner holds a lease (`lease_expires_at`) and is beginning work; renewed periodically
- `Provisioning` — runner is creating the k8s pod for the test run
- `Running` — test suite executing; runner streaming logs
- `Collecting` — test finished; runner reading `/pedagog/results/`, gathering artifacts, writing results to DB
- `Completed` — results stored, artifacts collected, container torn down
- `Failed` — something went wrong at any stage
- `TimedOut` — job exceeded allowed duration or sat in `Queued` past a max wait threshold

Runners are long-lived services with two concurrent loops:

1. **Job loop** — `LISTEN` on Postgres for new job notifications; claim via `SELECT ... FOR UPDATE SKIP LOCKED`; process
2. **Watchdog loop** — periodic tick scanning for: expired leases (reset to `Queued`), jobs past `deadline_at` (`TimedOut`), sessions past `deadline_at` (`Expired`), provisioning stuck > N minutes (`Failed`)

If a runner crashes, its leases expire naturally and other runners pick up the uncompleted jobs.

### The In-Container Daemon

A process running inside every student container, responsible for:

- Sending periodic heartbeats to the platform API
- Listening for submission and time-expiry signals from the platform
- Triggering the submission flow (snapshot workspace, invoke test runner, report results)
- Enforcing time limits locally as a fallback if the platform signal is not received

Communication is via direct API calls to the platform, authenticated using a session token injected at container start.

### Persistence

Student workspaces are stored on shared NFS storage. Each student gets a per-assignment volume mounted into their container. The platform server sets up the NFS volume before handing off to the container, and is responsible for teardown. This allows containers to be rescheduled to any node after a disconnect or node failure without data loss. Running process state (open terminals, etc.) is not preserved across reconnects — only the filesystem.

---

## Submission & Testing

On submission (from a `workspace` session or an `upload`):

1. Workspace or uploaded files are collected per the `submission:` config.
2. The test suite runs inside the container against the submitted state. All test output is written to the platform-defined `/pedagog/results/` directory.
3. The test helper writes `/pedagog/results/results.yaml` in the standard results format, and the platform reads it.
4. Configured artifacts are collected from declared paths (planned).
5. Result visibility policy is applied — student sees what the assignment allows.

### Submissions and Grading (current)

Students submit with `hammer submit <assignment> <files>` through the api (`POST /courses/<course>/assignments/<slug>/submissions`), which decides who may submit what and passes the files to `jobs`' internal endpoint. Only `upload` assignments take them; `workspace` assignments submit from sessions (see Workspace Sessions).

- **Who and when:** a submission belongs to a user (`user_id`; a few early rows keep an opaque `student_id` from before the api, read-only), records who sent it when someone else did (`submitted_by`), and counts at `counted_at` (lateness, and which is latest), apart from when it really arrived (`created_at`).
- **Acceptance:** a student's own submission is accepted from the assignment's `open` until its `late_due` (or `due`), by the dates of its current build; refusals say why (not open yet, deadline passed, no dates set). Instructors', graders' and admins' own submissions are marked `staff` and accepted whatever the dates (graded and regraded, never notified). Staff may also submit for a student (`--for`), accepted whatever the dates, counted `--at now`, `last` (the student's latest counted time) or a given time; it always counts (activated when its counted time isn't the latest), and the student sees who submitted it. `--skip-rules` (`?skip=required,size`) skips the assignment's required files and size limit for it (the platform's own limit stays), noted on the receipt.
- **Attempts:** each upload is one attempt. A student's own upload past their `attempts` (their own, then the course's, then the file's) is refused (403), naming the assignment and how many they had ("Linked List takes no more submissions from you: you've used all 3 of your attempts"). Students see what's left beside the submit control and in `hammer submit`'s receipt ("2 of 3 attempts left"; at none, "No attempts left" with the control off and why; nothing when unlimited); the assignment isn't `accepting` then. The check: jobs checks before taking the files in, and again under an advisory lock on the student and assignment while recording, so two at once can't both pass. Submissions staff send for them use one of the student's attempts unless staff untick "Count toward their attempts" (`hammer submit --for … --not-an-attempt`, `?attempt=false`), recorded in `submissions.counts_as_attempt`. One that counts when the student has none left is refused (409, "this would be attempt 4 of their 3") unless staff go over their limit ("Go over their limit" in the popup, `--over-limit`, `?over_limit=true`); one that doesn't count is never held back. Under `highest` with nothing graded yet, the latest counts until a run finishes.
- **Late** isn't stored: it's computed when shown, from the counted time and the dates in effect then ("late by 2 hours 14 minutes"), so moving a deadline changes it.
- **What students see:** their submissions, receipts, statuses, lateness and who submitted them (`hammer submissions <assignment>`; the api adds the score each one shows them now), and their results as visibility allows (`hammer results show <assignment>`; see Result Visibility). Staff see everything, including both times and raw scores (`--for <email>`).
- **Downloads:** a submission's files as kept (after the rules), as a `.zip` dated when it arrived, named `<assignment>-<email before @>-<counted time>.zip` (`GET …/submissions/<id>/download`, `hammer download <assignment> [--for <email>] [--submission <id>]`). Staff zips add `.pedagog/results.yaml`, the graded run's results file (none while grading or when it couldn't be graded); students' never do. Staff also take a class at once (`GET …/assignments/<a>/download`, `hammer download --all [--extract]`): every counting submission the dropped/staff toggles cover, a folder per email, streamed from jobs as it's built (`POST /internal/archives`), refused past 2 GB of stored files.
- **Export:** `GET …/assignments/<a>/export.csv` (`hammer results export`, staff) has a row per member the toggles cover (search and filters don't narrow it): email, name, kind, status (graded, couldn't be graded, grading, not submitted), the four stage scores with their maxima from the current build's reference run in the header, counted and arrival times, late minutes, submission, build, outdated, who activated or sent it, and the failure; `?tests` adds each current-build test's points. Rows being graded have empty scores.
- **A student's assignments:** the assignment list and one assignment give students the dates in effect, the window as a value (`open`, `open_late`, `upcoming`, `closed`, `no_dates`) beside its sentence, whether a submission now would be taken, and their submission that counts (status and shown score); one assignment adds what a submission must be (required paths, the size limit: the assignment's, capped by the api's upload limit; whether an archive is unpacked and a wrapping folder stripped), so the UI can check files before sending. `GET /api/me/courses` gives Home every course with what needs you: for students, what's open and due within a week, open late, or opening within a week, soonest first; for staff, a latest build that failed (instructors), students whose submission that counts couldn't be graded, builds and regrades under way, and what's due within a week with how many active students have submitted.
- **Intake:** `POST /internal/courses/<course>/assignments/<slug>/submissions?student=<id>` takes several files or one `.zip`/`.tar.gz`, normalizes them with the assignment's `submission:` rules (unpack, drop OS clutter, strip a wrapping folder, include/exclude, required files, size), stores the tree in Garage, pins it to the assignment's current build, and queues a grading run. Refused (409) while there's no usable build. The reply is a receipt: files kept and ignored, and the queue position.
- **Admission:** validation and grading runs wait in a Postgres queue (`run_queue`), submissions and validations ahead of regrades. One `jobs` replica at a time (under an advisory lock) releases the next run, but only while one more run fits `pedagog-grading`'s ResourceQuota and no test run is waiting for a node (a Job without its pod, or a pod not yet scheduled). It wakes when a run is queued or a test run ends (Postgres `NOTIFY` on `pedagog_run_queue`, sent in the queueing transaction, so every replica hears it on commit; jobs' controllers share one listener, on a connection of its own outside the pool), 250 ms after a release, and otherwise every two seconds, so the pace follows the cluster's real capacity; `PEDAGOG_MAX_RUNNING_TESTS` adds an optional ceiling. A run's Job is created in the transaction that releases it, so its deadline starts then; what the release reads goes through that transaction's connection, not a second one from the pool. Kueue can replace this gate for multi-course fair sharing.
- **Grading run:** a Job in `pedagog-grading` (`grade-<course>-<assignment>-<run uid>`) from the pinned build's image: `await-egress`, then `fetch-context` puts the submission at `/pedagog/submission` (read-only), then `/pedagog/bin/run-tests --code /pedagog/submission`, with validation's pod security, network policies and limits (`PEDAGOG_GRADING_DEADLINE`, `_CPU`, `_MEMORY`). The code under test is exactly the submission.
- **Outcome:** `graded` when results parse and pass the format checks (failing tests included), with score, total and full results; otherwise `error`, with the problems and the pod's log tail. Tests that couldn't all run (the helper reports `run.status: error`, e.g. the submission has a syntax error) mean the run is an `error` with the load error, not a 0 out of 0. Each error records its kind (see Results YAML Format). `in-process` isolation is allowed, but uploads warn that student code can then read the tests and alter its results; each run records its isolation.
- **Regrades:** `hammer upload --regrade [--notify never|changed|always]` asks for one. When that build validates and becomes current, every student's submission that counts (under `highest`, each of their graded ones too, so they compare on one build) gets a new run against it, queued behind new submissions (a build that fails validation or is superseded never regrades). Earlier runs stay as history; the latest is the one shown. Staff (graders included) can also regrade one submission (`POST …/submissions/<id>/regrade`, `hammer regrade <assignment> --for <email>` or `--submission <id>`): a batch of one, queued at the priority of new submissions, which takes the place of a still-queued run of the same submission (its batch counts one fewer) and is refused while that submission is being graded. `POST …/assignments/<a>/regrade` with `scope: outdated` (`hammer regrade <assignment> --outdated`) regrades every counting submission (under `highest`, every graded one) last graded on another build; the confirm shows that run count. Batches record their scope (`all`, `outdated`, `one`) and who asked; the overview's regrade progress follows whole-assignment batches only. Each regrade run stores a change summary against the submission's previous graded run (score before and after, tests added, removed or changed, matched by id, else node) and whether to tell the student: `never` (the default: the instructor may be testing), `changed` (only if the summary isn't empty), or `always`. The api mails those (see Notices).
- **Status:** `GET /internal/submissions/<id>` (the submission, its receipt, and its runs latest first: status, queue position, score, problems, log tail, change summary, results) and `GET /internal/courses/<course>/assignments/<slug>/submissions?student=<id>`. Internal callers see everything; what students see is filtered by the api later. `hammer submit --wait` follows a run and prints the score and the tests that didn't pass.
- **Settling runs:** one watch on `pedagog-grading`'s test-run pods (labeled with their build or run id and its uid) judges a validation or records a grading run as soon as its main container ends, from the results it uploaded (results land about a second after the tests finish; `results/grading/<run uid>/results.yaml`, deleted once the run is recorded). A pod settles its row only if its uid is the row's: one left from before a database reset or restore may carry a reused id. A sweep every 30 s settles what the watch can't see: a Job that failed before it had a pod, or one whose pods are gone. Settling is idempotent, so the two can overlap. Admission, the watch and the sweep are owned by the service's main task: if one stops, the service exits and Kubernetes restarts it.
- **Run settings:** a build's platform, isolation, egress and submission rules are saved on its row at dispatch, so admission and intake read one row instead of the stored archive (builds from before that are backfilled once).
- **Dispatch:** an upload's dispatch (supersede what's in flight, start a build) runs in one transaction under a per-assignment advisory lock, so replicas can't race and unrelated assignments don't wait for each other.
- **Restarts:** the watch starts from the pods that exist and the sweep runs at once, so runs that ended meanwhile are settled; validations waiting in the queue stay there.

### Supported Test Frameworks

`testing.framework` names a pedagog test helper (`pytest:3` → the `pedagog-pytest:3`
toolchain), which installs with the first toolchain that offers it and writes `results.yaml`
itself. pedagog-pytest is the only helper, so `pytest:<major>` is the only framework that
resolves; `testing:` takes only `framework` and `isolation`.

`framework` also takes a long form, `{ id: c-cpp:1, options: {…} }` (the version inside
the id; no other keys). Options work the same for every framework: the platform doesn't
read them, it writes them as YAML to `/pedagog/framework.yaml` in the session image (so
the grading image has them too), and the framework checks them, refusing options it
doesn't know. Without `options` the file is `{}`, so authors always find it; a framework
reads a missing file (an image built before it existed) as `{}`.

| Framework | Language | How |
| --- | --- | --- |
| `pytest:N` | Python | pedagog-pytest |
| `c-cpp:1` (planned) | C and C++ | pedagog-c-cpp: an addon of gcc that requires python and pedagog-pytest, all at test time ([plan](plans/2026-12-21-cpp-testing.md)) |

### Results YAML Format

The platform writes (and reads) a standard results file at `/pedagog/results/results.yaml`
(format 3, from pedagog-pytest 3; 1 and 2 are still read):

```yaml
format: 3                  # absent before 3; a newer format than the platform reads is refused
submission-id: ~           # UUID, or null for test runs
run-id: ~                  # UUID, or null for test runs
sanitizes-errors: true     # the helper fills error-sanitized and output-sanitized
run:
  status: complete         # complete | error (tests couldn't all run, e.g. the code doesn't load)
  output: ""               # what stopped them, the framework's report; staff only
  output-sanitized: ""     # the same for students: "linked_list.py, line 2: SyntaxError: ..."
  notes:                   # optional (pedagog-pytest 3.1.1): what students should know about the run
    - "Your module _golden was ignored because a test helper has that name."
summary:
  score: 12                # sum of the tests' scores
  total: 32                # sum of the tests' maxes
tests:
  - number: 1
    id: sort               # stable id; only when the test declares one
    node: test_sort.py::test_sort   # the framework's own identifier
    name: sort()
    status: fail           # pass | fail | error | skip
    score: 1               # sum of its items' scores
    max: 4                 # sum of the maxes of its items that count (see extra-credit)
    items:                 # every scored test (a single-item test has one)
      - id: correct
        name: correct
        score: 1
        max: 4
        clamp: [0, 4]      # score bounds (null = unbounded)
        extra-credit: none # none | bonus | attempted-work
        attempted: true
        steps:             # the feedback: one per check or award, in order
          - { id: empty, result: pass, points: 1, worth: 1, reason: "empty list" }
          - { id: large, result: fail, points: 0, worth: 3, reason: "1000 values",
              message: "sort() lost an element" }   # the check's assert message
          - { points: -1, reason: "one global" }    # an award: no result
      - id: stable
        name: keeps equal elements in order
        points: 0.5        # a part: its own points, for checks on it
        score: 1.5         # its own checks plus its parts', clamped
        max: 2.5           # its own points plus its parts' counted max
        clamp: [0, 2.5]
        extra-credit: none
        attempted: true
        steps: [{ result: pass, points: 0.5, worth: 0.5, reason: "two equal keys" }]
        visibility: { feedback: after_end }   # optional, score / feedback; only tightens the test's
        scale: 0.5         # optional: the factor its worth= applied (points are already scaled)
        parts:             # the same shape, recursively, up to 8 levels below the test
          - { id: pairs, name: pairs, score: 1, max: 2, clamp: [0, 2], extra-credit: none,
              attempted: true, steps: [...] }
    stdout: "after sort(): [1, 2]\n"   # what the test printed
    error: "..."           # what went wrong: the framework's raw report (optional)
    error-sanitized: |     # the same for students (optional): a summary, then the call chain
      sort.py:9: assert 2 == 3

      test_sort.py:12, in test_sort
          sort(values)
    trace: "..."           # how the score was calculated; staff only
    visibility: { score: visible, feedback: visible, stdout: visible, error: after_end, name: visible }
artifacts:
  - id: valgrind_log
    label: Valgrind output
    path: valgrind.log
```

Per-test visibility is defined in the test suite source code, and only there. The `visibility` field is required on every test entry in the results file; its `name` is optional (`visible` when absent).

- **Parts** (format 3): an item may hold parts, to 8 levels below its test. A part's score is its own checks (its `points`) plus its parts', clamped; its `max` is its own points plus its parts' counted max. A student sees a part's score only where its own `visibility` and every level above allow it; a part whose score is hidden is left out of their totals (and "hidden until" says when). Its steps and parts show only where its `feedback` does too. `examples/subspaces-python` uses all of it (a reused rubric with `worth=`, a part with its own points, one hidden until release, one extra credit), and the end-to-end tests grade it.
- **Limits:** results.yaml over 4 MiB is refused unread (the run is `invalid`), and parts deeper than 8 levels make the results invalid.
- **Version 1** (pedagog-pytest 1) is still read: `output` as `error`; text `feedback` (on the test or its items) as written; two-part visibility with `output` standing for feedback, stdout and error; `<file>::<collection>` entries as a run error.
- **Rubric scoring:** each item's score lies within its `clamp`. A test's score is the sum of its item scores; its max sums the items that count: `none` items, plus `attempted-work` items once attempted. `bonus` items never count in the max. With unbounded clamps or extra credit, a score can fall below 0 or exceed its max; the summary is always the plain sum of the tests.
- **Checks the platform runs:** unique `node`s, declared `id`s and item ids; scores within their bounds (tests with neither items nor a clamp must lie in 0..=max); tests and the summary that add up. A run whose tests couldn't all run is an error (`load`), and so is a validation whose reference solution couldn't run its tests.
- **Errors for students:** `error` is the framework's raw report (test source, values, internals); `error-sanitized` is the helper's version for students: where and what (the student's line when the failure is in their code), a blank line, then the frames that matter with one line of code each, without the test's source, object addresses, absolute paths or helper internals. Students get `error-sanitized` when it's there, else `error`, when the test's `error` visibility allows; staff get both. A helper that sanitizes says so (`sanitizes-errors`); without it, validation warns staff (`hammer upload`, the build's status) and the staff results mark tests whose error reaches students raw. A run that couldn't load the code keeps its results, so students see `run.output-sanitized` (e.g. a syntax error's file, line and message) under "the tests couldn't run with your code".
- **Notes:** `run.notes` is what the helper tells students about the run that isn't a test's result (pedagog-pytest 3.1.1: a module of theirs the tests ignored because a test helper has its name). It's stored with the results; students see it with their results, graded or not, like `output-sanitized` (no visibility of its own); staff see it on one student's results ("the student sees this") and on the build page (what the tests noted on the reference solution). `hammer results show` and `hammer upload --wait` print them.
- **Error kinds** (`grading_runs.error_kind`): `load`, `timeout` (the Job's deadline), `out_of_memory`, `crash`, `no_results`, `invalid` (results that don't parse or add up), `internal` (couldn't start).

---

## SEB Integration

- The platform generates a `.seb` config file per exam. Students download it from the web UI and open it in Secure Exam Browser to begin. Instructors may also upload it directly to Canvas or another LMS.
- The `.seb` config locks SEB to the exam URL, disables extensions, prevents downloads, and embeds the Browser Exam Key.
- Every request to code-server is verified against the Browser Exam Key. Requests from a regular browser are rejected.
- Network lockdown inside the container is enforced at the k8s network policy level, independent of SEB.
- **What the workspace pages need from SEB (current):** the page opens VS Code in the same window when SEB's user agent is seen (SEB always appends `SEB/<version>`, whatever `browserUserAgent` says), so `newBrowserWindowByScriptPolicy` and `newBrowserWindowByLinkPolicy` may be anything, including blocked, and a single-window kiosk (`browserViewMode` fullscreen) works. The URL filter must allow both the app's host and the session hosts (`*.<PEDAGOG_SESSION_DOMAIN>`), since SEB allows only the Start URL by default; `newBrowserWindowByLinkBlockForeign` doesn't matter, as nothing opens a window. With back and forward off (`allowBrowsingBackForward`, the default), once VS Code replaces the page SEB has no way back to the assignment page short of restarting the exam; submit and end are inside the workspace, so the exam doesn't need it. Outside SEB, browsers allow `window.open` during the click; a blocked pop-up falls back to the same tab.

---

## Auth

The api's routes are all under `/api` (e.g. `POST /api/auth/start`); paths below are
written without it. `/` belongs to the web UI. hammer keeps the host (`--api
https://host`) and adds `/api` itself.

Students and instructors authenticate via email: the platform sends a short word-phrase to the user's email address. The auth layer is abstracted behind an interface to allow the mechanism to be swapped later (e.g. SSO, OAuth).

- **The api** (`crates/api`, `pedagog-system`, behind Traefik) is the only public entry point; a NetworkPolicy lets only it reach `jobs`, which stays internal.
- **Login:** `POST /auth/start {email}` mails a three-word code (the EFF short word list; about 2.2 × 10⁹ possibilities) to a known user, and gives everyone the same reply, so it doesn't reveal who's registered. Codes last 10 minutes and die after 5 wrong tries; a new one once a minute per email. `POST /auth/finish {email, code, client}` opens a session.
- **Testing mode** (`PEDAGOG_DEV_SIGN_IN=1`, set in the kind overlay): the login page lists everyone (name, email, global role, course roles; `GET /api/dev/users`) and signs in as whoever is picked with no code (`POST /api/dev/sign-in {email}`, a normal web session). Without the flag those routes don't exist (404) and the page shows nothing extra; with it the api logs a warning at startup and each sign-in. For local development and demos, never where real people sign in.
- **Sessions:** a random 32-byte token; Postgres stores only its blake3 hash, with the user, kind and expiry. The web gets an `HttpOnly; Secure; SameSite=Lax` cookie (12 h), and every change it makes carries `X-Pedagog: web`: a cookie-authenticated POST, PUT, PATCH or DELETE without it is refused (403), so a cross-site form can't ride on the session; `hammer login` saves a 30-day token (mode 0600) in `~/.config/pedagog/session.json` and sends it as a bearer token. Logging out deletes the row; expired sessions and codes are swept hourly.
- **Mail** goes over SMTP to a relay, with or without a login and TLS (`PEDAGOG_SMTP_*`); on kind, Mailpit catches it.
- **The first admin** is made with `pedagog-api add-admin <email>`; admins set global roles afterwards, and can sign a user out everywhere.

---

## Infrastructure

```text
[SEB / Browser]    →  [Traefik]  →  [API]
[Leptos Frontend]  →  [Traefik]  →  [API]
                                 →  [code-server (per-student container)]

[Instructor CLI]   →  [API]

[API]   →  [k8s]              →  [Cluster Registry]
        →  [Postgres NOTIFY]  →  [Jobs]  →  [k8s]  →  (submission/build containers)
        →  [Longhorn PVCs]        (student workspaces)
        →  [Postgres]             (platform state)
```

- **k3s** is used for both local development and production — same runtime in both environments.
- **Podman Compose** brings up infra services (Postgres, cluster registry, Traefik) for local dev.
- **Traefik** handles ingress and per-student routing to code-server instances.
- **Longhorn** provides distributed block storage for student workspace PVCs, replicated across nodes.
- **Postgres** stores platform state (users, courses, memberships, assignments, submissions, results).
- **Cluster registry** stores built assignment images.
- **Postgres and the cluster registry are `Recreate`:** each is one pod on a ReadWriteOnce volume (exclusive per node, not per pod), so a rollout stops the old pod before the new one starts; two Postgres servers on one data directory can corrupt it.
- One **Kubernetes namespace per course**.
- Designed to run on multiple Raspberry Pi nodes initially, scaling to full Kubernetes clusters.

### Upgrades

Decided in #187 (`docs/plans/2026-12-20-upgrade-procedure.md`):

- **Planned downtime:** an upgrade stops `api` and `jobs`, applies the new version, and starts both. The first to start runs the new migrations, once, under sqlx's advisory lock. Old and new code never run against the same schema. A minute or two per upgrade, scheduled outside exams.
- **Both Deployments are `Recreate`:** a rollout stops the old pod before the new one starts.
- **Crashes** need none of this: Kubernetes restarts the pod on the same version.
- **Migrations** needn't stay compatible with the previous release (no expand/contract), but each needs a working down (`.down.sql`). sqlx refuses to start against a database with migrations it doesn't know, so a rollback first reverts the newer release's migrations with the newer image (`pedagog-api migrate-down <version>`), then starts the older images. A test applies each migration, reverts it, and checks the schema and rows are as before.
- **`migrate-down` waits for both to stop:** it refuses while Postgres shows a connection from either (`application_name` `pedagog-api` or `pedagog-jobs`, which their pools set); `--force` overrides.
- **Releases are tagged by commit:** the prod overlay's images carry the release's commit, never a reused tag, so nodes pull each release and a rollback deploys the previous tag.
- **A backup before each upgrade:** while the old version still serves, the backup Jobs' new release is applied (and Garage's bootstrap re-run, for its keys) and the day's new objects are copied; after `api` and `jobs` stop, an `upgrade` backup catches up. If it fails, both start again on the old images and nothing is upgraded (Backups).
- **Steps:** SETUP.md (Upgrades and Rollback); on kind, `cargo xtask kind-upgrade`.

### Names Are Never Reused

A database reset or a restore rewinds Postgres's id sequences, so every id handed out after that point is handed out again. Anything named after an id that is still in Kubernetes or Garage would then belong to two rows: a new attempt mounted an old attempt's volume, and saw another student's files (#261, `docs/plans/2026-12-23-attempt-resource-names.md`).

- **Rows' uids:** attempts, builds and grading runs have a `uid` (`u` and 15 random hex characters, a Postgres default; migration 0036). Rows from before keep their id as their uid, so their names didn't change.
- **Names and keys made from a row use its uid:** attempt volumes, final-copy Jobs, validation and grading Jobs, results, build logs and terminal records. Ids appear only in labels (`pedagog.io/attempt`, `pedagog.io/run-id`), for `kubectl`.
- **Everything else is named by content** (archives, submissions, ingredients, workspace files and manifests, images, build Jobs), so the same name always means the same bytes; or lives no longer than its row (session pods `ws-<session>`, deleted when the session ends, and any pod the controller doesn't know).
- **Leftovers** a reset or restore leaves (volumes and objects no row names) are no longer read; #246's sweep removes them. `cargo xtask review` deletes session volumes, final-copy Jobs and test-run Jobs when it starts kind's database over.

### Backups

Decided in #193 (`docs/plans/2026-12-22-database-backups.md`):

- **What:** the `pedagog` database (a `pg_dump -Fc` with a note of its migration and every table's row count, from the same snapshot) and every object in Garage's `pedagog` and `pedagog-workspaces` buckets. Not GlitchTip's database, the registry's images (rebuildable) or Secrets (`.env` recreates them).
- **Where:** Garage's `pedagog-backups` bucket, in the cluster. A backup is `<reason>/<time>` (`nightly`, `upgrade` or `manual`): `….dump`, `….txt` and `objects/index/<reason>/<time>.txt.gz`. They share the cluster's disks, so they undo bugs, bad deletes and bad upgrades, not a lost disk; off-site copies and their encryption are #243.
- **When:** nightly at 04:00 `America/New_York` (CronJob `postgres-backup` in `pedagog-data`; suspended on kind), before every upgrade, and by hand. Every backup is a Job from that CronJob; the Job's name gives its reason (`upgrade-*`, `postgres-backup-*`, anything else is manual).
- **Objects:** `rclone sync --checksum --backup-dir` (rclone pinned by digest) copies each bucket server-side into `objects/live/<bucket>/`, moving what was deleted or overwritten to `objects/gone/<time>/<bucket>/`. Garage's copies share the live objects' data blocks, so a copy costs metadata, not space. The dump comes first: every object a row names is in Garage before the row commits.
- **Retention:** after a backup fully succeeds, the newest 14 nightly, 10 upgrade and 5 manual are kept (settings in the `postgres-backup-settings` ConfigMap), and a `gone/<time>/` folder goes once every kept backup is newer. Every kept backup restores in full; a deleted object outlives the app's delete by that long.
- **Keys:** `garage-backups-key` reads the app buckets and writes `pedagog-backups`; `garage-restore-key` reads backups and writes the app buckets, mounted only by restore pods. Both live only in `pedagog-data`, and Garage's NetworkPolicy admits pods labelled `app: postgres-backup`.
- **jobs never holds them, enforced:** `jobs` may create Jobs in `pedagog-data` (the registry's GC), so the ValidatingAdmissionPolicy `pedagog-jobs-no-backup-keys` refuses any Job, CronJob or Pod its service account creates there that mounts either key (as a secret or projected volume) or takes env from it (`secretKeyRef`, `envFrom`, init containers included). `kind-restore-check` tries both and expects the refusal, and a plain Job allowed.
- **Restore** (a Job from the suspended `postgres-restore` CronJob, chosen by the `postgres-restore` ConfigMap: backup, mode, what, newer):
  - the database loads into `pedagog_restore`, its migration and row counts must match the note, and it swaps in by renaming; the replaced one stays as `pedagog_replaced_<time>`;
  - objects missing or changed since the backup come back from `gone/` or `live/`; objects newer than the backup are counted by bucket and folder, then kept (the default) or deleted;
  - every object the restored database names must be in Garage (`referenced-keys.sql`; a store test keeps it in step with the schema), or the Job fails before anything swaps;
  - `check` mode restores into `pedagog_restore_check`, drops it, and changes nothing: the start-of-term drill.
  - The commands take a check first, ask what to do with newer objects, stop `api` and `jobs` (only when the database is restored), take a manual backup of how things are, restore, and start both.
- **Commands:** `cargo xtask backup|restore --context <ctx>` (kind's contexts refused; a restore asks for the context's name), and `kind-backup`, `kind-restore` on kind. Steps: SETUP.md (Backups, Restoring).
- **Alert:** `jobs`' hourly check reads the CronJob's last success: over 26 h is a warning, over 50 h an error (GlitchTip). `jobs` never runs a backup.
- **Tested** by `cargo xtask kind-restore-check` in the nightly e2e workflow: back up, change rows and objects, restore keeping and then deleting newer objects, a check while serving, and retention.

### Workspace Sessions' Infrastructure

In place ahead of sessions themselves (`docs/plans/2026-12-15-workspace-sessions.md`):

- **Hosts:** each session has its own host, `<assignment>-<code>.ws.<hostname>`, so the app's cookie and origin never reach student code. On kind they're `*.ws.localhost` on port 18443: `cargo xtask kind-up` maps it to Traefik's websecure NodePort.
- **Traefik** has two providers:
  - Ingress, for the api and GlitchTip;
  - CRDs (IngressRoute, Middleware; Traefik's own, from its release), watching only `pedagog-sessions` and refusing references to other namespaces. Each session's IngressRoute passes through the `session-auth` ForwardAuth Middleware, which asks the api (`/internal/forward-auth`, on its internal port 8081) about the host's cookie.
- **TLS:** one wildcard certificate (`ws-tls`, cert-manager) in `pedagog-sessions`, which session IngressRoutes name. k3s gets it from Let's Encrypt over DNS-01; kind from a CA made in the cluster.
- **The `pedagog-sessions` namespace:**
  - a ResourceQuota (eight sessions at the defaults, with their daemons), which the sessions controller admits against;
  - a LimitRange with the defaults (0.25 CPU and 512 MiB requested, 1 CPU and 1.5 GiB limit);
  - Pod Security `baseline` enforced, `restricted` warned;
  - NetworkPolicies: nothing in but Traefik, and nothing out but the api, where the daemon's endpoint lives (it's authenticated, unlike jobs' `/internal` routes). No DNS, since it would be a channel out of an exam: the agent gets the api's address in its environment. A session's own egress (`session.network`) gets its own policies when it arrives; allowed hosts need Cilium DNS name rules.
- **RBAC:** `jobs` (the sessions controller) may manage pods, volumes, Services, IngressRoutes, Jobs and NetworkPolicies there, and read its quota; it may create Secrets (each session's token) but never read them.
- **Applying:** `cargo xtask kind-deploy` applies the CRDs (cert-manager's, Traefik's) and waits for cert-manager's webhook before the overlay, whose Certificates and Issuers need both.
- **Tested** by the kind e2e's sessions lane: a pod behind an IngressRoute with ForwardAuth (a stand-in auth service for now) over TLS, and the namespace's isolation and RBAC.

### Subcomponents

| Name | Role |
| --- | --- |
| **Jobs** | Long-lived service: manages image builds and submission test runs; two internal loops (job loop + watchdog) |
| **Daemon** | Beside code-server in each session pod (its own container and user): holds the session's token, follows the session on the api, reports code-server's heartbeat, serves the `pedagog` command and the extension on localhost |

### Crate Structure

```text
crates/
  core/     # shared domain types + recipe resolve/render + env; WASM-shareable (no kube/sqlx)
  store/    # build-state persistence (sqlx/Postgres) behind a feature-gated `db` module
  api/      # REST API server (axum)
  jobs/     # long-lived Jobs service (OS base builds; dispatch-and-return executor)
  daemon/   # the session daemon, beside code-server in each session pod
  hammer/   # thin CLI over core: `plan` (inspect) + `vend` (ingredients); build-time only
  web/      # Leptos frontend
  k8s/      # the only crate touching kube/k8s-openapi; `build` (Kaniko) + `run` (later)
  registry/ # the registry contract (`pedagog-registry`): types, `serve`, `Client`; serde only
  validate/ # an assignment validated on this machine as jobs does (`pedagog-validate`): upload checks, podman build, the solution run and judged; `cargo xtask validate`, hammer's upload checks
```

The `k8s` crate is the sole holder of `kube`/`k8s-openapi`: its `build` submodule owns Kaniko image builds (used by `jobs` for OS images, and `api` for instructor images later), `sessions` owns workspace sessions' pods, volumes and routes, and `registries` enabled registries' interfaces (Deployments and Services). Persistent build state lives in `store` (feature-gated sqlx), keeping `core` WASM-shareable.

---

## Frontend

The web UI is built with **Leptos** (Rust → WASM), rendered in the browser (client-side), and lives in the `web` crate. `trunk` builds it into static files (`index.html`, the `.wasm` and its JS glue, CSS; ~55 KB gzipped for the skeleton). It calls the platform REST API on the same host under `/api`, with the session cookie (no CORS). Shared Rust types (request/response structs) come from the `core` crate, giving the frontend full type safety when deserializing API responses without duplicating definitions. Design tokens are CSS custom properties, light and dark. The screens are specified in `docs/design/web-ui-brief.md`.

The API is callable by any HTTP client; the Leptos frontend is one consumer, not a dependency. In development, `cargo xtask web-dev` serves the UI and proxies `/api/` to the api.

- **Serving:** the api serves the UI's files beside `/api` (`PEDAGOG_WEB_DIR`; its image builds them with trunk and gzips them): any other path is a file, else `index.html`, so links into the app reload. Hashed assets are cached for good, `index.html` never. Unknown `/api` paths stay JSON 404s.
- **Security headers:** a strict CSP (only our own scripts, styles, fonts and api; `index.html`'s inline scripts allowed by their hash, computed when the api starts; `wasm-unsafe-eval` for WASM; inline `style` attributes only), no framing, `nosniff`, `same-origin` referrer and opener policies.
- **Live updates:** a Postgres trigger announces every grading run's and build's status change (`pedagog_events`); each api replica listens once and fans changes out to the server-sent event streams open on assignment pages (`GET /api/courses/{c}/assignments/{a}/events`). A stream carries only what its viewer may see: a student their own submissions' runs (status and queue position, never a score), staff every run (with the student and score), the assignment's builds, and its current build changing (`current`, from a trigger on `assignments`). Anything that changes a student's standing writes a History entry, whose trigger announces `student` (staff get the user and what happened, so a page refetches just those rows with `?users=`; a student gets only their own, without what), and a release or a date edit announces `assignment` (`released`) to everyone watching. Queue positions refresh every 5 s; the session and membership are re-checked every 15 s and the stream closes when either ends. A stream that fell behind gets `resync`. Pages fall back to polling when a stream is down.
- **Errors:** the UI reports what it didn't expect to `POST /api/client-errors` (signed in, 20 a minute, 16 KiB), logged as warnings, so they reach GlitchTip.
- **Shared types:** request and response bodies move into `core::api` endpoint by endpoint, used by both sides: `Me`, the student assignment views, Home's courses (with staff items), the submit reply (with jobs' `Receipt`), history rows, `my-results`, and the staff views (`StaffAssignment`, `StaffAssignmentPage`, `BuildSummary`, `BuildPage`, `BuildsPage`, `Uploaded`, `MadeCurrent`) so far.
- **Submitting:** files are picked or dropped (folders walked, each file sent by its relative path, as `hammer` sends them), checked against the required paths and size as intake will see them (clutter dropped, a wrapping folder stripped), and sent as one multipart upload with `XMLHttpRequest` for its progress (fetch has none). The server's rules decide; refusals come back inline. The page then follows the run on the assignment's stream until its results arrive.
- **Staff pages:** the `staff` module: a course's assignments as a table (window, current and latest build, submitted of active students), an assignment's overview (alerts for a failed latest build, a build on its way and raw errors reaching students; cards for the current build (with "3 warnings" linking to its page when it has any), submissions, due date and release; its builds, paged, each with its warnings' count, and "Make current…"; the Released card's "Release results…" or, once released, its date and "Take back…", each confirmed in a dialog that says what students see and shows the api's warning), the upload page (a folder or archive, regrade and dates options, then the build followed live, with the running phase's log), and a build's page (who, when, how long, its failure, its warnings from the upload and from validation and what the tests noted on the reference solution (students named the same get the same note), the reference solution's tests as declared or not, the running phase's log line by line as it's written, kept at its end unless scrolled up, and each stored log's last lines then all), and an assignment's Results tab. Graders see them read-only; instructors upload, make builds current and release results.
- **Code spans:** run notes and upload and validation warnings are plain text with `` `code` `` spans, shown as `<code>` (`components::Coded`, split by `describe::code_spans`: a backtick without a partner, or an empty pair, stays literal; nothing else is markup). hammer prints them as written.
- **Results tab:** `staff/results.rs` loads every roster member's row once (`GET …/results`, with dropped students or staff when the eye asks) and does the rest in the browser (`staff/table.rs`): grouped as Needs a look (couldn't be graded, outdated, being graded), Graded and Not submitted, or one list, 50 rows at a time per group; a fuzzy search (words in any order, one edit from four letters), a sort with reverse, the stage whose score the bars, sort and chart use, and late/activated/sent filters. A peek (`staff/peek.rs`) beside the list, or under the row below 900 px, shows the four stages and reads what they missed from the student's staff results. Popups (`staff/results_popups.rs`) regrade the outdated with a Tell choice, and link Download all and the CSV export (built by the api). The overview's cards open it on a category (`?show=failed|outdated`). Toolbar hover boxes are CSS (`[data-tip]`).
- **One student's page:** `staff/student.rs` (`…/students/<email>`, `?submission=` for another than the one that counts, `?submit` to open "Submit for them…") reads the typed `StaffStudentPage` (`GET …/results/<email>`: each test in full, with whether each part reaches the student and why, and the current build's submit rules), their submissions and the assignment's dates. A menu picks the submission shown; icons make it count or go back, regrade it (with whom to tell), change its counted time, download it and submit for them. The facts, a collapsible score by stage (hovering a stage says what was lost there), the run's notes (marked as what the student sees), every test in staff mode (`components/results.rs`: a test opens only when it has parts, output, an error or a score trace; open all / close all), the run's output and grading log, and the History (read when opened) follow. Popups (`staff/student_popups.rs`) submit for them (the browser's file check, "Send anyway" skipping the required-files and size rules, and Now / their last time / a chosen time with Due and Late until), change a counted time, and make an outdated submission count after a regrade. What an action says lives above the page, so the refetch after it doesn't lose it.
- **Policies tab:** `staff/policies.rs` (`…/assignments/<a>/policies`, Overview · Results · Policies; it reads `…/policy`) shows the assignment's dates, each from the course or the file; Attempts and limits (attempts and counting for every assignment, and a Workspace group for workspace assignments), each from the course, the file or the default (`staff/policies_limits.rs`), with the platform's runtime params last in the Workspace group, shown from what the recipe declares (`staff/policies_params.rs`: a group to a line, e.g. File transfer, "Uploads off, Downloads off"; bools read On/Off); a warning naming the students who can't finish within their window, each with "Set their own close…"; and the students with their own policy (searchable; their dates and limits, note, who set them, and a warning when one is now earlier than the assignment's or their time limit won't fit). Instructors change them in popups (`staff/policies_popups.rs`): the assignment's dates (a time, the file's, always / no deadline / no late window), its limits (the file's or a value of the course's; segmented choices fill their row), a student's own policy (a later due date takes late-until along, keeping the assignment's late window; attempts, a time limit as a length or a multiple of the assignment's, and the runtime params; limits set elsewhere are kept), Remove (asks), and Import CSV (preview with fit warnings, then import). Graders read it. Results rows with an own policy get an "own policy" badge, and one student's page lists their own policy.
- **Members:** `staff/members.rs` (`/courses/<c>/members`) lists the course's members (dropped ones fetched too, shown on request) by family name, searched with the results' fuzzy matcher and filtered by role, 50 at a time, with a peek per member. Instructors change roles, edit given and family names, drop and restore, add people (one or many emails) and import a roster with a preview first (`?dry_run=true` counts who'd be added, restored, already in, staff left alone, dropped with `sync`, and skipped rows). Graders see it read-only and may drop themselves. "Your name…" in the user menu sets the name you go by.
- **Live results:** the results pages hear `student` and `assignment` events (`staff/live.rs`). Events are collected for a second; then only the students they name are fetched again (`GET …/results?users=`) and patched in with the totals, or the whole table past 50 students, on `resync`, or when the assignment itself changed (release, dates, current build). While the pointer is over the list, rows update in place and keep their places, moving when it leaves. One student's page refetches a second after their own events; a student's own page refetches on theirs.
- **Inside the UI:** `api` (the client: `X-Pedagog` on changes, the api's sentences for refusals, a 401 back to login with `?next`), `session` (`/api/me`, shared by every page), `cache` (by kind: slow-changing data kept for the session and refetched when a change touches it or after 5 minutes; assignments, results and history shown from the cache and revalidated on view; invalidating a key refetches it on any page showing it), `events` (the stream, polling when it's down), `time` (the browser's `Intl`, so no time zone data ships), `theme` (System, Light or Dark, saved per browser; applied before the first paint), `shell` (top bar, course nav) and `pages`. Styles are the design's `pedagog.css`; components map 1:1 to its classes. Fonts are self-hosted (IBM Plex from IBM's split files; the wordmark's shuffle faces subset to its letters).
- **Workspace pages:** a workspace assignment's student page (`pages/workspace.rs`) follows `…/sessions/mine` (polled every 5 s while queued; refetched on the assignment's stream and at the open time) and shows one card for where the attempt is: the countdown to the open, Start (with a dialog when the close would cut the time limit short), getting ready (in line · #n, starting the workspace · seconds, opening VS Code), open in its own tab (with "Open VS Code"), stopped for later, can continue (also for a workspace stopped idle, lost or failed while the clock runs), and the end (with "Start attempt n of m" when attempts are left), staff's message beside the card; then the results (the same visibility as uploads), the submissions (time, number, counts, score; no files or downloads), About this exam (timed) or this assignment (untimed), and the tips that apply. The page never shows the file rules or starter files (the api leaves `rules` out for workspace assignments): those stay inside the workspace. With sessions off (`sessions: false` on the page) it says workspaces aren't turned on yet, and shows only the results and history.
  - **Opening:** Start, Continue and "Open VS Code" open a new Pedagog tab in the click (`window.open`), at the page with `?launch=start|start-short|open`. That tab first replaces its address with `?launch=open` (so a reload can't start another attempt), starts or continues the attempt, shows getting ready, asks for the one-time link once the session is ready and replaces itself with it (`location.replace`), so it becomes VS Code. The first tab follows along on the stream. The link is fetched only then, never ahead (it lasts 60 s, and a newer one replaces it). Where a tab can't be opened (`window.open` gives nothing: pop-ups blocked), or in Safe Exam Browser (its user agent ends with `SEB/<version>`), the current tab does it all instead.
- **Size and tests:** the `web` cargo profile (size over speed, LTO, abort on panic) builds the WebAssembly; the first load (wasm, js, css, preloaded fonts) has a 1 MB gzipped budget (`cargo xtask web-budget`; over it warns, and CI's summary gives the size and its change from main's; ~876 KB with the student's workspace pages, ~240 KB of it staff pages that students download too; splitting a student build from a staff build is due before the beta). Leptos renders through type-erased views (`--cfg erase_components` for the wasm target, in `.cargo/config.toml`), which keeps the WebAssembly ~11% smaller. Staff pages are in the one bundle for now (~89 KB of it): a lazily loaded chunk needs the split to run between cargo and wasm-bindgen, which trunk can't do (cargo-leptos can, but doesn't build client-only apps); revisit with the admin pages. Logic is tested natively; components in headless Chrome (`cargo xtask web-test`, wasm-bindgen-test), with `testing::FakeApi` answering `fetch` where a test follows a change through the api.

---

## Web UI

**Instructor:**

- Course management (students, assignments, results)
- Assignment publishing with policy review and override
- Live build log streaming
- Submission and result dashboard (filterable, exportable)
- Artifact and submission download (TGZ)
- Grade export (CSV)

**Student:**

- Exam list and status
- Exam start (triggers container provisioning and SEB config download)
- File upload UI (`upload` platform)
- Result view (subject to visibility policy)

**Admin:**

- Platform configuration
- Course creation and instructor assignment
- Per-course resource limit management (separate limits for workspace sessions and grading runs)
- User and roster management

---

## Grading

- Test suites produce results in the standard results YAML format, which feeds the instructor dashboard.
- Scores and results are exportable as CSV.
- Artifacts and raw submissions are exportable as TGZ.

**Future — hardware grading workflow:** assignments will be able to specify a grader script that runs on the grader's machine: download artifact → run command → wait → prompt for grade entry → advance to next student. The platform will coordinate artifact delivery and grade collection. Current architecture should not preclude this.

---

## Disk

- **Registry cleanup:** nightly at `PEDAGOG_REGISTRY_CLEANUP_AT` (`03:00` UTC; `off`),
  claimed by one `jobs` replica (`maintenance_runs`), `jobs` deletes the assignment
  images nothing uses (kept: each assignment's current build, builds in flight, builds
  with waiting or running test runs, and those builds' session images; OS base images
  are never touched) and Kaniko cache
  images over 14 days old. A build whose image was deleted is never reused: the same
  content builds again (making it current rebuilds it). Build logs over 180 days old are
  deleted in the same run. Once no build is pushing (up to 30 minutes, else GC waits a
  night), it runs `registry garbage-collect --delete-untagged` as a Job on the
  registry's volume and node, which ends by reporting the volume's usage. An upload
  arriving in the minute GC runs can fail its push (the build fails; uploading again
  fixes it). `POST /internal/registry/cleanup` runs it now.
- **Limits:** Kaniko pods request 2Gi of local disk, limit 8Gi
  (`PEDAGOG_BUILD_EPHEMERAL_REQUEST` / `_LIMIT`); validation and grading 256Mi / 1Gi
  (`PEDAGOG_TEST_EPHEMERAL_REQUEST` / `_LIMIT`), their submission volume capped at the
  limit, and `pedagog-grading`'s quota caps the total. A run evicted over its limit
  errors as `out_of_disk` ("it wrote more to disk than allowed").
- **Alerts:** the `pedagog-disk` DaemonSet (`pedagog-jobs disk-report`) measures each
  node's root filesystem and image store every 10 minutes from read-only hostPath
  mounts, with no API access; `jobs` checks the registry volume after each GC and the
  databases' size against Postgres's volume hourly (data only, a hint). Over
  `PEDAGOG_DISK_WARN` (80%) is a warning, over `PEDAGOG_DISK_ERROR` (90%) an error, so
  GlitchTip groups them and emails.

## Observability

All services emit structured logs via the `tracing` crate (`pedagog-telemetry` sets
them up for `api` and `jobs`, filtered by `RUST_LOG`, default `info`).

**Errors and warnings:** with `PEDAGOG_SENTRY_DSN` set, `api` and `jobs` report every
warning and error, and panics, to GlitchTip (Sentry-compatible, self-hosted in
`pedagog-data`, its database in our Postgres, no Valkey), with the info lines before
each as breadcrumbs. GlitchTip groups repeats and emails alerts; admins reach its UI at
its own hostname, and the portal will link to it. Services send to its internal Service,
so student data stays in the cluster.

**Local development:** `stern` streams logs from multiple k8s pods simultaneously with per-pod color coding and label-based filtering. Usage is documented in the dev setup guide.

**Production:** Loki collects and indexes logs from all pods; Grafana provides a unified UI for querying and streaming across services. Setup and usage are documented in the operations guide.

---

## Open Questions

- CLI binary name (`pedagog` for now; alias to be decided later)
