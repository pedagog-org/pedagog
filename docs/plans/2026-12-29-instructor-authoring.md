# Instructor authoring: `hammer new`, YAML autocomplete, local tests, installing hammer, docs

- **Status:** draft, for review. Nothing here is implemented.
- **Decided already (from the user, 2026-12-29):**
  - the schema is generated from Rust with `schemars` 1.x; `jsonschema` is a dev-dependency
    only;
  - framework options get hand-written `options.schema.json` files in python-pytest, each
    tested against its own parser;
  - the schema is served publicly at `GET /api/schemas/assignment.json`;
  - local tests come in two forms, `hammer test` (Docker or Podman) and `hammer test --server`;
  - hammer is released with `dist` (axodotdev) and a new tap, `pedagog-org/homebrew-tap`;
  - the docs go in `docs/authoring/` for now.
- **Related:**
  - #266 (plan: refuse unknown framework options at upload). It conflicts with this plan; see
    "One list of options, shared with #266".
  - #275 (examples as an opt-in submodule) and `2026-12-22-examples-repo.md` step 10
    (`cargo xtask validate`, `judge` moved to core).
  - python-pytest #19–#23 (pedagog-c-cpp 1.0.0, its options and `cases.yaml`).
  - `2026-12-21-cpp-testing.md` (c-cpp:1).

## Summary

```text
instructor's laptop                                pedagog instance
───────────────────                                ────────────────
brew / curl | sh / irm | iex ─► hammer (dist, GitHub Releases, tap)
hammer new ─► my-hw/                               GET /api/schemas/assignment.json (public)
  assignment.yml  # yaml-language-server: $schema ──►  base schema (schemars, from AssignmentYaml)
  tests/ starter/ solution/                            + this instance: OSes, toolchains,
editor: completion + hover + errors                      platform params, frameworks, options
hammer test ─► podman|docker build + run-tests     (options/cases schemas: python-pytest files,
             └► judge (core) ─► pass / fail          copied into recipes beside each helper)
hammer test --server ─► upload to a sandbox course ─► build + validation, no students
hammer upload ─► the course                        response header: latest/minimum hammer
docs/authoring/: install · new · assignment.yml (generated) · pytest · c-cpp · test · upload
```

## What exists today (checked in the code)

- **hammer** (`crates/hammer`): `plan`, `vend`, `upload`, `submit`, account and course
  commands. No `new`, no `test`. Its `about` still reads "Compile Pedagog recipes into
  container build plans".
- **Version:** every crate takes `version.workspace = true`, and the workspace is `0.0.0`
  with `publish = false`. No release, no tag (except `archive/m1-code-server`), no
  `license`/`repository` in any `Cargo.toml`. The repo is public with an AGPL-3.0 `LICENSE`.
- **No draft state.** `assignments_in` lists every assignment of a course to its students,
  with no filter (`crates/store/src/db/assignments.rs:101`). An assignment with no dates
  shows as "isn't open yet". A new upload under an existing slug becomes the current build
  once it validates, and it supersedes a build already in progress.
- **The api has no recipes.** Only jobs loads them (`PEDAGOG_RECIPES_DIR`). The api already
  proxies jobs for recipe facts (`/internal/registries`).
- **Unknown keys at the top level are ignored.** `AssignmentYaml` and `Environment` derive
  `Deserialize` without `deny_unknown_fields`, so a typo such as `polcy:` or
  `environment.toolchain:` is dropped silently. Every block under them refuses unknown keys.
- **`docker build` can't build our images.** Base builds install
  `/pedagog/recipes/lib/vend`, and assignment builds read `/pedagog/ingredients`, both
  through `podman build --volume` (`crates/xtask/src/main.rs`, `BuildBase`/`Build`).
  `docker build` has no `--volume`. This affects `hammer test` with Docker Desktop and the
  examples plan's step 10 with `PEDAGOG_ENGINE=docker`.
- **Windows gaps in hammer:** the sign-in file's path uses `XDG_CONFIG_HOME` or `HOME`
  (`account.rs:24`), and neither is set on Windows by default, so `hammer login` has
  nowhere to save. `upload::is_executable` is `false` off Unix, so uploads from Windows lose
  executable bits. Archive paths are already `/`-joined.
- **The web crate depends on core**, so anything added to core ships to the browser unless
  it's behind a feature (the web budget is 1 MB).
- **Framework helpers:** recipes pin `pedagog-pytest` 1, 2 and 3. c-cpp's checker is
  `c-cpp/src/pedagog_c_cpp/options.py` (`NAMES`, `DEFAULT_NAMES`, `LANGUAGES`,
  `SANITIZERS`, `LEAKS`), and `cases.py` checks `tests/io/cases.yaml`. Both are on
  python-pytest #19–#22, not released yet.
- **Platform params** are typed in the recipe (`ParamDef`: bool, int, str with `regex` or
  `values`, list, map; `info`, `label`, `group`, `runtime`). The schema can be built from
  them as they are.
- **Recipe store** loads only `*.yaml` (`store.rs:68`), so JSON files beside a recipe are
  ignored, which leaves room for them.
- **Homebrew:** no `hammer` formula or cask (`brew info`, 2026-12-29).

## Rationale

