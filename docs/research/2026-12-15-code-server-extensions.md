# VS Code extensions in code-server: sources and installing

Research for [#115](https://github.com/pedagog-org/pedagog/issues/115) (map [#112](https://github.com/pedagog-org/pedagog/issues/112)); it feeds [#121](https://github.com/pedagog-org/pedagog/issues/121) (extensions as toolchain add-ons). Facts and options only; no decision.

- Read on 2026-12-15.
- Versions: code-server `4.127.0-pedagog.1` (Code 1.127.0), from the `pedagog-org/code-server` fork.
- VS Code source citations are pinned to tag `1.127.0`.
- **Verified** means read in a primary source.
- **Inferred** means reasoned from source code but not tried in a running pod.

## 1. Where extensions can come from

### Open VSX (the default)

- **Default gallery:** code-server's `marketplace.diff` patch makes `https://open-vsx.org/vscode/gallery` the default gallery and lets the `EXTENSIONS_GALLERY` env var replace it (a JSON copy of `product.json`'s `extensionsGallery`). Verified: [`patches/marketplace.diff`](https://github.com/pedagog-org/code-server/blob/main/patches/marketplace.diff), [code-server FAQ, "How do I use my own extensions marketplace?"](https://github.com/coder/code-server/blob/main/docs/FAQ.md#how-do-i-use-my-own-extensions-marketplace).
- **No malicious-extension list (inferred):** the same default sets `controlUrl: ""`. The control manifest is VS Code's list of malicious and deprecated extensions, so the image probably gets none.
- **Who publishes:** authors publish to Open VSX themselves. Open-source extensions whose authors don't are republished by the Eclipse-run [`open-vsx/publish-extensions`](https://github.com/open-vsx/publish-extensions) CI, shown as `publishedBy: open-vsx` in the API. All of Microsoft's Python extensions on Open VSX arrive this way.
- **Server:** the [Open VSX server](https://github.com/eclipse-openvsx/openvsx) is EPL-2.0 and can be self-hosted. Container images are on `ghcr.io/eclipse-openvsx/`.
- **Rate limits:** open-vsx.org is moving to tiered rate limits for "sustained, high-volume automated" traffic. No numbers are published. Normal developer use is said to be unchanged. ([Eclipse blog, 2026-02-11](https://blogs.eclipse.org/node/8762))
- **Per-version files:** the Open VSX API (`https://open-vsx.org/api/<ns>/<name>`) gives each version's VSIX URL, per-platform downloads, a `.sha256` file and a signature. A VSIX can therefore be pinned and vendored like any other ingredient.

### Microsoft's Visual Studio Marketplace: not allowed

- **The terms:** the [Marketplace Terms of Use](https://aka.ms/vsmarketplace-ToU) (last updated September 2025) say: "Marketplace Offerings are intended for use only with In-Scope Products and Services and you may not install, reverse-engineer, import or use Marketplace Offerings in products and services except for the In-Scope Products and Services." In-Scope means Visual Studio, Visual Studio Code, GitHub Codespaces, Azure DevOps and their successors. code-server is not one of them.
- **code-server's position:** the [code-server FAQ](https://github.com/coder/code-server/blob/main/docs/FAQ.md#why-cant-code-server-use-microsofts-extension-marketplace) says that for this reason it can't offer Marketplace extensions. It "strongly discourage[s]" pointing `EXTENSIONS_GALLERY` at Microsoft's marketplace.
- **Licences of individual extensions:** some closed-source Microsoft extensions carry their own licences that tie them to Microsoft products:

| Extension | Licence or limit | On Open VSX? |
| --- | --- | --- |
| Pylance (`ms-python.vscode-pylance`) | "licensed for use in Microsoft products and services only, so can only be used on official Microsoft builds of Visual Studio Code and GitHub Codespaces" ([Pylance FAQ](https://github.com/microsoft/pylance-release/blob/main/FAQ.md)) | No |
| C/C++ (`ms-vscode.cpptools`) | "You may install and use … only with Microsoft Visual Studio, … Visual Studio Code, Azure DevOps, Team Foundation Server, and successor Microsoft products" ([licence](https://github.com/microsoft/vscode-cpptools/blob/main/RuntimeLicenses/cpptools-LICENSE.txt)) | No |
| Remote (SSH, Containers, WSL), Live Share | closed source; unavailable in code-server ([code-server FAQ](https://github.com/coder/code-server/blob/main/docs/FAQ.md#why-cant-code-server-use-microsofts-extension-marketplace)) | No |
| C# (`ms-dotnettools.csharp`) | not on Open VSX | No |

- **Open-licensed Microsoft extensions are fine:** many Microsoft extensions are MIT-licensed and are on Open VSX. Examples: `ms-python.python`, `ms-python.debugpy`, `ms-python.pylint`, `ms-python.flake8`, `ms-python.black-formatter`, `ms-python.mypy-type-checker`, `ms-toolsai.jupyter` and `ms-vscode.cmake-tools`. Each Open VSX entry links its licence. The rule is per extension, not per publisher.

### Local VSIX files

- **Install by path:** `code-server --install-extension /path/x.vsix`, or **Extensions: Install from VSIX** in the Command Palette. Verified: [code-server FAQ, "How do I install an extension manually?"](https://github.com/coder/code-server/blob/main/docs/FAQ.md#how-do-i-install-an-extension-manually).
- **Dependencies and packs:** when the install comes from a VSIX, VS Code still tries to install the extension's dependencies and pack members from the gallery. If it can't reach the gallery, it ignores them. Verified: `abstractExtensionManagementService.ts`, around line 417.

## 2. Open alternatives to the forbidden extensions

Data from the Open VSX API on 2026-12-15:

| Need | Forbidden | Open option on Open VSX | Notes |
| --- | --- | --- | --- |
| Python language server | Pylance | `detachhead.basedpyright` (MIT, universal) | "re-implements many features exclusive to pylance" ([docs](https://github.com/detachhead/basedpyright/blob/main/docs/benefits-over-pyright/pylance-features.md)). It may crash without `ms-python.python` unless `basedpyright.importStrategy` is `useBundled` ([docs](https://github.com/detachhead/basedpyright/blob/main/docs/installation/ides.md)). |
| Python language server | Pylance | `ms-pyright.pyright` (MIT) | Last Open VSX release 1.1.402, 2025-06-12: stale. |
| Python language server (fallback) | Pylance | built into `ms-python.python` | `python.languageServer: Default` uses "Pylance if installed and available, otherwise fallback to Jedi" ([package.nls.json](https://github.com/microsoft/vscode-python/blob/main/package.nls.json)). |
| Python lint/format | none | `charliermarsh.ruff` (MIT, per-platform builds including `linux-arm64`) | Bundles the ruff binary. |
| Python debugging | none | `ms-python.debugpy` (MIT, `linux-arm64` build) | Allowed. Depends on `ms-python.python`. |
| C/C++ language server | C/C++ (cpptools) | `llvm-vs-code-extensions.vscode-clangd` (MIT, universal) | Needs a `clangd` binary; it prompts to download one if none is on PATH ([README](https://github.com/clangd/vscode-clangd)). The `clangd:14` toolchain provides it. |
| C/C++ debugging | C/C++ (cpptools) | `vadimcn.vscode-lldb` (MIT) | Open VSX has only a `universal` build. GitHub releases ship a `codelldb-bootstrap.vsix` plus per-platform VSIXes. The universal build may need to download the platform part at first use (inferred; check). |
| C/C++ debugging (gdb) | C/C++ (cpptools) | `webfreak.debug` (public domain) | GDB/LLDB front end. Last release 2024-02-07. |
| Rust | none | `rust-lang.rust-analyzer` (MIT/Apache-2.0, `linux-arm64` build) | Its newest release needs VS Code ^1.144. See "Version compatibility" below. |
| Java | none | `redhat.java` (EPL-2.0), `vscjava.vscode-java-debug` | |
| C# | `ms-dotnettools.csharp` | `muhammad-sammy.csharp` (free-vscode-csharp) | Its licence points to `RuntimeLicenses/license.txt`; read it before use. |

## 3. How extensions can be installed

### What the image does today

- **Where it happens:** [`recipes/platforms/ubuntu-22/workspace.yaml`](../../recipes/platforms/ubuntu-22/workspace.yaml) installs extensions while the image builds.
- **Step by step:**
  1. A build param `extensions.install` (a list of IDs) runs `code-server --extensions-dir /var/lib/code-server/extensions --install-extension "$ext"` for each ID. Build steps have network access ([ARCHITECTURE.md, "Network: Build-Time and Runtime"](../ARCHITECTURE.md)).
  2. The step then runs `chown -R root:root` and `chmod -R a=rX` on that directory. Students (code-server runs as `USER student`) can't add, remove or change extensions on disk. Merged in recipes PR #2; rationale in [`docs/notes/code-server-image-hardening.md`](../notes/code-server-image-hardening.md).
  3. The entrypoint passes `--extensions-dir /var/lib/code-server/extensions`.
  4. `/etc/vscode/policy.json` gets `AllowedExtensions` set to the union `extensions.install + extensions.allow` (an object of `{id: true}`).
  5. It also deletes six built-in extensions: `tunnel-forwarding`, `simple-browser`, `github`, `github-authentication`, `copilot` and `terminal-suggest`.
- **Who sets the list:** the assignment, under `environment.platform.params.extensions`. Examples:
  - [`recipes/examples/pointers.yaml`](../../recipes/examples/pointers.yaml) installs `llvm-vs-code-extensions.vscode-clangd`.
  - [`python-versions.yaml`](../../recipes/examples/python-versions.yaml) installs `ms-python.python`.
- **Toolchains can't suggest extensions yet:** `ToolchainRecipe` has `id`, `version`, `os`, `params`, `steps`, `addons`, `coexist` and `ingredients`, but no extension field ([`crates/core/src/recipe/toolchain.rs`](../../crates/core/src/recipe/toolchain.rs)).

### Option A: bake into the image at build (current)

- **For:**
  - Simple.
  - Works with egress denied at runtime.
  - Kaniko caches the result.
  - The installed set is fixed and read-only.
- **Against:** changing the list means a rebuild. Once a student session starts, a workspace assignment is locked ([ARCHITECTURE.md, "Assignment Updates"](../ARCHITECTURE.md)).
- **Reproducibility:** an ID without a version installs the newest version that is compatible at build time. The CLI accepts `id@version` to pin one ([code-server `cli.ts`](https://github.com/coder/code-server/blob/main/src/node/cli.ts)).
- **Cache interaction:** Kaniko caches `RUN` layers by their script text (ARCHITECTURE.md, Builds). So an unpinned ID keeps whatever version the cache first fetched, until the layer is invalidated.
- **Option A2, vendored VSIX ingredients:** download VSIX files as sha256-pinned `ingredients:`, stored in Garage like `code-server.deb`, and install them by path.
  - For: reproducible; no build-time dependency on open-vsx.org; fits the ingredient mechanism that already exists.
  - Against: the recipe must also pin each extension's dependencies and pack members, because a VSIX install with no gallery skips them.

### Option B: an extensions directory on a volume

- **How:** mount a volume at the `--extensions-dir` path, for example a read-only volume shared by every session of an assignment, filled by a Job.
- **For:** the list changes without a new image.
- **Against:**
  - It's a second artifact to version alongside the image.
  - It's read-only to the student only if it's mounted read-only.
  - Building it needs the same pinning work as A2.
- **What the server watches:** a running server watches the profile manifest `extensions.json` in that directory, and the directory itself, for changes made "by another source". It adds and removes extensions live (see section 4). Verified: `extensionsWatcher.ts` and `extensionManagementService.ts`, `watchForExtensionsNotInstalledBySystem`.
- **Manifest required:** code-server needs `extensions.json` in the directory. The recipe writes `[]` when nothing was installed, because code-server can't create the file in a read-only directory.
- **Two directories:** `--builtin-extensions-dir` is a second directory flag. Extensions there are treated as built-in: the allowlist ignores them (see section 5) and the user can't uninstall them. Flag verified in `cli.ts`; the behaviour is inferred from `isBuiltin` handling.

### Option C: install into a running session

- **Who can install:**
  - The student, from the Extensions view: needs a writable extensions directory, egress to the gallery, and a policy that allows the ID.
  - Staff or a controller: `code-server --extensions-dir … --install-extension …` run inside the pod, for example with `kubectl exec`, as a user who can write the directory.
- **For:** no rebuild, and per-session changes are possible.
- **Against:**
  - It needs egress to a gallery, or a VSIX already on disk.
  - Results differ between sessions.
  - It's gone after a pod restart unless the directory is persistent.
  - With today's root-owned, read-only directory, neither the student nor an `exec` as `student` can install.
- **`allow` doesn't work today (inferred):**
  - The `allow` param ("additional extension IDs to permit at runtime") can't take effect: the directory isn't writable by `student`, and the default `network.mode: deny` blocks open-vsx.org.
  - [`docs/notes/code-server.md`](../notes/code-server.md) ("student may install manually") predates the read-only directory.

## 4. Adding or removing an extension in a running session

- **Install, enable, uninstall:** after any of these, the workbench applies a "delta" to the running extension hosts. Verified: `abstractExtensionService.ts`, `_handleDeltaExtensions`, `_canAddExtension`, `canRemoveExtension`.
- **Adding works live:** a new extension is added if no version of it is already loaded, and it activates if its activation events already fired.
- **Upgrading needs a restart:** replacing a loaded version is refused while the old one is registered, so an upgrade waits for **Restart Extensions**.
- **Removing needs a restart once activated:** `canRemoveExtension` returns false once activation has started ("Extension is running, cannot remove it safely"). The extension keeps running until the extension host restarts.
- **What VS Code shows:** uninstall, disable and update "prompt you to restart the extension host" (**Restart Extensions**), which is lighter than a full window reload ([VS Code docs, Extension Marketplace](https://code.visualstudio.com/docs/configure/extensions/extension-marketplace)).
- **Changes made outside the UI:** a CLI install from another process, or a swapped volume, updates `extensions.json`. The server's watcher fires `onDidChangeExtensionsByAnotherSource`, which goes through the same delta path. A change from outside therefore shows up without a restart, with the same limits on removing (inferred from source; not tried in a pod).
- **Policy changes:**
  - Server side, `FilePolicyService` watches `/etc/vscode/policy.json` and refreshes when it changes (`filePolicyService.ts`, lines 39–41).
  - Browser side, pedagog's `server-policy.diff` embeds the policy in the page when the page is rendered (`ServerFilePolicyService`, a static snapshot). The browser picks up a policy change only after the window reloads (inferred).
  - When the allowlist does change, `AllowedExtensionsService` fires `onDidChangeAllowedExtensions`, and newly disallowed user extensions become `DisabledByAllowlist`.
- **Getting new files into a running pod:** to change policy or the extension list without a rebuild, the files would come from a mount. A ConfigMap mounted as a volume is "eventually updated" through the kubelet's periodic sync. A ConfigMap mounted with `subPath` "will not receive ConfigMap updates". ([Kubernetes docs, ConfigMaps](https://kubernetes.io/docs/concepts/configuration/configmap/#mounted-configmaps-are-updated-automatically))

## 5. Policies and settings that restrict extensions

- **`AllowedExtensions` policy (setting `extensions.allowed`):** available since VS Code 1.96 ([enterprise docs](https://code.visualstudio.com/docs/enterprise/extensions)). Behaviour from `allowedExtensionsService.ts`:
  - **Keys:**
    - A key with a dot is an extension ID.
    - A key without a dot is a publisher.
    - `"*"` matches everything.
    - Values are `true`, `false`, `"stable"` (no pre-releases), or a list of exact versions, optionally with `@platform`.
  - **Precedence:** a specific rule beats a publisher rule. Version ranges and wildcards other than `"*"` aren't supported.
  - **Unset, not an object, or exactly `{"*": true}`:** everything is allowed. An **array is silently ignored**, as [`docs/notes/code-server.md`](../notes/code-server.md) already records.
  - **An empty object `{}`:** blocks every user extension. That's what today's recipe writes when `install` and `allow` are both empty (`add // {}`).
  - **Built-in extensions are exempt:** only `ExtensionType.User` extensions can become `DisabledByAllowlist` (`extensionEnablementService.ts`, line 467).
  - **What the student sees:** a disallowed extension that is installed is disabled, with "it is not in the allowed list". Disallowed gallery results are hidden from search.
- **Linux policy file:** `/etc/vscode/policy.json`, with policy names as keys ([enterprise policies](https://code.visualstudio.com/docs/enterprise/policies)). Stock code-server ignores it ([coder/code-server#7672](https://github.com/coder/code-server/issues/7672)). Pedagog's `server-policy.diff` wires it in ([`docs/plans/2026-07-10-code-server-policy.md`](../plans/2026-07-10-code-server-policy.md)).
- **Other extension policies:**
  - `ExtensionsAutoUpdate` and `ExtensionsAutoUpdateDelay`.
  - `ExtensionGalleryServiceUrl`, which sets the gallery URL.
  - `ExtensionGalleryAuthProvider`.
- **What the policy docs don't offer:** no policy or setting to hide the Extensions view or turn off installing as such. The closest is `AllowedExtensions` with `"*": false` or `{}`.
- **Bootstrap folder:** the enterprise "bootstrap extensions" folder is Windows-only.
- **Private Marketplace:** needs VS Code desktop 1.99+ and a GitHub Enterprise or Copilot Business/Enterprise sign-in. It does **not** support VS Code Server or VS Code for the Web, so it doesn't apply here ([enterprise docs](https://code.visualstudio.com/docs/enterprise/extensions)).
- **Other layers already used:**
  - Machine settings `extensions.autoUpdate: false` and `extensions.autoCheckUpdates: false`.
  - The read-only extensions directory.
  - NetworkPolicy egress, which blocks open-vsx.org at runtime by default.
  - Signature verification is turned off in code-server (`signature-verification.diff`), so it isn't a control here.
- **`extensions.gallery.serviceUrl`:** a student can set it in `User/settings.json`. Only egress blocking makes that harmless ([`docs/notes/code-server.md`](../notes/code-server.md)).

## 6. Version compatibility and packs

- **Compatible versions:** VS Code installs the newest gallery version compatible with its engine (`checkAndGetCompatibleVersion`). With Code 1.127, `rust-lang.rust-analyzer` (newest needs ^1.144) resolves to an older release. Upgrading code-server changes which versions resolve.
- **Packs vs dependencies:** pack members missing from the gallery are skipped ("Skipping the packed extension as it cannot be installed"), but a missing hard *dependency* fails the install (`abstractExtensionManagementService.ts`, `getAllDepsAndPackExtensions`).
- **`ms-python.python` on Open VSX is a pack:**
  - Its pack is `ms-python.vscode-pylance`, `ms-python.debugpy` and `ms-python.vscode-python-envs`.
  - Pylance is skipped; debugpy and python-envs are installed.
  - `python-versions.yaml` lists only `ms-python.python` in `install`, so `AllowedExtensions` would be `{"ms-python.python": true}`. **debugpy and python-envs would then be installed but disabled by the allowlist**, so Python debugging is off (inferred; confirm in a built image).
  - Whatever list toolchains suggest will have to include pack members and dependencies, or the recipe must expand them.

## 7. Docs that disagree with the code (worth fixing in the plan's PR)

- **ARCHITECTURE.md's YAML example:** it shows `environment.editor.extensions.install: [cpptools]`. The real key is `environment.platform.params.extensions`. Also, cpptools isn't on Open VSX and is licensed only for Microsoft products.
- **`docs/notes/code-server.md`:**
  - It still says extensions live in `~/.local/share/code-server/extensions`.
  - It still calls the platform `interactive`.
  - It describes `allow` as student-installable.
  - It mentions an `editor.extensions.lock` key that doesn't exist.
- **The `allow` param's description** ("permit at runtime") promises something today's directory permissions and default egress prevent.

## Sources

- **Repo:**
  - `recipes/platforms/ubuntu-22/workspace.yaml`
  - `recipes/examples/{pointers,python-versions}.yaml`
  - `recipes/toolchains/ubuntu-22/{python,clangd}/*`
  - `crates/core/src/recipe/{toolchain,platform}.rs`
  - `crates/core/src/recipe/resolve/params.rs`
  - `crates/core/src/recipe/render/containerfile.rs` (`USER student`)
  - `docs/ARCHITECTURE.md`
  - `docs/notes/code-server.md`
  - `docs/notes/code-server-image-hardening.md`
  - `docs/plans/2026-07-10-code-server-policy.md`
- **code-server fork patches:** [`marketplace.diff`](https://github.com/pedagog-org/code-server/blob/main/patches/marketplace.diff), [`signature-verification.diff`](https://github.com/pedagog-org/code-server/blob/main/patches/signature-verification.diff), [`server-policy.diff`](https://github.com/pedagog-org/code-server/blob/main/patches/server-policy.diff).
- **code-server upstream:** [FAQ](https://github.com/coder/code-server/blob/main/docs/FAQ.md), [`src/node/cli.ts`](https://github.com/coder/code-server/blob/main/src/node/cli.ts).
- **VS Code 1.127.0 source:**
  - [`extensionsWatcher.ts`](https://github.com/microsoft/vscode/blob/1.127.0/src/vs/platform/extensionManagement/node/extensionsWatcher.ts)
  - [`extensionManagementService.ts`](https://github.com/microsoft/vscode/blob/1.127.0/src/vs/platform/extensionManagement/node/extensionManagementService.ts)
  - [`abstractExtensionManagementService.ts`](https://github.com/microsoft/vscode/blob/1.127.0/src/vs/platform/extensionManagement/common/abstractExtensionManagementService.ts)
  - [`abstractExtensionService.ts`](https://github.com/microsoft/vscode/blob/1.127.0/src/vs/workbench/services/extensions/common/abstractExtensionService.ts)
  - [`allowedExtensionsService.ts`](https://github.com/microsoft/vscode/blob/1.127.0/src/vs/platform/extensionManagement/common/allowedExtensionsService.ts)
  - [`extensionEnablementService.ts`](https://github.com/microsoft/vscode/blob/1.127.0/src/vs/workbench/services/extensionManagement/browser/extensionEnablementService.ts)
  - [`filePolicyService.ts`](https://github.com/microsoft/vscode/blob/1.127.0/src/vs/platform/policy/common/filePolicyService.ts)
- **VS Code docs:** [Extension Marketplace](https://code.visualstudio.com/docs/configure/extensions/extension-marketplace), [Enterprise extensions](https://code.visualstudio.com/docs/enterprise/extensions), [Enterprise policies](https://code.visualstudio.com/docs/enterprise/policies).
- **Licences and terms:** [Marketplace Terms of Use](https://aka.ms/vsmarketplace-ToU) (September 2025), [Pylance FAQ](https://github.com/microsoft/pylance-release/blob/main/FAQ.md), [cpptools licence](https://github.com/microsoft/vscode-cpptools/blob/main/RuntimeLicenses/cpptools-LICENSE.txt).
- **Open VSX:** [API](https://open-vsx.org/api/ms-python/python), [server](https://github.com/eclipse-openvsx/openvsx), [publish-extensions](https://github.com/open-vsx/publish-extensions), [rate-limit post](https://blogs.eclipse.org/node/8762).
- **Extensions:** [basedpyright docs](https://github.com/detachhead/basedpyright/tree/main/docs), [vscode-clangd](https://github.com/clangd/vscode-clangd), [codelldb releases](https://github.com/vadimcn/codelldb/releases), [vscode-python `package.nls.json`](https://github.com/microsoft/vscode-python/blob/main/package.nls.json).
- **Kubernetes:** [ConfigMaps](https://kubernetes.io/docs/concepts/configuration/configmap/#mounted-configmaps-are-updated-automatically).
