# Live build logs

Staff follow a build's and its validation's output while the phase runs, on the build page, the upload page and in hammer, then see the stored log once the phase ends ([#160](https://github.com/pedagog-org/pedagog/issues/160)). Grading logs are a follow-up.

- **Status:** draft. Implementation waits on open questions 1–2 (where the lines come from; a jobs restart mid-phase).

## Rationale

- **Builds take minutes and fail late.** Today jobs reads a phase's pod log only when the phase ends (`Builder::logs`), stores it in Garage, and the build page shows it from there. While a build runs, staff see only its status.
- **The architecture already promises it.** `docs/ARCHITECTURE.md` lists "Live build log streaming" as an instructor feature.
- **Everything needed is already in the tree.** kube's `Api::log_stream` (`follow=true`) gives a pod's log as an `AsyncBufRead`; axum serves server-sent events (the assignment events stream); reqwest reads a streamed body with `Response::chunk()` (async) or `Read` (blocking, hammer); `gloo-net`'s `EventSource` is already in the web crate. No new dependency.

## Decisions (settled by the issue or existing code)

- **Endpoint:** `GET /api/courses/{c}/assignments/{a}/builds/{id}/log?phase=build|validation&follow` answers with server-sent events, like the assignment events stream (same `Sse`, same keep-alive). Without `follow` it is today's endpoint (stored log, `tail`).
  - Not multiplexed onto the assignment's events stream: that stream reaches every viewer of the assignment and its changes come through Postgres `NOTIFY` (8000-byte payloads); log lines would flood both.
- **Access:** the same as the stored log: instructors and graders (`Need::See`).
- **Events:** `lines` (`{"lines": ["…", …]}`, JSON so a `\r` in Kaniko's output can't break SSE framing; lines are batched for ~200 ms), then `end` (`{"stored": bool}`) when the phase ends. A phase that hasn't started yet answers `end` with `{"started": false}` at once; the page asks again on the next `build` event.
- **api → jobs:** the api proxies jobs' `GET /internal/builds/{id}/log/{phase}?follow` (the same SSE body, passed through chunk by chunk). The api's jobs client has a 300 s total timeout; follow requests get their own per-request timeout (the build deadline plus a margin).
- **Pods still initializing:** kube refuses a log while the main container waits on init containers (`PodInitializing`); the follower retries every 2 s until the container starts or the Job ends.
- **Stored logs stay authoritative:** when the phase ends, jobs still reads the whole log from Kubernetes and stores it in Garage, as now. The live stream is a view, never the record.
- **Web:** the build page's `Log` card opens itself for the running phase and shows lines as they arrive in its `pre.code`, scrolled to the bottom unless the reader scrolled up (a "Jump to the end" link shows then); at `end` it switches to the stored log (refetching the page for the line count). The upload page's `Started` card shows the running phase's live log under its progress steps.
- **hammer:** `hammer upload --wait --logs` prints each phase's lines as they come (to stderr, so `--wait`'s outcome stays the last line on stdout); `hammer builds log <assignment> <build> [--phase build|validation] [--follow] [--tail n]` prints a stored log or follows a running one. Builds live under their assignment in the api's paths, so the assignment is an argument (the issue's sketch had only the id; see open question 3).

## Open questions