- **Authors write YAML blind today.** Mistakes show at `hammer upload` (parse and resolve),
  or at validation minutes later. Some never show: an unknown top-level key, or framework
  options (#260) on an assignment with no solution.
- **The schema has to follow the code.** A hand-written schema drifts from serde. Deriving it
  from `AssignmentYaml` keeps one definition, and the doc comments become the editor's hover
  text.
- **Each instance is different.** Its OSes, toolchain versions, platform params (like
  `web_preview`) and frameworks come from its recipes, so the base schema is filled in per
  instance.
- **Testing should not need an upload.** Today the only real check is an upload, which
  builds in the cluster and replaces the current build. Students see a new assignment as
  soon as it's uploaded.
- **Installing has to be one line on every OS.** Today an instructor needs a Rust toolchain
  and a clone.

## Design

### 1. Creating an assignment

- **`hammer new [DIR]`** asks three things, then writes from a template:

  ```text
  $ hammer new
  Assignment id (lowercase, digits, -): linked-list
  Name students see [Linked List]:
  Framework  1) pytest  2) C/C++ (c-cpp)  [1]: 1
  Platform   1) workspace (VS Code in the browser)  2) upload (students upload files)  [1]: 1
  Created linked-list/
    assignment.yml           (with the schema line, for your editor)
    tests/test_linked_list.py
    starter/linked_list.py
    solution/linked_list.py
  Next: cd linked-list && hammer test
  ```

- **Flags, for scripts and non-terminals:** `--id`, `--name`, `--framework pytest|c-cpp`,
  `--platform workspace|upload`. Without a terminal, a missing flag is an error that names
  it. It refuses a folder that isn't empty.
- **Prompts use `std::io` only,** with no new dependency (Q8).
- **Templates** live in `crates/hammer/templates/<framework>-<platform>/` and are embedded
  with `include_str!`. There are four:
  - `pytest-workspace` and `pytest-upload` now, from `linked-list-python` and its upload
    twin, moved up to `pytest:3`;
  - `c-cpp-workspace` and `c-cpp-upload` once `c-cpp:1` is on recipes `main`. They have a
    unit test and `tests/io/cases.yaml` with two cases, which gets its own schema line.
- **Every YAML file it writes starts with the schema line:**

  ```yaml
  # yaml-language-server: $schema=https://pedagog.example.edu/api/schemas/assignment.json
  ```

  The URL is the signed-in instance's (`Session.api`). With no sign-in, it's the generic
  schema in the pedagog repo (Q7).
- **When signed in,** hammer reads the instance's schema. It warns when a template's
  toolchain or framework isn't offered there, and names the closest one that is.
- **By hand:** the docs show a minimal `assignment.yml` per framework and the folder
  layout. Copying an example from `pedagog-org/examples` works too.
- **Web UI:** the upload page already takes a new assignment as a folder or an archive. The
  docs show it. There's no in-browser editor (not planned here).

### 2. YAML autocomplete through JSON Schema

#### Layer 1: the base schema, generated from Rust

- **The `schemars` 1.x dependency sits behind a `schema` feature in core** (Q2). jobs, xtask
  and hammer turn it on. web doesn't, so nothing reaches the browser.
- **Derive on the whole `AssignmentYaml` tree.** Serde's attributes are followed:
  `rename`, `default`, `deny_unknown_fields` (which becomes `additionalProperties: false`),
  tagged enums, `untagged`, and `try_from` (the source type's schema).

  ```rust
  // crates/core/Cargo.toml
  [features]
  schema = ["dep:schemars"]
  [dependencies]
  schemars = { workspace = true, optional = true }   # "1"

  // crates/core/src/recipe/assignment.rs
  #[derive(Debug, Deserialize)]
  #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
  pub struct AssignmentYaml {
      /// The assignment's id in its course: lowercase letters, digits and `-`.
      pub id: AssignmentId,
      /// What students see it called.
      pub name: String,
      …
      #[serde(default, rename = "assignment")]
      #[cfg_attr(feature = "schema", schemars(skip))] // old uploads only
      pub old_policy: Option<AssignmentPolicy>,
  }
  ```

- **Hand-written `impl JsonSchema`** sits beside each hand-written `Deserialize`, so the
  two are read and changed together:
  - **custom `Deserialize`:** `Versioned`, `PlatformKind`, `FrameworkSpec`,
    `ToolchainSelection`, `PackageSpec`, `Limit`, `Text`, `Warnings`, and the `limits.rs`
    macro's types (the same macro emits both impls);
  - **`try_from = "serde_yaml::Value"`** (`Strip`, `ByteSize`): schemars can't follow
    these, because `Value` has no schema;
  - **`try_from = "String"` types that need a pattern** (`Id`, `ArchivePath`,
    `ToolchainPick`, the date types), so the editor marks a bad one.

  ```rust
  #[cfg(feature = "schema")]
  impl schemars::JsonSchema for ToolchainSelection {
      fn schema_name() -> Cow<'static, str> { "ToolchainSelection".into() }
      fn json_schema(g: &mut SchemaGenerator) -> Schema {
          json_schema!({
              "description": "A toolchain and its version, with addons: `gcc:13+gdb:14`, \
                              or a map with `id`, `allow_coexist` and `addons`.",
              "anyOf": [
                  { "type": "string", "pattern": TOOLCHAIN_PATTERN },
                  { "type": "object", "additionalProperties": false, "required": ["id"],
                    "properties": {
                      "id": { "type": "string", "pattern": PICK_PATTERN },
                      "allow_coexist": { "type": "boolean" },
                      "addons": { "type": "array", "items": { "type": "string" } } } }
              ]
          })
      }
  }
  ```

- **Skipped** (`#[schemars(skip)]`), because they're read only in stored uploads:
  `old_policy` (`assignment:`) and `policy.results` (`Retired`).
- **Hover text:** the doc comments, rewritten for authors where they now speak to developers
  (rustdoc links, type names). Where a comment has to stay technical, the field gets
  `#[schemars(description = "…")]`. A test refuses any description that contains "[`".
  A generator transform copies `description` into `markdownDescription`, which
  yaml-language-server renders.
- **Draft-07 output** (`SchemaSettings::draft07()`, Q3): yaml-language-server's support for
  it is the most complete. `if`/`then` and `$ref` are all the per-instance layer needs.
- **Generic schema, checked in:** `docs/authoring/schema/assignment.schema.json`.
  `cargo xtask schema` writes it, along with the reference page. A core test fails with
  "run `cargo xtask schema`" when the copy differs from what's generated (the `.sqlx` check
  works the same way).

#### Where the schema and serde differ (and the test that pins it)

- **Equal by construction:** keys, nesting, defaults, enums, the string/map forms
  (`anyOf`), and `deny_unknown_fields`.
- **Stricter in the schema, on purpose:** the top level and `environment:` get
  `additionalProperties: false`, though serde ignores unknown keys there (Q1).
- **The schema matches where it can:**
  - `session:`/`snapshot:` only on workspace assignments (`session_problems`), and
    `policy.workspace` likewise (`AssignmentPolicy::problems`): as `if kind = upload then
    session: false`;
  - name patterns (`Id`, `ArchivePath`, `toolchain:version`).
- **Caught only in Rust (documented in the reference page as "checked at upload"):**
  - date order (`open` < `due` < `late_due`, `RawDates`);
  - glob syntax in `submission`/`snapshot` patterns;
  - network rules (`host` vs. a CIDR, and `allow` entries only under `mode: deny`);
  - everything `resolve` checks: the toolchain and addon exist and fit together, a
    framework some toolchain offers, packages and registries, yanks;
  - `version:` under its old name, `assignment:` and `policy.results`.
- **`schema_agrees_with_serde`**, a table test in core (`#[cfg(test)]`, using the
  `jsonschema` dev-dependency):
  - about 40 YAML snippets, many taken from today's parse tests;
  - each is marked `Both` (both accept, or both refuse), `RustOnly("date order")` or
    `SchemaOnly("unknown top-level key")`;
  - a new hand-written impl that drifts fails here.
- **Every example and fixture must validate:** `examples/` (when it's checked out, gated as
  in #275), `crates/jobs/testdata/`, the hammer templates, and the inline fixtures in
  `intake.rs`.

#### Layer 2: the instance's schema

- **`pedagog_core::recipe::schema::assignment_schema(store: &RecipeStore) -> Value`**
  starts from layer 1 and fills in what only this instance knows:
  - **`environment.os`:** an `enum` of its OSes;
  - **toolchains:** `anyOf: [{enum: every id:version, yanks left out}, {pattern}]`, so
    completion lists the versions and `gcc:13+gdb:14` still validates. Each version's
    `info` (if any) is its description;
  - **`environment.platform.params`:** for each (OS, kind) pair, an `if os = … and kind = …
    then params: {…}`, built from the platform recipe's `ParamDef`s. Types, `values`,
    `regex`, defaults and `info` carry over, and runtime params (`web_preview`, `terminal`,
    `file_uploads`, …) carry their `label` and `group` as well;
  - **`testing.framework`:** an `enum` of `pytest:1|2|3`, `c-cpp:1` (from the `pedagog-*`
    helper recipes);
  - **framework options:** for each framework, `if framework.id = c-cpp:1 then options:
    <that framework's options.schema.json>`, inlined under `$defs`. A framework with no
    schema gets `options: {type: object}`.
- **Its own tests:** a fixture store gives the expected enums and conditionals; the real
  recipes' schema is valid draft-07; every example validates against the instance schema
  too.

#### The framework schemas (Python), and how the server finds them

- **python-pytest ships them by hand,** each beside the parser it describes:
  - `src/pedagog_pytest/options.schema.json`: `{"type": "object", "maxProperties": 0}`
    (3.2.0 takes no options);
  - `c-cpp/src/pedagog_c_cpp/options.schema.json`, for `language`, `sources`, `program`,
    `interface`, `flags`, `link`, `defaults.{timeout,memory_mb,output_kb,stack_mb}`,
    `sanitizers`, `leaks` and `warnings`, with descriptions;
  - `c-cpp/src/pedagog_c_cpp/cases.schema.json`, for `tests/io/cases.yaml`.
- **Their tests, in python-pytest:**
  - the schema's property names equal the parser's `NAMES` and `DEFAULT_NAMES` (and
    `cases.py`'s `NODE_KEYS`, `TEST_KEYS` and so on), and its enums equal `LANGUAGES`,
    `SANITIZERS`, `LEAKS`, `BUILDS`, `SCORING` and `LEVELS`;
  - a corpus of option sets, each marked valid or not, must get the same answer from the
    parser and from the schema (Q6: this needs Python's `jsonschema` as a test-only
    dependency).
- **Each release attaches them as assets** (for example `c-cpp-1.0.0-options.schema.json`),
  so a reviewer can compare.
- **Recipes carry a copy beside each helper recipe, and the recipe names it** (Q4):

  ```yaml
  # recipes: toolchains/ubuntu-22/pedagog-c-cpp/1.yaml
  schemas:
    options: 1/options.schema.json          # testing.framework.options
    files:
      tests/io/cases.yaml: 1/cases.schema.json
  ```

  - The recipe bump PR copies the files from the tagged release, the same PR that moves the
    pinned bundle, so the versions line up the way #266 describes.
  - `RecipeStore::load` reads and parses them; a missing or invalid file is a load error
    that says which recipe named it.
  - `ToolchainRecipe` has no `deny_unknown_fields`, so an older pedagog ignores `schemas:`.
  - Every OS's copy of a framework's file must be equal (a load check).
- **Served:** `GET /api/schemas/frameworks/<framework>/<major>/<name>.json`, for example
  `…/c-cpp/1/cases.json`. `hammer new` writes that URL into `cases.yaml`'s schema line.

#### One list of options, shared with #266

- **The conflict:** #266 recommends that the helper's recipe list option names and choices
  in its own `options:` syntax. It rejected "a JSON Schema per release" because:
  - it needs a new dependency;
  - its messages are generic;
  - intake has no release assets.
- **Proposed reconciliation (Q5): the `options.schema.json` in recipes is the one list.**
  - `resolve` reads only names (nested `properties`, `additionalProperties: false`) and
    `enum`s from it, using a small walker in core. There's no runtime JSON Schema crate, and
    #266's friendly messages, did-you-mean and "every problem at once" stay as written.
  - Types and ranges in the schema are used only by editors; at upload they're left to the
    framework, as in #266's Q2.
  - The file lives in recipes, so intake has it.
  - So #266's three objections don't apply. Its step 1 changes from "parse `options:`" to
    "load `schemas.options`", at about the same cost, and its Q6 drift test becomes the
    Python test above.
- **Order:** #266 merges first or rebases onto this design; either way, only one of the two
  syntaxes ever lands.

#### Serving and editors

- **jobs builds both schemas when it starts** and again on `/internal/recipes/rebuild`. It
  serves them at `GET /internal/schemas/…`.
- **The api proxies them publicly** at `GET /api/schemas/assignment.json` and
  `/api/schemas/frameworks/…`, with no sign-in. Responses carry an `ETag` (a hash of the
  body) and `Cache-Control: public, max-age=3600`.
  - What this reveals is the toolchain and framework list, which the public recipes repo
    already shows.
- **Editors:**
  - VS Code with Red Hat's YAML extension (`redhat.vscode-yaml`), Neovim, Helix and Zed all
    use yaml-language-server and read the `# yaml-language-server: $schema=` line;
  - JetBrains IDEs: the docs show how to map the schema by file pattern (to check in the
    spike whether they read the line);
  - the docs' install page lists these.

### 3. Testing locally: both

#### `hammer test [DIR]` (Docker or Podman)

- **What it does:** the same checks `hammer upload` runs first, then build, then
  `run-tests` on the reference solution, then the verdict:

  ```text
  $ hammer test
  ✓ assignment.yml          parsed, resolves against pedagog.example.edu's recipes
  ✓ base image ubuntu-22    cached (built 2026-12-20)
  ✓ build                   2m 11s
  ✓ validation              solution passes 12/12 tests, 40/40 points
  ```

- **`--code DIR`** runs the tests against another folder, such as `starter/` (it should fail)
  or a sample student answer, and shows the results as a student would see them.
- **Shared with `cargo xtask validate`** (examples plan step 10): selection stays in xtask,
  and everything else goes in one place (Q12):
  - checks (factored out of `hammer upload`);
  - engine choice and detection;
  - the build arguments;
  - the run (`--network none` unless `mode: allow`, `--cap-drop ALL` plus the launcher's six
    capabilities, a temporary results folder);
  - the verdict, with `judge` moved to core as step 10 says.
- **Recipes:** hammer needs the instance's recipes (Q10).
  - Signed in, it fetches them from `GET /api/recipes.tar.gz` (course staff). jobs packs its
    recipes folder, leaving out `ingredients/` and `examples/`. hammer caches them by
    `ETag` in `~/.cache/pedagog/recipes/<etag>/` (`%LOCALAPPDATA%` on Windows).
  - `--recipes DIR` or `HAMMER_RECIPES` overrides this, as it does for `plan`.
  - Ingredients come through `hammer vend` into the cache, so the build reads the same
    pinned files the cluster does.
- **Engine:** `--engine podman|docker`, else `PEDAGOG_ENGINE`, else the first of podman and
  docker on `PATH`. A missing or stopped engine gets a friendly error that says how to
  install or start it (Docker Desktop, `podman machine start`).
- **Docker's missing `--volume` (Q11):** the recommendation is a BuildKit render mode.
  - The Containerfile gets `RUN --mount=type=bind,from=recipes,…` and
    `--mount=type=bind,from=ingredients,…` on the steps that need them, and the build is
    given `--build-context recipes=<dir> --build-context ingredients=<dir>`.
  - Docker (buildx) and recent podman both take this; Kaniko keeps today's mode.
  - The spike checks podman's minimum version and Docker Desktop on Windows.
  - This also unblocks examples step 10 on GitHub's docker runners.
- **The base image** is built once per OS and engine, then reused. The first `hammer test`
  takes about as long as `cargo xtask build-base` (10–20 min, to be measured). hammer says
  so before it starts.
- **Architecture:** it builds for the laptop's own (arm64 on Apple silicon, amd64 on most
  Windows machines). The Pis are arm64, so an x86 laptop doesn't prove arm64. The docs say
  so, and `--server` covers it.

#### `hammer test --server [DIR]`: the server builds it, no students see it

- **There's no draft or unpublished state today** (see What exists today). Uploading to the
  real course shows the assignment to students. Re-uploading under an existing slug replaces
  the current build, and supersedes one in progress.
- **Options (Q13):**

  | Option | How | For | Against | h |
  | --- | --- | --- | --- | --- |
  | **A. Sandbox course** (recommended) | hammer creates (once) and uses `sandbox-<user>`, with the caller as its only instructor; a `courses.sandbox` flag refuses students and keeps it out of course counts | Uses the build path as it is: the real cluster, arm64 and Kaniko. The author can open the workspace and submit as course staff | One course per author; cluster load on the Pis | 3 |
  | B. Trial builds | `POST …/assignments?trial=true`: builds and validates, never becomes current, never supersedes; a new slug makes no student-visible row (`trial_builds` table) | Stays in the real course | Touches dispatch, supersede, the build pages and the assignment row; more cases | 7 |
  | C. Draft assignments | `assignments.published_at`; new uploads are drafts until `hammer publish` or the web's Publish | Useful in its own right | Covers new assignments only (a re-upload still replaces the current build); changes what `upload` does by default | 5 |

- **With A, the output** follows `upload --wait --logs`, then gives the build page's link,
  "open it in your sandbox: …", and `hammer submit -c sandbox-<user> …`.
- **Who can use it:** global staff and admins (they can create courses today). A
  course-only grader gets a friendly refusal that says to ask an admin.

### 4. Distributing hammer

- **dist config** in `dist-workspace.toml` (created by `dist init`, then trimmed):

  ```toml
  [dist]
  cargo-dist-version = "<pinned>"
  ci = "github"
  installers = ["shell", "powershell", "homebrew"]
  tap = "pedagog-org/homebrew-tap"
  publish-jobs = ["homebrew"]
  targets = [
    "aarch64-apple-darwin", "x86_64-apple-darwin",
    "x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl",
    "x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc",
  ]
  pr-run-mode = "plan"          # PRs check the release plan only
  install-path = "CARGO_HOME"
  ```

  - `crates/hammer/Cargo.toml`: `[package.metadata.dist] dist = true`, because every crate
    is `publish = false` and dist skips those by default (to confirm in the spike).
  - **Linux builds are musl only, so the binaries are static** (Q16). They run on any distro
    and on the Pis. TLS is already `rustls` with `ring`, with no OpenSSL. arm64 musl builds
    on GitHub's arm64 runner if cross-compiling fails.
  - **Windows arm64** builds on GitHub's `windows-11-arm` runner, or cross from x64. `ring`
    needs clang there; the spike checks this.
- **What a release produces:** `.github/workflows/release.yml`, generated by dist, runs on
  the tag. It builds the six targets and creates a GitHub Release with archives, `.sha256`
  files, `hammer-installer.sh` and `hammer-installer.ps1`. It then pushes `Formula/hammer.rb`
  to the tap.
- **Installs:**
  - macOS and Linux: `brew install pedagog-org/tap/hammer`;
  - Linux and macOS without brew: `curl --proto '=https' --tlsv1.2 -LsSf
    https://github.com/pedagog-org/pedagog/releases/download/hammer-v0.1.0/hammer-installer.sh | sh`;
  - Windows: `powershell -ExecutionPolicy Bypass -c "irm
    https://github.com/pedagog-org/pedagog/releases/download/hammer-v0.1.0/hammer-installer.ps1 | iex"`;
  - the docs also show how to check an archive's `.sha256` for those who'd rather not pipe
    to a shell.
- **Tags and versioning (Q15):**
  - hammer gets its own semver, starting at `0.1.0` in `crates/hammer/Cargo.toml` and
    leaving `version.workspace`;
  - the tag is `hammer-v<semver>`, dist's per-package form, so a later server version has
    its own tags;
  - pre-1.0, a minor version may break, and a patch may not;
  - this decides hammer's version only. pedagog's own versioning stays deferred, and hammer
    can join it later.
- **Release steps:** a PR bumps `crates/hammer/Cargo.toml` and `HAMMER_LATEST`. After it
  merges, the user (or an agent, when asked) pushes the tag `hammer-vX.Y.Z` on `main`.
- **Tap token (Q17), for the user to create:**
  - create the public repo `pedagog-org/homebrew-tap`, with `main` and a README;
  - create a fine-grained personal access token with resource owner `pedagog-org`, only that
    repo, and Contents: read and write (the org must allow fine-grained tokens);
  - store it as the Actions secret `HOMEBREW_TAP_TOKEN` in `pedagog-org/pedagog`;
  - it expires (at most a year): a release after that fails at the tap step and needs a new
    token. The alternative is a GitHub App.
- **Cargo metadata dist and Homebrew want:** `license` (Q18), `repository`, `homepage` and
  `description` on hammer.
- **The server reports the expected hammer (Q14):**
  - core gets `HAMMER_LATEST` (bumped with hammer's version; a hammer test asserts
    `HAMMER_LATEST == env!("CARGO_PKG_VERSION")`) and `HAMMER_MINIMUM` (raised by hand when
    the api changes incompatibly);
  - every api response gets the header `Pedagog-Hammer: latest=0.3.1, minimum=0.3.0`, a
    small layer, so no extra request is needed;
  - hammer compares the header with its own version:
    - below the minimum, it warns on every command: "hammer 0.2.4 is older than this
      server's minimum, 0.3.0, so some commands may fail. Update: `brew upgrade hammer`";
    - below the latest, it warns at most once a day (a stamp file in its config folder);
  - it never refuses to run;
  - the update hint follows how hammer was installed: a Homebrew prefix means `brew
    upgrade`, and dist's install receipt means re-running the installer.
- **Windows readiness, in the same PR:**
  - the sign-in file goes in `%APPDATA%\pedagog\session.json` when `HOME`/`XDG_CONFIG_HOME`
    are unset, using environment variables only (no new dependency);
  - `expand_tilde` uses `USERPROFILE`;
  - uploads from Windows can't carry executable bits. The docs say so, and no template
    needs them;
  - CI gets `cargo test -p hammer` on `windows-latest` and `macos-latest`, only when hammer
    or core changes (Q20).
- **The name "hammer" (Q19):** there's no Homebrew formula or cask by that name, and the tap
  qualifies ours anyway. But Foreman/Red Hat Satellite's CLI is also `hammer` (a Ruby gem),
  so on a machine that has both, one hides the other on `PATH`. A rename now costs:
  - the binary, the docs, the xtask helpers (`build_hammer`, `hammer()`), the e2e, the
    review skill and the ARCHITECTURE section;
  - about 2 h. Later it costs more, once people have installed it.

### 5. Docs: `docs/authoring/`

```text
docs/authoring/
  README.md            the path: install → new → write → test → upload; links to examples
  install.md           hammer per OS and architecture; Docker Desktop (Windows: WSL 2) or
                       Podman; editor setup for autocomplete
  new-assignment.md    hammer new; by hand (minimal files, folder layout); the web upload page
  assignment-yml.md    GENERATED from the schema: every key, type, default, description,
                       and what's checked only at upload
  schema/assignment.schema.json   GENERATED, generic (no instance lists)
  pytest.md            snippets: a test, points, visibility, feedback, isolation
  c-cpp.md             snippets: options, unit tests, I/O tests and cases.yaml
  testing.md           hammer test, --code, --server; what each proves and doesn't
  uploading.md         hammer upload (--wait, --regrade, --take-dates) and the web page
```

- **Concise:** each page fits on a screen or two, and is mostly commands and snippets.
- **Snippets are tested:** each YAML snippet is a file under `docs/authoring/snippets/`,
  included in the page by the generator. The fixture test validates it against the schema
  (and parses it with serde when it's a whole `assignment.yml`).
- **Worked examples** link to `pedagog-org/examples`, which is `examples/` in pedagog once
  #275 merges: `linked-list-python`, `-upload`, and later `avl-cpp` and the HSPT problems.
- **The reference page** is generated by `cargo xtask schema` from the base schema
  (tables per block). The same staleness test covers it.
- **Updates elsewhere:** ARCHITECTURE (hammer's commands and a short "Authoring" section
  pointing here), README (install hammer), SETUP (dev builds stay as they are).

## Alternatives considered

- **A hand-written assignment schema:** drifts from serde, and two places change for every
  key. Rejected by the user in favour of generating it.
- **SchemaStore registration** (editors match `assignment.yml` automatically):
  - the file name is too generic and would catch other tools' files;
  - SchemaStore can't hold one instance's toolchains;
  - it's another repo's review cycle;
  - could be added later for the generic schema only.
- **`.vscode/settings.json` (`yaml.schemas`) written by `hammer new`** in place of the
  schema line: VS Code only, and lost when the folder is copied. The line is in the file
  itself.
- **Schema with no per-instance layer:** no toolchain or param completion, which is most of
  the value.
- **Serving the schema from the api with its own recipes:** the api would need the recipes
  baked in as well. jobs already has them, and proxying is the existing pattern.
- **#266's own `options:` syntax as the source, converted to JSON Schema:** no types or
  descriptions for the editor, and it goes against the decision that the Python packages
  ship the schema.
- **Our own Actions build matrix** in place of dist: we'd write and maintain the targets,
  the installers and the formula updates. dist generates and maintains all of it.
- **`cargo install --git`:** needs a Rust toolchain and a long compile on every laptop, and
  gives no update hints. Kept as a fallback line in the docs.
- **`cargo-binstall` or crates.io:** pedagog isn't published, and a crate would need
  `pedagog-core` published too.
- **dist's self-updater (`hammer-update`):** one more binary. Brew and the installers
  already update.
- **Prompt crates (`inquire`, `dialoguer`) for `hammer new`:** nicer menus, but a new
  dependency (Q8).
- **`hammer test` through a local kind:** the real path, but heavy on a laptop, and Windows
  needs more. `--server` gives the real path instead.

## Risks

- **The schema and serde drift.** Mitigated by `schema_agrees_with_serde`, the
  checked-in-copy test and fixtures validating. Hand-written impls are where it can happen.
- **Python schemas drift from their parsers.** Mitigated by the python-pytest tests and the
  recipes bump PR. If it happens anyway, the editor is wrong but uploads aren't. Upload
  checks only names and `enum`s, which those tests compare exactly.
- **A stricter schema shows red on files that upload fine** (unknown top-level keys before
  Q1 lands; patterns stricter than `try_from`). The agreement table lists each case.
- **The per-instance schema breaks the editor** if jobs builds a bad one. It's validated
  against the draft-07 meta-schema at build time; a failure keeps the previous schema and
  logs it.
- **The BuildKit render mode diverges from Kaniko's.** Both render from one plan, and a
  render test compares the steps. The real check stays `--server` and the e2e.
- **The tap token expires,** and a release fails at its last step. The binaries are already
  on GitHub. Fix: a new token, then re-run the job.
- **Unsigned binaries:** Windows SmartScreen may warn on a downloaded `.exe` (rarer through
  the installers), and macOS doesn't quarantine curl or brew downloads. Signing is left for
  later.
- **"latest" names an unreleased hammer** if the server deploys between the version-bump
  merge and the tag. Mitigated by tagging right after the merge; it's only a warning.
- **A sandbox course loads the Pis** like any build. It's the same per-build cost.
- **`curl | sh`:** the docs offer brew and checksum checks first.

## Rollback

- **Schema (PRs 2 and 5):** revert. Editors lose completion, and nothing else reads the
  schema. If Q5 lands, #266's check reads the schema files: revert both together, or keep
  the walker.
- **The `schemas:` key in recipes:** older pedagogs ignore it (no `deny_unknown_fields`), so
  either order deploys safely.
- **The upload refusal of unknown top-level keys (Q1):** revert; stored uploads were never
  affected.
- **`hammer new` / `hammer test`:** revert. Nothing stored changes.
- **Sandbox courses:** the column's down migration; existing sandbox courses stay as
  ordinary courses, and admins can delete them.
- **dist:** delete `release.yml` and `dist-workspace.toml`. Releases already published stay
  installable. To withdraw one, mark it a pre-release or delete it, and revert the formula
  commit in the tap. Archive the tap; never delete it, because `brew` users would get errors.
- **Version header:** revert. hammer ignores a missing header.

## Steps

| # | Where (branch) | What | Agent h | After |
| --- | --- | --- | --- | --- |
| 1 | scratch | Spike: schemars 1.x on `AssignmentYaml` (try_from, untagged, doc comments, a hand impl); draft-07 `if`/`then` in VS Code's YAML extension and JetBrains; `docker build` and `podman build` with `--build-context` + `RUN --mount` on one example; `dist init`/`dist plan` for the six targets (publish = false, Windows arm64, arm64 musl); web wasm size with and without the feature | 2 | — |
| 2 | pedagog `feat/assignment-schema` | core `schema` feature, derives and hand impls, author-facing descriptions, the description lint, `cargo xtask schema` (JSON + reference page), checked-in copy and staleness test, `schema_agrees_with_serde`, fixtures and templates validate; upload refuses unknown top-level/`environment` keys with did-you-mean (Q1) | 6 | 1 |
| 3 | python-pytest `feat/options-schema` | `options.schema.json` for pedagog-pytest (none) and c-cpp, `cases.schema.json`; tests against the parsers and the corpus (Q6); release assets | 2.5 | c-cpp parts after #19–#22 |
| 4 | recipes `feat/helper-schemas` | `schemas:` on pedagog-pytest 1–3 (and pedagog-c-cpp 1 when it lands), files copied from the release | 0.5 | 3 |
| 5 | pedagog `feat/instance-schema` | `ToolchainRecipe.schemas` loading and load errors; `assignment_schema(store)`; jobs `/internal/schemas/…`; api public proxy with ETag and caching; tests; amend #266 to read names and `enum`s from `schemas.options` (Q5) | 4 | 2, 4 |
| 6 | pedagog `docs/authoring` | `docs/authoring/*` pages and tested snippets; ARCHITECTURE, README | 4 | 2 (c-cpp page after 3) |
| 7 | pedagog `feat/hammer-new` | `hammer new`: prompts and flags, the pytest templates, schema lines, the signed-in toolchain warning; tests (each template parses, validates, resolves against the pinned recipes) | 4 | 2 |
| 7b | pedagog `feat/hammer-new-c-cpp` | c-cpp templates with `cases.yaml` | 1 | 7, c-cpp:1 on recipes `main` |
| 8 | pedagog `feat/hammer-test` | Shared crate (Q12): checks, engine, BuildKit render mode (Q11), run, verdict (`judge` to core); `GET /api/recipes.tar.gz`; `hammer test` with `--code`, `--engine`, `--recipes`; tests for engine choice, run arguments, verdicts, recipe caching | 7 | 1 |
| 9 | pedagog `feat/hammer-test-server` | `courses.sandbox` (migration, students refused, left out of counts); `hammer test --server` | 3 | 8 (shares checks) |
| 10 | pedagog `feat/hammer-release` | Windows fixes; hammer version 0.1.0, metadata; `dist init` and `release.yml`; `HAMMER_LATEST`/`MINIMUM`, the header layer, hammer's warning; Windows and macOS CI for hammer | 4.5 | 1 |
| 11 | user, then agent | User: the tap repo, the token and the secret; push `hammer-v0.1.0`. Agent: check brew, `curl \| sh` and `irm \| iex` on each OS that's to hand | 1 | 10 |
| 12 | pedagog | `cargo xtask review` on kind: schema endpoint, sandbox `--server` run, `hammer test` on two examples; GLOSSARY entry for sandbox course (if Q13 A) | 1.5 | 5, 9 |

- **Total: about 41 agent hours** (Q13 B would add 4; C would add 2).
- **Examples plan step 10 shrinks by about 1.5 h:** its shared checks, run and verdict are
  step 8 here. Whichever starts first builds the shared crate, and the other uses it.
- **Order and parallel work:**
  - Step 1 comes first.
  - Then three independent lines: schema (2 → 5 → 6, 7), local test (8 → 9) and release
    (10 → 11). The release line can ship first, so instructors can install.
  - Steps 3 and 4 wait on python-pytest #19–#23 for c-cpp; the pytest half can go now.
  - #266 should hold until Q5 is answered.

## Open questions

Each is worded so that "yes" takes the recommendation.

- **Q1. Unknown keys at the top level and in `environment:`.** Serde ignores them today.
  Should a new upload refuse them with did-you-mean, using the schema's property list,
  while stored uploads still rebuild as they are? The alternatives are
  `deny_unknown_fields` (a stored upload with a stray key would fail to rebuild) or leaving
  them allowed (the schema would then allow extras too).
- **Q2. Put `schemars` behind a `schema` feature of core,** off for web, so the browser
  bundle doesn't grow? The other way is to always build it (simpler; the spike measures the
  size).
- **Q3. Draft-07 output,** for the broadest yaml-language-server support, rather than
  schemars' default 2020-12?
- **Q4. The framework schemas live in recipes,** named by a `schemas:` key on the helper
  recipe and copied from the python-pytest release in the bump PR? The alternatives are:
  - jobs fetches the release assets (it has no network path for that today);
  - inlining them in the recipe as YAML (no longer the file python-pytest tests).
- **Q5. One list of options:** the recipes' `options.schema.json` is the list #266's upload
  check reads (names and `enum`s, by a small walker, friendly messages kept), so #266's
  `options:` syntax is dropped and #266 is amended?
- **Q6. Python's `jsonschema` as a test-only dependency of python-pytest,** so the corpus
  test checks that schema and parser agree? Without it, the test only compares names and
  enums.
- **Q7. The schema line's URL:**
  - files `hammer new` writes while signed in use that instance's URL;
  - otherwise, and in `pedagog-org/examples`, they use the generic schema at
    `https://raw.githubusercontent.com/pedagog-org/pedagog/main/docs/authoring/schema/assignment.schema.json`.
- **Q8. `hammer new` prompts with `std::io` and flags,** with no prompt crate?
- **Q9. Templates embedded in hammer** and tested against the pinned recipes, rather than
  fetched from the examples repo at run time (which needs network and a moving target)?
  Building and running them in CI goes with examples CI's weekly run.
- **Q10. `hammer test` gets the instance's recipes** from a new `GET /api/recipes.tar.gz`
  (course staff), cached by ETag? The alternatives are GitHub's archive of the pinned recipes
  commit (fails for a private fork), or requiring `HAMMER_RECIPES` (needs a clone).
- **Q11. Docker support through a BuildKit render mode** (`--build-context` and
  `RUN --mount`), checked in the spike? The alternatives are:
  - Podman only (Windows users install Podman Desktop);
  - changing the OS recipe to `COPY` `vend` from the context, with ingredients left to the
    recipes' download fallbacks.
- **Q12. The shared local-run code goes in a new in-workspace crate,** `pedagog-validate`
  (no new external dependency), used by hammer and xtask? The alternatives are a feature in
  core, or a library target in hammer.
- **Q13. `hammer test --server` uses a sandbox course** (option A: one per author,
  students refused)? B is trial builds; C is draft assignments (see the table).
- **Q14. The server reports the latest and minimum hammer in a response header;** hammer
  warns daily below the latest, on every command below the minimum, and never refuses to
  run?
- **Q15. hammer's own semver from `0.1.0`, tagged `hammer-v<semver>`,** separate from the
  deferred pedagog versioning?
- **Q16. Linux binaries are static musl only** (x86_64 and arm64), with no glibc builds?
- **Q17. The tap token is a fine-grained token** limited to `pedagog-org/homebrew-tap`
  (Contents: read and write), stored as `HOMEBREW_TAP_TOKEN`, with a reminder before it
  expires? A GitHub App doesn't expire, but takes more setup.
- **Q18. The `license` field for hammer:** `AGPL-3.0-only` (recommended, as the
  conservative reading of a bare AGPL `LICENSE`) or `AGPL-3.0-or-later`? It shows in the
  Homebrew formula. This is a legal choice: please check it with UF's Office of Technology
  Licensing rather than relying on this summary.
- **Q19. Keep the name `hammer`?** Recommended: keep it. Homebrew has no clash, and the
  Foreman CLI clash is rare on instructors' machines. Renaming now costs about 2 h; later
  it costs more.
- **Q20. Run hammer's tests on Windows and macOS runners in CI,** only for PRs that touch
  hammer or core?
- **Q21. Leave `hammer test --open`** (run the workspace image locally and open VS Code in
  the browser, like `cargo xtask dev`) for later?

## New dependencies

- **Approved:**
  - `schemars` 1.x (core, behind the `schema` feature);
  - `jsonschema` (dev-dependency of core only);
  - `dist`, a release tool in CI only, not a crate dependency.
- **Asked here:** Python's `jsonschema`, test-only in python-pytest (Q6).
- **None otherwise:**
  - the prompts use `std::io` (Q8);
  - the paths on Windows use environment variables;
  - the new crate, if Q12 is accepted, is in the workspace.
