# Pedagog

The words for courses, assignments, submissions and grading, as staff, students and the code use them.

## Language

### People

**Course staff**:
A course's instructors and graders.
_Avoid_: Staff (alone), TAs

### Builds and grading

**Build**:
One attempt to turn an uploaded version of an assignment into an image that grades submissions, validated against the reference solution.
_Avoid_: Image, version (for the whole thing)

**Current build**:
The build of an assignment that grades its new submissions. There is at most one per assignment, and it can be any earlier usable build, not only the newest.
_Avoid_: Active build, latest build

**Regrade**:
Grading a submission again on the current build, replacing the results it shows.
_Avoid_: Rerun, re-evaluate

**Outdated**:
Said of results graded on a build that isn't the assignment's current build, even when that build's files are identical. Outdated results still count until the submission is regraded.
_Avoid_: Stale, old results

**Run note**:
Something the tests tell a student about their whole run rather than one test, such as a module of theirs the tests ignored because a test helper has its name. Students always see their run's notes.
_Avoid_: Run warning, message

**Score-only test**:
A test whose score students see, but not its name or details.
_Avoid_: Partially hidden test

**Hidden test**:
A test whose score students can't see yet. Until it shows, it isn't part of the score they see.
_Avoid_: Secret test, private test

**Isolated**:
Said of tests that run in a separate process the student's code can't reach, so it can't read them or change its results. Tests are isolated unless an assignment says otherwise.
_Avoid_: Process isolation, sandboxed

**In-process**:
Said of tests that run in the student's own process, so its code could read them and change its results. Staff are warned.
_Avoid_: Insecure mode, unisolated

**Cross-check**:
Running the same tests on the same code in-process and isolated, and requiring the same results.
_Avoid_: Comparison run, double-check

### Submissions

**Counting submission**:
The one submission of a student's that counts for an assignment: chosen by the assignment's counting rules (latest or highest, within each attempt and across attempts), unless staff activated another and nothing newer has arrived since.
_Avoid_: Active submission, chosen submission

**Activation**:
Staff making one of a student's submissions the counting submission even though the counting rules wouldn't pick it. It lasts until a newer submission arrives or staff go back to what the rules pick.
_Avoid_: Pinning, selecting, choosing a submission

**Counted time**:
The time a submission counts as sent, used for lateness and for which submission is latest. Usually when it arrived; staff choose it when they submit for a student, and can change it afterwards.
_Avoid_: Submission time, timestamp

**Arrival time**:
When a submission actually reached pedagog. It never changes, and only staff see it once the counted time has been changed.
_Avoid_: Upload time, created time

### Sessions

**Session**:
A student's run of a workspace assignment's VS Code in the browser, inside the assignment's window. One attempt can have several sessions, for example when a student leaves and comes back.
_Avoid_: Exam, workspace run, login session

**Sign-in**:
Being signed in to pedagog. Never called a session in prose.
_Avoid_: Session, login session

**Attempt**:
One fresh try at an assignment. For a workspace, its own files and its own time limit, across one or more sessions; for an upload, one submission.
_Avoid_: Try, sitting

**Time limit**:
How long a workspace attempt may last, counted from when its workspace is first ready, if the assignment sets one.
_Avoid_: Duration, timer

**Close**:
The last moment an assignment accepts work: its late due if set, otherwise its due. A session can't run past the student's close unless staff give that attempt more time.
_Avoid_: End date, deadline (for the close as a whole)

**Daemon**:
Pedagog's own process inside a running session, beside the student's code. It holds the session's token, takes snapshots and checkpoints, and passes submissions on.
_Avoid_: Agent, sidecar

**Snapshot**:
A saved copy of a student's whole workspace, taken each time they submit, for getting files back later. It isn't graded.
_Avoid_: Backup, save point

**Final files**:
A workspace as it was when its attempt ended. Always saved; never submitted for the student.
_Avoid_: Last snapshot, auto-submission

**Checkpoint**:
The latest safety copy of a running workspace, kept only until its attempt ends, so a lost workspace can be refilled.
_Avoid_: Autosave, snapshot

**Terminal record**:
A best-effort record of an attempt's terminals: each command typed and its output, labelled by terminal and timed, and the programs run outside a terminal. It goes with each checkpoint and is finalised as the attempt ends. Not proctoring.
_Avoid_: Audit log, keylog, proctoring log, transcript

**Runtime param**:
A workspace platform's setting that takes effect when a session starts rather than being built into the image, such as file transfer or the terminal. The assignment file sets it, and the course and a student's own policy can change it without a rebuild.
_Avoid_: Session setting, build param (for these), file_transfer (it's two params, shown together as File transfer)

### Packages

**Package**:
Something an assignment installs from a registry, such as a VS Code extension or a Python library, at one exact version.
_Avoid_: Addon (that's a toolchain's), dependency (for the ones asked for)

**Registry**:
Where packages come from, such as Open VSX or PyPI. An instance uses only the registries an admin has turned on.
_Avoid_: Source, marketplace, index

**Registry interface**:
What lets Pedagog talk to one registry: it answers which versions exist, which exact files to install, whether a downloaded file is genuine, and what the registry says about a package. Each registry has its own.
_Avoid_: Registry program, adapter, plugin

**Cached**:
Said of a package version the recipes keep, so builds install it from the instance itself.
_Avoid_: Vendored, first-party, mirrored

**Fetched**:
Said of a package version the recipes don't keep: downloaded from its registry when needed, and never kept.
_Avoid_: Uncached, external

**Lock**:
The record of every package an assignment installs, including those its packages need, each at one exact version with its checksums. It's kept next to the assignment file.
_Avoid_: Pin list, snapshot

**Yank**:
A rule in the recipes that refuses some versions of a package or toolchain, or all of them, with a reason.
_Avoid_: Block, ban, deprecate

**Clearance**:
A recorded review saying a flagged change to a package (such as a new licence) is acceptable, as of a date.
_Avoid_: Allow, waiver, exception