1. **Where the lines come from: a buffer per build, or a Kubernetes stream per viewer.** This decides the buffering limit, what a late viewer sees, and how jobs replicas and restarts behave.
   - **A. A follower per phase with recent lines in memory (the issue's proposal).** jobs' build task follows the pod's log while it waits, keeping the last N lines (say 2 000 lines or 512 KiB, whichever is smaller) and a broadcast channel per `(build, phase)`. A viewer gets the kept lines (with "… n earlier lines" when some were dropped), then new ones.
     - One Kubernetes log stream per phase, however many watch.
     - A viewer joining late misses lines older than N until the stored log arrives.
     - The lines live in one jobs replica. `deploy/base/jobs` runs one now, but its comment says replicas are safe; with two, the api would reach the wrong one half the time (it would need the follower's pod address, or one replica as a rule).
     - Needs a limit chosen (and memory: N × builds running at once).
   - **B. A Kubernetes stream per viewer, nothing kept in memory.** jobs answers each follow request by opening its own `follow=true` stream on the phase's pod, which Kubernetes replays from the first line.
     - Every viewer sees the whole log, however late they join. No limit to pick, no state in jobs, any replica can answer, and a jobs restart only drops the connection (EventSource reconnects and gets the log again from the start).
     - One kubelet log stream per viewer (realistically one to three staff and a hammer). On the Pis, each is an open connection from the apiserver to the node's kubelet.
     - Departs from the issue's "keep recent lines in memory per build".
   - **C. Like A, but the whole log in memory** (capped high, e.g. 8 MiB per phase). Late viewers see everything; A's replica and restart questions remain, and memory grows with logs.
   - *Leaning B:* it removes questions 2 and the replica caveat, and staff viewers are few. A is the better fit if many viewers per build are expected.
2. **A jobs restart mid-phase (A or C only).**
   - **(i) Follow again on resume:** `reconcile` already resumes a running build (`Resume::AwaitBuild`), so its follower starts again and Kubernetes replays the log from the start, refilling the buffer. Running validations aren't resumed by `reconcile` (admission and the test-run watcher own them), so it would also start a follower for each running validation. Viewers' streams drop and reconnect.
   - **(ii) No live log after a restart:** the stream answers `end` with `{"interrupted": true}` and the page waits for the stored log. Simpler, but a restart during a 20-minute build hides it until the end.
3. **hammer's command shape.** `hammer builds log <assignment> <build>` (as above, matching the api's paths and other commands), or `hammer builds log <build>` with a new api route by global build id (`/api/courses/{c}/builds/{id}/log`).

## Alternatives considered

- **Polling the stored endpoint with `tail`:** jobs would need the running log anyway (it isn't stored until the end), and polling Kubernetes per request costs more than one stream.
- **WebSockets:** the events stream is SSE; one-way lines need nothing more, and EventSource reconnects by itself. axum's `ws` feature would be a new feature to enable.
- **The api following Kubernetes itself:** the api has no Kubernetes client or RBAC; `k8s` stays the only crate touching kube, and jobs the only service using it.

## Rollback plan

- Each layer is additive: the stored-log endpoint, the page's stored-log view and `hammer upload --wait` are unchanged without `follow`/`--logs`. Reverting the PR removes the feature and leaves stored logs, the database and Garage as they were (no migration).

## Implementation (once 1–3 are answered)

1. **k8s:** `Builder::follow_logs(&JobKey) -> impl Stream<Item = String>`: find the Job's pod, `log_stream` with `follow=true`, retrying while the container is initializing; ends when the stream ends and the Job is no longer active. Pure helpers (line splitting of chunked reads, `\r` handling) with unit tests.
2. **jobs:** `live_logs` module: `GET /internal/builds/{id}/log/{phase}?follow` as SSE (`lines` batches, `end`). With 1A/C, the per-`(build, phase)` buffer and broadcast, fed from `assignments::run` (build) and `launch_validation` (validation), and resumed per question 2. Tests: following a fake log source (a stream of lines) through to `end`, late joiners, and the buffer's limit (A/C).
3. **api:** `follow` on `assignments::log`: checks as now, then proxies jobs' SSE body chunk by chunk. Tests: streaming from a stand-in jobs (`testing.rs`) and ending when it ends; staff only.
4. **web:** a `live_log` helper (EventSource on the follow URL, batching into a signal) and its use in `Log` and the upload page's `Started`; auto-scroll unless scrolled up. Logic tested natively (line appending, "is at bottom"); a `mod browser` test of lines appearing from a fake source.
5. **hammer:** a small SSE reader over the blocking response (`event:`/`data:` lines), `builds log`, and `upload --wait --logs`. Tests: parsing SSE frames.
6. **e2e (kind, CI only):** upload an example, follow `…/log?phase=build&follow` while it builds, assert that lines arrive before the build finishes and that the stream ends.
7. **Docs:** `docs/ARCHITECTURE.md`'s Logs bullet and Staff pages; `GLOSSARY.md` if a term is added.
