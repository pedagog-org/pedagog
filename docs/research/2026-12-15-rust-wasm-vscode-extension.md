# A VS Code extension in Rust via WebAssembly, in code-server

Research for [#134](https://github.com/pedagog-org/pedagog/issues/134) (map [#112](https://github.com/pedagog-org/pedagog/issues/112)); it supports the extension choice in [#130](https://github.com/pedagog-org/pedagog/issues/130). Facts and a verdict only; no decision.

- Read on 2026-12-15.
- Versions: code-server `4.127.0-pedagog.1` (Code 1.127.0, `pedagog-org/code-server`); `@vscode/wasm-component-model` 1.0.2; `ms-vscode.wasm-wasi-core` 1.0.4; rustc 1.97.
- VS Code source citations are pinned to tag `1.127.0`.
- **Verified** means read in a primary source. **Inferred** means reasoned from source or docs, not tried in a pod. Nothing was built or run for this note.

## Verdict

**Works, with caveats.** The ticket's assumed route doesn't fit; a different route does.

- **The assumed route doesn't fit:** `wasm32-wasip2` / `cargo component` produce a *component* binary. VS Code's tooling instantiates *core* wasm modules with `WebAssembly.compile`, and its WASI host (`wasm-wasi-core`) speaks WASI Preview 1 only, with sockets returning `ENOSYS`. Neither gives the wasm code the VS Code API.
- **Route that fits (A): `wasm-bindgen`, target `wasm32-unknown-unknown`, `wasm-pack --target nodejs`.** Rust calls the VS Code API through `extern` imports, and `async` VS Code calls become Rust futures. A published extension on Open VSX (Cargo Tools) is built this way.
- **Second route (B): VS Code's own component-model tooling** (`wit-bindgen` + `wit2ts` + `@vscode/wasm-component-model`). It runs in Node, but every VS Code call must be a hand-written TypeScript import behind a WIT interface, and it has no async. The glue is about as large as the TypeScript-shell fallback.
- **Caveats (route A):**
  - A JS loader stays: a ~20–40 line `extension.ts` plus wasm-bindgen's generated JS.
  - Some hand-written TS glue is likely (est. 0–150 lines) where Rust bindings are awkward: provider objects, `EventEmitter`s, `Thenable` results.
  - The webview's own page is HTML + JS in the browser either way. It could load a Rust (e.g. Leptos) wasm bundle, which still needs a small JS bootstrap and a CSP allowing wasm.
  - The extension must run in the Node (workspace) extension host, so `localhost` is the pod. It must not have a `browser` entry.
  - Not on VS Code's documented path: Microsoft's blog uses wit-bindgen; their Rust-API exploration was shelved.
  - Untested here: a small prototype in code-server should confirm it before committing.
- **JS glue per route (estimates):**

| Route | Hand-written JS/TS | Generated JS | Notes |
| --- | --- | --- | --- |
| A. wasm-bindgen | loader 20–40 lines + 0–150 lines bridge | wasm-bindgen output | Cargo Tools: ~820 lines TS beside ~6,200 lines Rust, with all imports going through TS files by choice |
| B. VS Code component model | loader ~50 lines + one TS function per VS Code call, est. 200–400 lines | `wit2ts` bindings | No async (`async func` fails in wit2ts); comparable to the fallback |
| C. `wasip2` component + `jco transpile` | loader + shims | jco output, `preview2-shim` | Not a VS Code-documented path; ESM output; untested |
| D. `wasm-wasi-core` (WASI P1 process) | — | — | Doesn't work for this: no VS Code API, no sockets |
| Fallback: TypeScript shell | a few hundred lines | none | Decided in #130 if wasm doesn't work |

## 1. What VS Code offers for wasm extensions

### `@vscode/wasm-component-model` (npm library, not an extension)

- **What it is:** "VS Code's implementation of the WASM component model. Besides the implementation of the canonical ABI the npm package also contains the wit2ts tool to generate TypeScript binding from a WIT file." Verified: [README](https://github.com/microsoft/vscode-wasm/blob/main/wasm-component-model/README.md).
- **Version and licence:** 1.0.2 (2025-06-13), MIT, ~487 KB unpacked, runtime deps `yargs`, `semver`, `uuid`. Verified: [npm registry](https://registry.npmjs.org/@vscode/wasm-component-model).
- **Node support:** its `package.json` exports a `node` entry (`./lib/node/main.js`) beside `browser`. The Node build uses `worker_threads`. Verified: [package.json](https://github.com/microsoft/vscode-wasm/blob/main/wasm-component-model/package.json), `src/node/ril.ts`.
- **What the Rust side is:** a *core* module, `cargo build --target wasm32-unknown-unknown`, with `wit_bindgen::generate!`. The extension loads it with `WebAssembly.compile` and binds it through `wit2ts` output. Verified: [`wasm-component-model` sample](https://github.com/microsoft/vscode-extension-samples/tree/main/wasm-component-model) (`Cargo.toml`, `src/lib.rs`, `src/extension.ts`, `package.json` script `build`).
- **How Rust reaches VS Code:** only through WIT imports that the extension implements in TypeScript, e.g. `import log: func(msg: string)` implemented as `log: (msg) => log.info(msg)`. Verified: same sample; [blog, part 1](https://code.visualstudio.com/blogs/2024/05/08/wasm).
- **Rust calling the VS Code API directly was shelved:** "Although this exploration appears promising, we have decided not to proceed with it for now." The reason given is the lack of async in WebAssembly; they plan to wait for WASI 0.3. Verified: [blog, part 1](https://code.visualstudio.com/blogs/2024/05/08/wasm). The experiment is `rust-api` in the repo: `"private": "true"`, a WIT covering only output channels, commands, text documents and `match-selector`; last functional change 2024-06. Verified: [`rust-api/rust/wit/vscode.wit`](https://github.com/microsoft/vscode-wasm/blob/main/rust-api/rust/wit/vscode.wit).
- **Async:** the module runs synchronously. To keep the extension host free, part 2 runs it in a worker; each import call from the worker blocks with `Atomics.wait` until the main thread answers. Verified: [blog, part 2](https://code.visualstudio.com/blogs/2024/06/07/wasm-part2). `export get: async func()` makes `wit2ts` crash. Verified: [vscode-wasm#240](https://github.com/microsoft/vscode-wasm/issues/240) (open).
- **Components are not loaded as such (inferred):** the samples compile a core module; `WebAssembly.compile` in Node does not accept component binaries. A `wasm32-wasip2` build "outputs a component as opposed to a core wasm module" ([rustc docs](https://doc.rust-lang.org/rustc/platform-support/wasm32-wasip2.html)), so it would need `jco transpile` first (route C).

### `ms-vscode.wasm-wasi-core` (a library extension)

- **What it is:** runs WASI binaries in the extension host, desktop and web. Supports `wasi_snapshot_preview1` and wasi-threads; build with `wasm32-wasip1`. Extensions depend on it via `extensionDependencies` and use the `@vscode/wasm-wasi` npm facade. Verified: [README](https://github.com/microsoft/vscode-wasm/blob/main/wasm-wasi-core/README.md).
- **Process model:** a wasm "process" with stdio (pseudoterminal or LSP over stdio, `@vscode/wasm-wasi-lsp`). It doesn't expose the VS Code API to the wasm code. Verified: README; [blog, part 2](https://code.visualstudio.com/blogs/2024/06/07/wasm-part2).
- **Sockets:** `sock_accept`, `sock_recv`, `sock_send`, `sock_shutdown` all return `Errno.nosys`. Verified: [`wasm-wasi-core/src/common/service.ts` ~line 914](https://github.com/microsoft/vscode-wasm/blob/main/wasm-wasi-core/src/common/service.ts). WASI P2 sockets are requested, not implemented: [vscode-wasm#179](https://github.com/microsoft/vscode-wasm/issues/179) (open). P2/P3 support: [vscode-wasm#52](https://github.com/microsoft/vscode-wasm/issues/52) (open); `wasm-wasi-core-preview2` in the repo is source only and not on Open VSX.
- **Remote hosts:** installed disabled in a dev container because "it is defined to run in the Remote Extension Host"; maintainer: "very likely … the extension runs on the wrong extension host". Verified: [vscode-wasm#108](https://github.com/microsoft/vscode-wasm/issues/108) (open). Not needed by routes A or B.
- **Conclusion:** not useful for pedagog's extension.

### The repo is maintained

- Commits through 2026-12-14; `wasm-wasi-core` 1.0.3 released 2026-10-19. Verified: [commit log](https://github.com/microsoft/vscode-wasm/commits/main).

## 2. Does it run in code-server's Node extension host?

- **Which host runs an extension:** the Node host (local or remote) needs a `main` entry; the web host needs `browser`. "If an extension can run on Node.js and in the browser, a Node.js extension host will be selected if available"; `extensionKind` sets preferences. Verified: [Extension Host docs](https://code.visualstudio.com/api/advanced-topics/extension-host).
- **Route B:** the sample has both `"main": "./out/extension"` and `"browser"`, and the library ships a Node build. So it runs in a Node host. Verified (manifest); running in code-server's remote host is inferred.
- **Route A:** Cargo Tools' VSIX has only `main: ./dist/extension.js`, built by webpack with `target: 'node20'` and `wasm-pack --target nodejs`. It's published to the VS Code Marketplace and Open VSX, and its author says it targets the "VS Code / Theia extension host". Verified: [repo](https://github.com/NickelWenzel/cargo-tools) (`package.json`, `vscode_extension/webpack.config.js`), [announcement](https://users.rust-lang.org/t/cargo-tools-vscode-open-vsx-extension/141527), [Open VSX](https://open-vsx.org/api/NickelWenzel/cargo-tools). code-server not tested by its author (not mentioned).
- **Node version:** code-server's `package.json` has `engines.node: "22"`; WebAssembly and global `fetch` are standard there. Verified: `pedagog-org/code-server` `package.json`.
- **Pin to the Node host:** give the manifest `main` only (no `browser`) and `"extensionKind": ["workspace"]`, so it never runs in the browser's web worker, where `localhost` would be the student's machine. Inferred from the Extension Host docs.

## 3. Open VSX and licences

Checked through the Open VSX API on 2026-12-15:

| Extension | On Open VSX? | Licence | Notes |
| --- | --- | --- | --- |
| `ms-vscode.wasm-wasi-core` | Yes, 1.0.4 (2026-10-20), universal | MIT | Republished by the `open-vsx` bot. Needed only for route D. |
| `ms-vscode.webshell` | Yes, 0.13.0 (2024-06-26) | MIT | Demo; not needed. |
| `ms-vscode.wasm-wasi-core-preview2` | No | — | |
| `NickelWenzel.cargo-tools` | Yes, 0.6.0 | MIT | Route A prior art. |

- **Routes A and B need no helper extension.** Route B's library is an npm dependency bundled into the VSIX (MIT). Route A has no runtime npm dependency (wasm-bindgen's JS is generated; wasm-bindgen and wasm-pack are MIT/Apache-2.0 build tools).
- wasm-bindgen and wasm-pack moved from `rustwasm` to the [`wasm-bindgen`](https://github.com/wasm-bindgen/wasm-bindgen) GitHub org and are active (pushes 2026-12). pedagog's `crates/web` already depends on `wasm-bindgen` 0.2 (with Leptos 0.8 CSR).

## 4. What a minimal Rust extension looks like

### Route A: wasm-bindgen

- **Crate:** `crate-type = ["cdylib"]`; deps `wasm-bindgen`, `wasm-bindgen-futures`, `js-sys`, `serde-wasm-bindgen` (Cargo Tools' set). Verified: [`packages/cargo_tools_vscode/Cargo.toml`](https://github.com/NickelWenzel/cargo-tools/blob/main/packages/cargo_tools_vscode/Cargo.toml).
- **Imports:** Rust declares `extern "C"` blocks with `#[wasm_bindgen(...)]`; `async fn` imports return futures over JS promises, `Closure` passes callbacks. Cargo Tools imports from its own TS files with `raw_module = "…/runtime.ts"`, e.g. `async fn executeCommand(command: &str, rest: Array) -> Result<JsValue, JsValue>`. Verified: [`runtime.rs`](https://github.com/NickelWenzel/cargo-tools/blob/main/packages/cargo_tools_vscode/src/runtime.rs).
- **Importing `vscode` itself (inferred):** `#[wasm_bindgen(module = "vscode")]` would import straight from the VS Code API module, removing most TS. The 2019 crate [`vscode-sys`](https://docs.rs/crate/vscode-sys/0.1.0) did this (`#[wasm_bindgen(module = vscode)]` in `window.rs`, `commands.rs`). It relies on wasm-bindgen's `--target nodejs` output being `require`-able CommonJS ([deployment docs](https://rustwasm.github.io/docs/wasm-bindgen/reference/deployment.html)) and VS Code resolving `require('vscode')` from the extension's files. Untested; it's the first thing a prototype should check.
- **Loader:** Cargo Tools' whole `extension.ts` is 44 lines: store the context, call the Rust `run(workspaceFolder)`, keep an exit token for `deactivate`. Verified: [`vscode_extension/src/extension.ts`](https://github.com/NickelWenzel/cargo-tools/blob/main/vscode_extension/src/extension.ts).
- **Build:** `wasm-pack build --target nodejs` (Cargo Tools drives it from webpack's `WasmPackPlugin`, with `wasm-opt -O`), then bundle to `dist/extension.js` with `vscode` as an external, then `vsce package`. Verified: [`webpack.config.js`](https://github.com/NickelWenzel/cargo-tools/blob/main/vscode_extension/webpack.config.js), root `package.json`. A bundler isn't required (inferred): `tsc` plus copying the wasm-pack `pkg/` into the VSIX would do.

### Route B: VS Code component model

- **WIT** declares imports the extension implements and exports Rust implements, e.g. `import log: func(msg: string); export calc: func(o: operation) -> result<u32, error-code>;`.
- **Rust:** `wit_bindgen::generate!({ world: "calculator" })`, `impl Guest for Calculator`, `export!(Calculator)`.
- **Build:** `cargo build --target wasm32-unknown-unknown`, `wit2ts --outDir ./src ./wit`, `tsc -b`.
- **Loader:** ~50 lines: read the `.wasm` with `workspace.fs.readFile`, `WebAssembly.compile`, build imports with `calculator._.imports.create(service, wasmContext)`, `WebAssembly.instantiate`, `wasmContext.initialize(new Memory.Default(instance.exports))`, `calculator._.exports.bind(...)`.
- Verified: [sample](https://github.com/microsoft/vscode-extension-samples/tree/main/wasm-component-model) (`wit/calculator.wit`, `src/lib.rs`, `src/extension.ts`, `package.json`).

### Size

- **Measured from a published VSIX:** Cargo Tools 0.6.0 is a 494 KB VSIX: `cargo_tools_vscode_bg.wasm` 1.00 MB uncompressed, `extension.js` 60 KB, plus a 109 KB PNG. That's ~6,200 lines of Rust with serde, tracing and futures. Verified: downloaded from [Open VSX](https://open-vsx.org/api/NickelWenzel/cargo-tools/0.6.0/file/NickelWenzel.cargo-tools-0.6.0.vsix), `unzip -l`.
- **For comparison:** `ms-vscode.wasm-wasi-core` 1.0.4 VSIX is 193 KB.
- **pedagog's extension (inferred):** a few hundred KB to ~1 MB of wasm before compression, depending mostly on serde/JSON and HTTP client choices. Size matters little: the VSIX is copied from the agent image into the pod, not downloaded by students. The webview bundle, if Rust, is loaded by the browser and is a separate budget.

## 5. Can it reach the APIs pedagog needs?

All rows are inferred for route A (wasm-bindgen can import JS classes, methods, setters, constructors, and pass closures). Route B needs a WIT function plus a TS implementation per row.

| Need | VS Code API | Route A | Route B |
| --- | --- | --- | --- |
| Status bar item | `window.createStatusBarItem`; set `text`, `tooltip`, `command`; `show()` | Import class with `method`/`setter` bindings | TS import per operation, or a WIT `resource` |
| Notifications | `window.showInformationMessage` etc. (return `Thenable`) | `async fn` import → Rust future | No async; fire-and-forget or callback export |
| Commands | `commands.registerCommand(id, cb)` | Pass a `Closure`; keep it alive | TS registers, calls a wasm export on run (the shelved `rust-api` did this) |
| Explorer marks | `window.registerFileDecorationProvider({ onDidChangeFileDecorations, provideFileDecoration })`, `FileDecoration`, `ThemeColor`, `EventEmitter` | Possible: build the object with `js_sys::Object`/`Reflect` + closures; a ~20-line TS helper is simpler | TS provider calling a wasm export per URI |
| Sidebar webview | `window.registerWebviewViewProvider(id, { resolveWebviewView })`; `webview.html`, `postMessage`, `onDidReceiveMessage` | Same as above; the page itself is HTML + JS in the browser | Same; TS provider |
| Talk to the agent | Not a VS Code API: Node `fetch`, `http`, or `net` (TCP or Unix socket) | Import global `fetch` (Node 22) or `require('http')`/`net`; `web_sys::window()` is absent in Node, so bind `fetch` directly | TS import wrapping `fetch`; result must come back via callback or worker+`Atomics.wait` |

- **The webview page** runs in an iframe in the student's browser, not in the extension host. It reaches the agent only via `postMessage` to the extension (whose `localhost` is the pod). A Rust/Leptos page there is possible (inferred): it needs a JS bootstrap, `webview.asWebviewUri` for the `.wasm`, and a CSP with `'wasm-unsafe-eval'`.
- **The agent over localhost:** containers in a pod share a network namespace and reach each other on `localhost` ([Kubernetes, pod networking](https://kubernetes.io/docs/concepts/workloads/pods/#pod-networking)). The Node extension host runs in code-server's container, so `http://127.0.0.1:<port>` or a Unix socket on a shared volume reaches the sidecar. Inferred.
- **No route lets wasm open sockets itself:** `wasm32-unknown-unknown` std has no OS ("`std::fs` always return errors", [rustc docs](https://doc.rust-lang.org/rustc/platform-support/wasm32-unknown-unknown.html)); `wasm-wasi-core` returns `ENOSYS` for sockets. HTTP is always a JS call (Node's), whatever the route.

## 6. Loading an extension from a second, read-only folder

- **Two flags, one path each:** code-server has `--extensions-dir` and `--builtin-extensions-dir`. Verified: [`src/node/cli.ts`](https://github.com/pedagog-org/code-server/blob/main/src/node/cli.ts). Upstream VS Code server hard-codes the built-in folder; code-server's `integration.diff` patch makes it `args['builtin-extensions-dir'] || join(APP_ROOT, 'extensions')`. Verified: [`patches/integration.diff`](https://github.com/pedagog-org/code-server/blob/main/patches/integration.diff), VS Code [`server.main.ts`](https://github.com/microsoft/vscode/blob/1.127.0/src/vs/server/node/server.main.ts).
- **No "extra extensions folder" option.** Each flag replaces its default; neither takes a list. Verified: [`environmentService.ts`](https://github.com/microsoft/vscode/blob/1.127.0/src/vs/platform/environment/common/environmentService.ts) (`builtinExtensionsPath`, `extensionsPath`).
- **Option 1: an `extensions.json` entry pointing outside the folder.** User extensions are read from the profile's `extensions.json`. An entry with an object `location` (a file URI) outside the extensions folder is kept as an absolute location (`relativeLocation` is only set when the parent is the extensions folder; only a *string* `location` is ignored). Verified: [`extensionsProfileScannerService.ts` ~lines 249–280, 305–316](https://github.com/microsoft/vscode/blob/1.127.0/src/vs/platform/extensionManagement/common/extensionsProfileScannerService.ts). VS Code itself writes such entries: `installFromLocation` scans the folder and adds it to the profile without copying. Verified: [`node/extensionManagementService.ts` line 176](https://github.com/microsoft/vscode/blob/1.127.0/src/vs/platform/extensionManagement/node/extensionManagementService.ts).
  - So the recipe could write, at image build, an entry with `location` `file:///opt/pedagog/ext/pedagog` into the baked, read-only `extensions.json`. The init container fills that folder at pod start. Inferred; the stored `version` may need to match, or be refreshed, when pedagog upgrades. Test it.
- **Option 2: a symlink in the baked folder.** `/var/lib/code-server/extensions/pedagog.pedagog -> /opt/pedagog/ext/pedagog`, plus a normal `relativeLocation` entry. Inferred that the file service follows the symlink; test it.
- **Option 3: a custom built-in folder.** Point `--builtin-extensions-dir` at a folder holding code-server's built-ins plus pedagog's (copied or symlinked). Built-ins are exempt from `AllowedExtensions` ([#115 findings](https://github.com/pedagog-org/pedagog/blob/research/code-server-extensions/docs/research/2026-12-15-code-server-extensions.md)) and can't be uninstalled, only disabled. The folder must then track code-server's built-ins on every code-server upgrade. Inferred.
- **Not suitable:** `--install-extension` takes a VSIX and copies it into the writable extensions folder; `extensionDevelopmentPath` puts the window into extension-development mode.
- **Read-only is fine:** the scanner only reads the extension folder (inferred). Uninstalling needs `extensions.json` to be writable, which it isn't in the current recipe, so students can't remove it (from #115's file modes; inferred).

## 7. Open questions for a prototype

- Does `#[wasm_bindgen(module = "vscode")]` resolve inside the extension host, or must imports go through a local TS file (`raw_module`), as Cargo Tools does?
- Does a route-A VSIX activate in pedagog's code-server image, in the remote host, with `extensionKind: ["workspace"]`?
- Which of options 1–3 in section 6 loads `/opt/pedagog/ext` cleanly, and how does it behave across a pedagog upgrade (new version folder, same path)?
- Does a Leptos page in a webview load under the webview CSP, and how big is it?
- Release wasm size for pedagog's real surface (status bar, webview, commands, decorations, HTTP client).

## Sources

- VS Code blog: [Using WebAssembly for Extension Development](https://code.visualstudio.com/blogs/2024/05/08/wasm) (2024-05-08); [Part Two](https://code.visualstudio.com/blogs/2024/06/07/wasm-part2) (2024-06-07).
- VS Code docs: [Extension Host](https://code.visualstudio.com/api/advanced-topics/extension-host).
- [microsoft/vscode-wasm](https://github.com/microsoft/vscode-wasm): `wasm-component-model`, `wasm-wasi-core`, `rust-api`; issues [#52](https://github.com/microsoft/vscode-wasm/issues/52), [#108](https://github.com/microsoft/vscode-wasm/issues/108), [#179](https://github.com/microsoft/vscode-wasm/issues/179), [#240](https://github.com/microsoft/vscode-wasm/issues/240).
- [microsoft/vscode-extension-samples `wasm-component-model`](https://github.com/microsoft/vscode-extension-samples/tree/main/wasm-component-model).
- [npm `@vscode/wasm-component-model`](https://registry.npmjs.org/@vscode/wasm-component-model).
- Open VSX API: [`ms-vscode/wasm-wasi-core`](https://open-vsx.org/api/ms-vscode/wasm-wasi-core), [`ms-vscode/webshell`](https://open-vsx.org/api/ms-vscode/webshell), [`NickelWenzel/cargo-tools`](https://open-vsx.org/api/NickelWenzel/cargo-tools).
- [NickelWenzel/cargo-tools](https://github.com/NickelWenzel/cargo-tools) and its [announcement](https://users.rust-lang.org/t/cargo-tools-vscode-open-vsx-extension/141527).
- [`vscode-sys` 0.1.0](https://docs.rs/crate/vscode-sys/0.1.0).
- rustc platform support: [`wasm32-wasip2`](https://doc.rust-lang.org/rustc/platform-support/wasm32-wasip2.html), [`wasm32-unknown-unknown`](https://doc.rust-lang.org/rustc/platform-support/wasm32-unknown-unknown.html).
- wasm-bindgen: [`module` attribute](https://rustwasm.github.io/docs/wasm-bindgen/reference/attributes/on-js-imports/module.html), [deployment targets](https://rustwasm.github.io/docs/wasm-bindgen/reference/deployment.html).
- [bytecodealliance/cargo-component](https://github.com/bytecodealliance/cargo-component) ("considered to be experimental"); [bytecodealliance/jco](https://github.com/bytecodealliance/jco) (transpiles components to ES modules for Node and browsers; `preview2-shim`).
- code-server: [`pedagog-org/code-server`](https://github.com/pedagog-org/code-server) `src/node/cli.ts`, `patches/integration.diff`, `package.json`.
- VS Code 1.127.0 source: [`server.main.ts`](https://github.com/microsoft/vscode/blob/1.127.0/src/vs/server/node/server.main.ts), [`environmentService.ts`](https://github.com/microsoft/vscode/blob/1.127.0/src/vs/platform/environment/common/environmentService.ts), [`extensionsProfileScannerService.ts`](https://github.com/microsoft/vscode/blob/1.127.0/src/vs/platform/extensionManagement/common/extensionsProfileScannerService.ts), [`node/extensionManagementService.ts`](https://github.com/microsoft/vscode/blob/1.127.0/src/vs/platform/extensionManagement/node/extensionManagementService.ts).
- [Kubernetes: pod networking](https://kubernetes.io/docs/concepts/workloads/pods/#pod-networking).
