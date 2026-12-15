# Throwaway prototype: a Rust WebAssembly VS Code extension in code-server

**Throwaway. Never merged, not built by CI, not part of the repo's workspace.** It's step 0 (the spike) of [`docs/plans/2026-12-15-workspace-sessions.md`](../../docs/plans/2026-12-15-workspace-sessions.md). Findings: [#134](https://github.com/pedagog-org/pedagog/issues/134). Research: branch `research/rust-wasm-vscode-extension`.

## What it shows

- **Rust imports the VS Code API directly.** `#[wasm_bindgen(module = "vscode")]` compiles to `require('vscode')` in wasm-bindgen's `--target nodejs` output. The manifest's `main` is that generated file, so there's no hand-written JS in the extension host.
- **Driven from Rust (`ext/src/lib.rs`):**
  - an output channel;
  - a status bar item;
  - a notification with an action (awaited as a future);
  - a command;
  - a sidebar webview view (provider object built with `Reflect` + `Closure`);
  - a file decoration provider (`new EventEmitter()`, `new FileDecoration()`, `new ThemeColor()` via `constructor` imports);
  - `executeCommand`;
  - calls to a localhost HTTP "agent" through Node's global `fetch`.
- **The webview page is Leptos (`webview/src/lib.rs`).** It talks to the extension via `postMessage`, which asks the agent. A one-line inline module script (nonce'd) calls wasm-bindgen's `init`. The CSP needs `'wasm-unsafe-eval'` and `connect-src ${cspSource}`.
- **Loading from a read-only `/opt/pedagog/ext/pedagog`:** the baked image (`run/Containerfile`) has one extensions folder per option, all root-owned and `a=rX` as in the workspace recipe.

## Layout

- `ext/`: the extension (Rust, cdylib).
- `webview/`: the Leptos page for the sidebar.
- `extension/`: `package.json` (`main` only, `extensionKind: ["workspace"]`) and the icon.
- `build.sh`:
  - builds with the repo's toolchain, the `web` profile's settings and the wasm-bindgen CLI;
  - zips the VSIX by hand (no npm, wasm-pack or vsce);
  - leaves `out/extension/` and `out/pedagog.spike-0.0.1.vsix`.
- `run/`:
  - `Containerfile` (code-server plus the loading options);
  - `Containerfile.pedagog-base` (pedagog's code-server fork, from the release deb);
  - `run.sh` (a podman pod with the agent stub and code-server on `127.0.0.1:18080`);
  - `agent-stub.js` and `shot.mjs` (headless Chrome over CDP): test tooling, not part of the extension.
- `evidence/`: screenshots from pedagog's fork.

## Run it

```sh
prototypes/vscode-wasm-extension/build.sh
# Optional, pedagog's fork instead of codercom/code-server:4.127.0 (context: a folder with the release deb).
podman build -t localhost/pedagog-code-server-base -f run/Containerfile.pedagog-base <deb-folder>
BASE=localhost/pedagog-code-server-base POLICY=run/policy-with-pedagog.json run/run.sh opt1
node run/shot.mjs /tmp/shot.png 20
podman logs pedagog-spike-agent
podman exec pedagog-spike-code sh -c 'cat ~/.local/share/code-server/logs/*/exthost*/pedagog.spike/Pedagog.log'
podman pod rm -f pedagog-spike
```

Loading options (`run.sh` argument):

- **`opt1`:** the baked `extensions.json` has an entry whose `location` is `file:///opt/pedagog/ext/pedagog`.
- **`opt2`:** a symlink in the baked folder, plus an ordinary `relativeLocation` entry.
- **`opt2b`:** the symlink alone, with no entry.
- **`opt3`:** `--builtin-extensions-dir` pointing at symlinks to code-server's built-ins plus pedagog.
- **`none`:** a control.
