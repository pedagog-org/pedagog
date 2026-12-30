# Sessions step 10: the Pedagog extension and the code-server patch

Step 10 of [workspace sessions](2026-12-15-workspace-sessions.md), rechecked against main on 2026-12-29 and replanned here. The old step 10 points to this plan.

- **Status:** for review. Q1–Q13 are open, each with a recommended answer. Nothing here is implemented.
- **Covers:**
  - the old step 10 (the VS Code extension);
  - #254 (close the older VS Code window) and its comment (move the open tab to the assignment page when the session ends);
  - the frozen tab the user found after `pedagog end`: the agreed fix is both #272 (a reload goes to the assignment page) and this step (the open tab moves by itself).
- **Depends on:** #272 (its `to_assignment` helper and the redirect on reload), merged first.

## What changed since the old step 10

- **Done, and the old step 10 still says it's open:**
  - **The route:** the spike (step 0, [#134](https://github.com/pedagog-org/pedagog/issues/134)) confirmed Rust with wasm-bindgen. `#[wasm_bindgen(module = "vscode")]` imports the API directly, with 0 lines of hand-written JS in the extension host. The TypeScript fallback isn't needed.
  - **Loading from `/opt/pedagog/ext`:** the spike tested three options (Q1).
  - **The daemon's side of results, submissions and restore:** step 9 (#255) added `/v1/submit`, `/v1/end`, `/v1/attempts`, `/v1/results` and `/v1/restore`. The `pedagog` command uses them, and the extension can too.
  - **Terminal records** (8c) tell the student in each terminal. The sidebar only repeats it.
- **Stale:**
  - The plan's open questions on the extension's route, and on closing an older tab's connection: both are decided (spike; #254).
  - "The opened-elsewhere close" isn't extension-only. #254 decided it needs a code-server fork patch, since an extension can't navigate or close its browser tab.
  - Design, Image: "code-server's `extensions.json` points at it (the spike checks how)". Checked: a baked entry with an absolute `location` loads cleanly.
- **New, which the old step 10 didn't cover:**
  - **The tab when a session ends.** It stays open but stops responding (`pedagog end`, the time, staff). The patch moves it to the assignment page (#254's comment).
  - **What the daemon lacks for the extension** (checked in `crates/daemon/src/local.rs` and `core::api::local`):
    - windows registering, and being told to leave;
    - the assignment page's address: `SessionView` has no course or URL, and only the api has `PEDAGOG_PUBLIC_URL`;
    - the `warnings` times (15, 5, 1 min): the policy key exists (`core::recipe::policy`), but nothing delivers it;
    - "Still working?": no code exists. The controller has only the 10-minute idle stop;
    - a submit preview and Explorer marks: the daemon knows `submission_dir` and `snapshot.exclude`, but not the `submission:` rules (only jobs applies them, from the build's `BuildSettings`);
    - saving open editors first: nothing saves them before a submit or the final copy.
  - **The fork release.** The patch means `v4.151.0-pedagog.2`, a recipes bump of the deb's sha256s, and assignments rebuilt to get it.
  - **The extension in the allowlist.** On the fork, `AllowedExtensions` applies to it (spike, option 1). The recipe's policy step must list it.
- **Not step 10:**
  - **The `Unable to open 'vscode-git-….sock'` and `'vscode-ipc-….sock'` errors.**
    - **What they are:** VS Code's own sockets in `/tmp`. The git extension makes `vscode-git-*.sock` (its askpass handle), and each extension host makes a `vscode-ipc-*.sock` (`VSCODE_IPC_HOOK_CLI`, for the `code` command in terminals). The user's pod had three `vscode-git` sockets, with `TMPDIR` and `XDG_RUNTIME_DIR` empty.
    - **The cause:** while checking the port proxy (2026-12-24), a test ran a second code-server in that pod (`pedagog-start … --auth none /tmp`), as the student, sharing the student's `~/.local/share/code-server`. It opened `/tmp` as its folder.
    - **No product cause found.** Nothing in pedagog or the recipe opens `/tmp` or points an editor at a socket.
    - **Recommended:** no work. If they appear again in a pod nobody ran a second code-server in, open an issue with what was clicked.
  - **`web_preview`.** With it on, a student can run a second VS Code through `/proxy/<port>/` that the extension doesn't govern (the recipe's param text says so). The server still stops the pod at the end. Its warning and questions are being discussed separately.
  - **`docs/ARCHITECTURE.md`'s stale line:** "steps 7, 8a, 8b, 8c, 9 and 11; the extension and the pages come later" misses step 13 (#248). Step 10's last PR rewrites that paragraph anyway.

## Rationale

- **Ending leaves a dead tab.** After `pedagog end`, the time or staff, the tab stays open and stops responding. #272 fixes a reload. Only something inside the page can move the open tab.
- **Two tabs both work (#254).** The newest-tab cookie is per host, so tabs in one browser share it, and ForwardAuth checks only new requests. This is a known beta gap until this step.
- **The workspace has no Pedagog UI.** Students must use the `pedagog` command for the clock, submitting, results and restore. They get no time warnings and no notice of staff changes.
- **Unsaved editors are lost** from a submit and the final copy. The daemon reads the disk.

## Design

### The code-server patch (fork, `pedagog-window.diff`)
- **Two browser-side commands**, registered in the workbench like the fork's `code-server.logout` (`CommandsRegistry`, no menu item, so they're not in the palette):
  - `pedagog.window.leave(url)`: navigates this tab to `url` (`location.replace`), through the workbench's expected-shutdown path so no "Leave site?" prompt shows;
  - `pedagog.window.close(url)`: `window.close()`. Where the browser refuses (a tab not opened by script, or Safe Exam Browser), it does `leave(url)`.
  - Both take only `http(s)` URLs. A student who binds a key to them only moves their own tab.
- **Reconnection refused (Q5):** when VS Code gives up reconnecting (its "Cannot reconnect" dialog), it reloads the page once. This covers a pod gone before the extension acted, and a disabled extension. #272 then sends the reload to the assignment page.
  - **No reload loop:** a page that ForwardAuth refuses (an older tab, "time is up") is its 401 text, not VS Code.
- **Fork work:**
  - added to `patches/series` after ours;
  - added to `PEDAGOG-RELEASING.md`'s list of our patches, and to `docs/pedagog.md`;
  - a new pedagog-checks row: a test extension calls each command, and the page leaves to the URL.

### The daemon and the api
- **Windows** (`core::api::local`, `crates/daemon`):
  - `POST /v1/windows`: an extension host registers as it activates. One per VS Code window (one per reconnection token), so a reload registers anew and a reconnect doesn't. It answers with an id.
  - `GET /v1/windows/{id}`: what this window must do, polled every second (Q9):
    - `leave {url, why}`;
    - `close {url}` once a newer window registered;
    - `save {seq}`;
    - `ask_still_working`.
  - `POST /v1/windows/{id}`: acks: `saved {seq}`, and `still_here`.
  - A window not polled for 30 s is forgotten: a closed tab's host lingers up to 3 h (5 min once a new connection arrives).
- **The page to leave to (Q2):** the api's stream `state` gains `page`, the assignment page's absolute URL (#272's `to_assignment`). A restart's is `…?launch=open` (Q3).
- **Warnings:** the stream `state` gains `warnings` (minutes before the end, from the student's policy). The extension times them from the daemon's mirrored clock.
- **Saving first (Q6):**
  - Before a submit (`/v1/submit`, so `pedagog submit` too), and when the attempt ends before the final copy, the daemon raises `save`.
  - It waits for every live window's ack, up to 5 s, then goes on.
- **"Still working?" (Q7):** in an untimed session, the daemon asks every hour since the last answer. Until one comes, it stops passing code-server's heartbeat on. The controller's existing 10-minute idle stop then stops the session, with its last checkpoint.
- **What's submitted (Q8):**
  - The controller passes the build's `submission:` rules to the daemon (`PEDAGOG_SUBMISSION_RULES`, JSON, beside `PEDAGOG_SUBMISSION_DIR`).
  - `GET /v1/submit/preview` classifies each file with `core::recipe::submission`'s `accepts`, the rebuildable folders and the snapshot rules: submitted, saved only (in the snapshot), or not saved. It also lists `required` files that are missing.
  - This stays inside the workspace. The app never shows the rules (the product rule).

### The extension (`crates/vscode`, Rust to wasm with wasm-bindgen)
- **Manifest:** `pedagog.pedagog`, `main` only (wasm-bindgen's `--target nodejs` output), `extensionKind: ["workspace"]`, activated `onStartupFinished`. The Pedagog logo in the activity bar.
- **What it does:**
  - **Leaving and closing:**
    - on `leave` it saves (as above), then calls `pedagog.window.leave`;
    - on `close`, `pedagog.window.close`;
    - in a build without the patch, the command is missing, so it shows "This session has ended. Close this tab." instead.
  - **Status bar:** the clock (time left, or elapsed when untimed), with the logo; a click opens the sidebar.
  - **Sidebar** (a Leptos webview, as in the spike):
    - the clock;
    - Submit, and Submit and end;
    - the latest results;
    - the attempt's submissions;
    - Restore;
    - What's submitted;
    - terminal records' disclosure while they're on.
  - **Notifications:**
    - staff notices (time added, end set, stopped, ended, with their message);
    - the `warnings` times;
    - "Still working?";
    - the receipt after a submit.
  - **Explorer marks:** a file decoration for each file: submitted, saved only, or not saved. It's refreshed on save, debounced, from `/v1/submit/preview`.
  - **The submit quick pick:** the preview's counts, then Submit or Submit and end.
- **Restore (Q10):** it runs `/opt/pedagog/bin/pedagog restore … --yes` after its own confirm, reusing step 9's tested apply.
- **Delivery (Q1):**
  - The `pedagog/daemon` image builds the VSIX's folder. Its build stage adds `wasm32-unknown-unknown` and the wasm-bindgen CLI pinned to `Cargo.lock`'s version.
  - The `tools` init container copies it to `/opt/pedagog/ext/pedagog`, beside `bin/pedagog`.
  - The recipe bakes an `extensions.json` entry pointing there, and lists `pedagog.pedagog` in `AllowedExtensions`.
  - The spike showed that a newer extension behind an older baked entry still loads cleanly.

## Alternatives considered

- **An extension-only modal for an older window or an ended session:** it can be dismissed, and the connection stays open. Rejected in #254.
- **Auto-reload on every disconnect:** two tabs in one browser would reload each other in a loop (#254). Q5 reloads only after VS Code gives up.
- **A server-side one-window patch** in code-server: more fork surface than two browser commands (#254).
- **`vscode.env.openExternal(page)`:** it opens a new tab and leaves the dead one.
- **A TypeScript extension:** not needed. The spike's Rust route needs no hand-written JS in the host.
- **Server-side "Still working?"** (an answer column, a controller rule): it needs a migration and an api route for what the heartbeat already does (Q7).
- **Autosave on** (`files.autoSave` in machine settings) instead of saving first: it changes the editor's feel for every assignment, and the user left it at its default (Q6).
- **SSE from the daemon to the extension:** more glue in the extension (streamed `fetch` through wasm-bindgen) for under a second's gain on localhost (Q9).

## Open questions

Each has a recommended answer.

- **Q1. How does code-server load the extension from `/opt/pedagog/ext`?**
  - **Recommended:** option 1, a baked `extensions.json` entry with an absolute `location`, plus `pedagog.pedagog` in `AllowedExtensions`. The spike found it clean, version drift included.
  - **Or option 3:** a custom `--builtin-extensions-dir` of symlinks to code-server's built-ins plus Pedagog's. It's exempt from the allowlist, but it changes the entrypoint and must track the built-ins.
- **Q2. Where does the extension get the assignment page's URL?**
  - **Recommended:** the api's stream `state` (`page`), built by #272's `to_assignment`. Only the api knows `PEDAGOG_PUBLIC_URL`.
  - **Or:** an env var the controller sets. jobs doesn't know the public URL, so jobs would need a new setting.
- **Q3. Where does the tab go for each stop?**
  - **Recommended:**
    - `ended`, `stopped` (Stop for later), `idle`, `lost` and `failed`: the assignment page, which already shows each state (step 13);
    - `restarted`: `…?launch=open`, which reopens VS Code once the new pod is ready.
  - **Or:** the assignment page for all of them, and the student clicks Open VS Code after a restart.
- **Q4. Where does an older window go when it can't close itself?**
  - **Recommended:** the assignment page with `?elsewhere`, which adds one line: "This workspace is open in a newer tab." That's a small web change.
  - **Or:** a page of its own, or the plain assignment page. Its "Open VS Code" button would take the workspace back from the newer tab.
- **Q5. Should the patch reload once when VS Code gives up reconnecting?**
  - **Recommended:** yes. It covers a pod gone before the extension acted, a disabled extension, and a build without the extension. #272 turns that reload into the assignment page.
  - **Or:** leave VS Code's "Cannot reconnect" dialog. The student reloads by hand and #272 still redirects.
- **Q6. When are open editors saved for the student?**
  - **Recommended:** before every submit (sidebar, quick pick, `pedagog submit`), and when the attempt ends, before the final copy. Not before checkpoints.
    - The end's save comes up to about 3 s after the end (the controller's 2 s tick, then a 1 s poll). It saves what was typed by then.
  - **Or:** submits only, so unsaved work at the end is lost, as in desktop VS Code.
  - **Or:** autosave on for every workspace.
- **Q7. How does "Still working?" stop a session?**
  - **Recommended:** the daemon withholds the heartbeat until the student answers. The existing idle stop does the rest, with no migration or api change.
    - With the extension disabled, an untimed session then stops about every 70 minutes, which matches "stop without an answer".
  - **Or:** an answer stored server-side, with a controller rule.
- **Q8. How does the daemon learn the `submission:` rules for the preview and the marks?**
  - **Recommended:** the controller passes the build's rules (`BuildSettings`) as `PEDAGOG_SUBMISSION_RULES`.
  - **Or:** mark only `submission_dir` versus the rest. That's wrong for any assignment with `include` or `exclude`.
- **Q9. How does the extension hear from the daemon?**
  - **Recommended:** it polls `GET /v1/windows/{id}` and `/v1/state` every second, on localhost.
  - **Or:** SSE from the daemon (see Alternatives).
- **Q10. How does the sidebar's Restore apply a plan?**
  - **Recommended:** it runs `pedagog restore … --yes` after its own confirm, reusing step 9's code.
    - The daemon lists it as a program outside a terminal, which is accurate.
  - **Or:** reimplement the apply in the extension through Node's `fs`.
- **Q11. Dependencies:** may `crates/vscode` add `wasm-bindgen-futures` directly (it's already in `Cargo.lock` through the web crate's dependencies), and may the daemon image's build stage install the wasm-bindgen CLI (pinned to the lockfile's version, as the spike did)?
  - **Recommended:** yes to both.
  - Everything else the extension uses is already a workspace dependency (`wasm-bindgen`, `js-sys`, `web-sys`, `leptos`).
- **Q12. What if a student disables the Pedagog extension?** Extensions can be disabled from the Extensions view (spike: not verified for this one).
  - **Recommended:** accept it. The server still keeps time, refuses new requests and stops the pod, and Q5's reload covers the end.
  - The e2e records whether it can be disabled, so the docs say so.
- **Q13. Does code-server still offer "Open in browser" for a forwarded port while `--disable-proxy` is on?** If it does, that link is a 403.
  - **Recommended:** check in 10a's pod. If it offers one, `pedagog-start` writes `remote.autoForwardPorts: false` into the machine settings while `web_preview` is off.
  - Otherwise, nothing to do. Either way, decide it with the `web_preview` discussion.

## Rollback

- **The patch:** recipes goes back to `v4.151.0-pedagog.1`'s sha256s, and the fork's tag stays (tags are never reused). Builds made with `.2` keep it until rebuilt; without the extension's calls, the patch does nothing except Q5's reload.
- **The daemon and api:**
  - the new local routes and stream fields are additive;
  - an older extension ignores fields it doesn't know;
  - reverting the PR removes them, and the extension then shows its "close this tab" fallback.
- **The extension:**
  - Reverting the recipe's `extensions.json` entry and allowlist line stops loading it in new builds.
  - Reverting the daemon image's copy leaves the entry pointing at an empty folder. The spike's option 1 then logs a missing extension and nothing else (to confirm in 10c).
- **No migrations.** Everything stays behind `PEDAGOG_SESSIONS`.

## Steps (PRs)

Estimates are agent hours. Each PR has its tests, and each updates `docs/ARCHITECTURE.md` for what it ships.

1. **10a. The code-server patch** (fork `feat/pedagog-window`; then recipes; then pedagog's submodule bump), **6 h:**
   - `pedagog-window.diff`: `pedagog.window.leave` and `pedagog.window.close` (with the `window.close()` fallback), and Q5's reload;
   - pedagog-checks: a test extension calls each command; a refused reconnection reloads once;
   - release `v4.151.0-pedagog.2` per `PEDAGOG-RELEASING.md` (audit, CodeQL, Trivy);
   - recipes: the new sha256s and `CS_VER`, merged by merge commit. Q13's check is done in this pod;
   - pedagog: bump `recipes`.
2. **10b. The daemon and api for the extension** (`feat/session-windows`), **8 h:**
   - **daemon:** windows (register, poll, ack, forget after 30 s; the newest wins); `save` before submits and the final copy (5 s at most); "Still working?" withholding the heartbeat; `GET /v1/submit/preview`;
   - **api:** `page` and `warnings` in the stream's `state`;
   - **jobs and k8s:** `PEDAGOG_SUBMISSION_RULES` for the daemon;
   - **tests:**
     - daemon unit tests: a newer window tells the older to close; a reload re-registers; a forgotten window; a save waits for acks, then times out; "Still working?" withholds then resumes the heartbeat; the preview's three classes and a missing required file;
     - api tests: `page`, including a restart's `?launch=open`;
     - a k8s test for the env var.
3. **10c. The extension, its delivery, and leaving** (`feat/vscode-extension`), **10 h:**
   - **`crates/vscode`:** activation, registering, polling, `leave` and `close` through the patch's commands, the fallback notification, and saving on `save`;
   - **build:** the daemon image's stage (wasm target, pinned wasm-bindgen CLI), and `cargo xtask` to build the extension folder locally;
   - **delivery:** the `tools` init copies it to `/opt/pedagog/ext/pedagog`;
   - **recipes:** the `extensions.json` entry and `pedagog.pedagog` in the allowlist (merge commit), then the submodule bump;
   - **web:** the assignment page's `?elsewhere` line (Q4);
   - **tests:**
     - Rust unit tests for the directives' handling;
     - kind e2e, extending `session-from-browser`:
       - `pedagog end` moves the VS Code tab to the assignment page, which shows the end;
       - a second `?launch=open` tab closes, or moves, the first;
       - a staff restart reopens VS Code;
       - whether the extension can be disabled (Q12).
4. **10d. The student's UI in VS Code** (`feat/vscode-sidebar`), **14 h:**
   - **pieces:** the status bar clock and logo; the sidebar (clock, Submit, Submit and end, results, submissions, Restore, What's submitted, terminal records' disclosure); notifications for notices, warnings and "Still working?"; the receipt; Explorer marks; the submit quick pick;
   - **tests:**
     - Rust unit tests for the clock's text, warning times and marks;
     - wasm tests for the sidebar's states;
     - kind e2e: Submit from the sidebar gives a receipt and a graded result; + time from the api shows a notice; a policy-locked setting (the terminal profile) can't be changed in a real session (Q22, decided with 8c).
5. **10e. Docs** (`docs/sessions-extension`), **4 h:**
   - `docs/ARCHITECTURE.md`'s Workspace Sessions paragraph, including step 13, which it misses;
   - `docs/notes/code-server.md`, which still shows the old flags, the old `editor.extensions` keys and the nologin terminal;
   - the student docs on what the sidebar's marks mean.

**Total: 42 agent hours.** 10a and 10b can run in parallel. 10c needs both; 10d needs 10c; 10e is last.
