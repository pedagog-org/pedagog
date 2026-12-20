# Live build logs

Staff follow a build's and its validation's output while the phase runs, on the build page, the upload page and in hammer, then see the stored log once the phase ends ([#160](https://github.com/pedagog-org/pedagog/issues/160)). Grading logs are a follow-up.

- **Status:** the user chose on 2026-12-20: 1B (a Kubernetes stream per viewer, nothing kept in jobs), so 2 is moot; 3 is `hammer builds log <assignment> <build>`.

## Rationale

- **Builds take minutes and fail late.** Today jobs reads a phase's pod log only when the phase ends (`Builder::logs`), stores it in Garage, and the build page shows it from there. While a build runs, staff see only its status.
- **The architecture already promises it.** `docs/ARCHITECTURE.md` lists "Live build log streaming" as an instructor feature.
- **Everything needed is already in the tree.** kube's `Api::log_stream` (`follow=true`) gives a pod's log as an `AsyncBufRead`; axum serves server-sent events (the assignment events stream); reqwest reads a streamed body with `Response::chunk()` (async) or `Read` (blocking, hammer); `gloo-net`'s `EventSource` is already in the web crate. No new dependency.

## Decisions (settled by the issue or existing code)

- **Endpoint:** `GET /api/courses/{c}/assignments/{a}/builds/{id}/log?phase=build|validation&follow` answers with server-sent events, like the assignment events stream (same `Sse`, same keep-alive). Without `follow` it is today's endpoint (stored log, `tail`).
  - Not multiplexed onto the assignment's events stream: that stream reaches every viewer of the assignment and its changes come through Postgres `NOTIFY` (8000-byte payloads); log lines would flood both.
- **Access:** the same as the stored log: instructors and graders (`Need::See`).
- **Events:** `lines` (`{"lines": ["…", …]}`, JSON so a `\r` in Kaniko's output can't break SSE framing; lines are batched for ~200 ms), then `end` (`{"running": true}`) when the phase's pod ends. A phase that isn't running (not started, or over) answers `end` with `{"running": false}` at once; the page asks again on the next `build` event.
- **api → jobs:** the api proxies jobs' `GET /internal/builds/{id}/log/{phase}?follow` (the same SSE body, passed through chunk by chunk). The api's jobs client has a 300 s total timeout; follow requests get their own per-request timeout (longer than any phase's deadline).
- **Pods still initializing:** kube refuses a log while the main container waits on init containers (`PodInitializing`); the follower retries every 2 s until the container starts or the Job ends.
- **Stored logs stay authoritative:** when the phase ends, jobs still reads the whole log from Kubernetes and stores it in Garage, as now. The live stream is a view, never the record.
- **Web:** the build page's `Log` card opens itself for the running phase and shows lines as they arrive in its `pre.code`, scrolled to the bottom unless the reader scrolled up (a "Jump to the end" link shows then); at `end` it switches to the stored log (refetching the page for the line count). The upload page's `Started` card shows the running phase's live log under its progress steps.

## Decisions (chosen by the user)

- **Where the lines come from: a Kubernetes stream per viewer, nothing kept in jobs.** jobs answers each follow request by opening its own `follow=true` stream on the phase's pod, which Kubernetes replays from the first line, and passes it through.
  - Every viewer sees the whole log, however late they join. No buffer limit, no state in jobs, any replica can answer.
  - A jobs restart only drops the connection: EventSource reconnects and gets the log again from the start; hammer says the stream dropped.
  - Cost: one kubelet log stream per viewer (realistically one to three staff and a hammer).
- **A running phase's output so far:** without `follow`, `…/log?phase=` still answers the stored log, and when nothing is stored yet it answers the pod's log so far (Kubernetes, not followed). That serves hammer without `--follow`, and the build page in the moment between a phase ending and its log being stored.
- **hammer:** `hammer builds log <assignment> <build> [--phase build|validation] [--follow]` (builds live under their assignment in the api's paths, like the other commands). Without `--follow` it prints the stored log, or a running phase's output so far; with `--follow` it streams until the phase ends. `hammer upload --wait --logs` follows each phase as it runs (to stderr, so `--wait`'s outcome stays on stdout).

## Options that were considered for the source of lines

- **A. A follower per phase with recent lines in memory (the issue's proposal):** one Kubernetes stream per phase however many watch, but late viewers miss lines older than the buffer's limit, the lines live in one jobs replica (the api could reach the wrong one), and a restart mid-phase needs the follower resumed (validations aren't resumed by `reconcile`).
- **C. Like A, with the whole log in memory (capped high):** late viewers see everything; A's replica and restart questions remain, and memory grows with logs.
- **hammer by global build id** (`hammer builds log <build>` with a new `/api/courses/{c}/builds/{id}/log`): shorter, but unlike every other command's paths.

## Open questions

- **Session checks on a long stream:** the events stream re-checks the session and membership every 15 s; a log stream is checked when it opens and lasts at most one phase (30 min build, 10 min validation by default). Re-checking it too is possible later if a revoked grader watching one build's log for minutes matters.
- **Grading logs** (staff watching a submission being graded) are the issue's follow-up.

## Alternatives considered

- **Polling the stored endpoint with `tail`:** jobs would need the running log anyway (it isn't stored until the end), and polling Kubernetes per request costs more than one stream.
- **WebSockets:** the events stream is SSE; one-way lines need nothing more, and EventSource reconnects by itself. axum's `ws` feature would be a new feature to enable.
- **The api following Kubernetes itself:** the api has no Kubernetes client or RBAC; `k8s` stays the only crate touching kube, and jobs the only service using it.

## Rollback plan

- Each layer is additive: the stored-log endpoint, the page's stored-log view and `hammer upload --wait` are unchanged without `follow`/`--logs`. Reverting the PR removes the feature and leaves stored logs, the database and Garage as they were (no migration).

## Implementation

1. **k8s:** `Builder::follow_logs(&JobKey) -> impl Stream<Item = String>`: find the Job's pod, `log_stream` with `follow=true`, retrying while the container is initializing; ends when the stream ends and the Job is no longer active. Pure helpers (line splitting of chunked reads, `\r` handling) with unit tests.
2. **jobs:** `GET /internal/builds/{id}/log/{phase}?follow` as SSE (`lines` batches of whatever lines are ready, `end`), from the build's row (its Job) and `Builder::follow_logs`; without `follow` and nothing stored, the pod's log so far. Tests: following a fake log source (a stream of lines) through to `end`, batching, and a phase not started.
3. **api:** `follow` on `assignments::log`: checks as now, then proxies jobs' SSE body chunk by chunk. Tests: streaming from a stand-in jobs (`testing.rs`) and ending when it ends; staff only.
4. **web:** a `live_log` helper (EventSource on the follow URL, batching into a signal) and its use in `Log` and the upload page's `Started`; auto-scroll unless scrolled up. Logic tested natively (line appending, "is at bottom"); a `mod browser` test of lines appearing from a fake source.
5. **hammer:** a small SSE reader over the blocking response (`event:`/`data:` lines), `builds log`, and `upload --wait --logs`. Tests: parsing SSE frames.
6. **e2e (kind, CI only):** upload an example, follow `…/log?phase=build&follow` while it builds, assert that lines arrive before the build finishes and that the stream ends.
7. **Docs:** `docs/ARCHITECTURE.md`'s Logs bullet and Staff pages; `GLOSSARY.md` if a term is added.
