# Instructor authoring: `hammer new`, YAML autocomplete, local tests, installing hammer, docs, and a language server

- **Status:** draft, revised with the answers of 2026-12-31 (Decisions). Nothing here is
  implemented.
- **Two phases:**
  - Phase 1 ships first: `hammer new`, the JSON Schema, `hammer test` (with `--open`),
    `hammer test --server`, releases, and `docs/authoring/`.
  - Phase 2 comes next: `hammer lsp`, and an editor extension that starts it.
- **One principle throughout (the user):** "i dont want to bake in any defaults that can
  become stale... hence discovery based on the recipes."
  - Frameworks, their options, templates, toolchains, OSes and platform params all come from
    recipes at run time. The server reads its own recipes; hammer gets them from the server
    (`GET /api/recipes`) or a local recipes folder.
  - pedagog itself keeps only what's structural: what's derived from its Rust types.
  - See "What's structural, and what's discovered".
- **Related:**
  - #266 (plan: refuse unknown framework options at upload): it reads the same options files
    (Q5).
  - #275 and `2026-12-22-examples-repo.md` step 10 (`cargo xtask validate`, `judge` moved to
    core).
  - `2026-12-29-sessions-step-10.md` (#273): the student extension `crates/vscode`, in Rust
    with wasm-bindgen. Phase 2's extension follows the same route.
  - python-pytest #19–#23 (pedagog-c-cpp 1.0.0).

## Summary

```text
instructor's laptop                                 pedagog instance (jobs has the recipes)
───────────────────                                 ───────────────────────────────────────
brew / curl | sh / irm | iex ─► hammer (dist: 6 targets, GitHub Releases, pedagog-org/homebrew-tap)
hammer ◄── GET /api/recipes ──────────────────────  recipes (no ingredients, no examples)
        (or --recipes DIR)                          GET /api/schemas/assignment.json (public)
hammer new ─► menus from recipes: OS, platform,       = structural schema (schemars, Rust types)
              framework, toolchain                    + discovered: OSes, toolchains, params,
            └► assignment.yml (written from Rust        frameworks, each framework's options
               types) + the framework's template      (the framework's options.schema.json,
               (from its pedagog-<id> recipe)          named by its pedagog-<id> recipe)
hammer test ─► podman (then docker) build + run-tests + judge (core)
hammer test --open ─► the workspace on localhost, in the browser
hammer test --server ─► a sandbox course (real build path, no students) + links
hammer upload ─► the course + links to the build page and the assignment page
phase 2: hammer lsp ◄─ VS Code / code-server extension (Open VSX), Neovim, Helix, JetBrains (LSP4IJ)
```

## What exists today (checked in the code)

- **hammer** (`crates/hammer`): `plan`, `vend`, `upload`, `submit`, account and course
  commands. No `new`, no `test`. Its `about` still reads "Compile Pedagog recipes into
  container build plans".
- **Version:** every crate takes `version.workspace = true`, and the workspace is `0.0.0`
  with `publish = false`. No release, no tag (except `archive/m1-code-server`), no
  `license`/`repository` in any `Cargo.toml`. The repo is public with an AGPL-3.0 `LICENSE`.
- **No draft state.** `assignments_in` lists every assignment of a course to its students,
  with no filter (`crates/store/src/db/assignments.rs:101`). A new upload under an existing
  slug becomes the current build once it validates, and it supersedes a build already in
  progress.
- **The api has no recipes.** Only jobs loads them (`PEDAGOG_RECIPES_DIR`). The api already
  proxies jobs for recipe facts (`/internal/registries`).
- **Unknown keys at the top level are ignored.** `AssignmentYaml` and `Environment` derive
  `Deserialize` without `deny_unknown_fields`, so a typo such as `polcy:` or
  `environment.toolchain:` is dropped silently. Every block under them refuses unknown keys.
- **`docker build` can't build our images.** Base builds install
  `/pedagog/recipes/lib/vend`, and assignment builds read `/pedagog/ingredients`, both
  through `podman build --volume` (xtask `BuildBase`/`Build`). `docker build` has no
  `--volume`.
- **Windows gaps in hammer:** the sign-in file's path uses `XDG_CONFIG_HOME` or `HOME`
  (`account.rs:24`), neither of which Windows sets by default. `upload::is_executable` is
  `false` off Unix, so uploads lose executable bits. Archive paths are already `/`-joined.
- **The web crate depends on core,** so anything added to core ships to the browser unless
  it's behind a feature (the web budget is 1 MB).
- **Framework helpers:** recipes pin `pedagog-pytest` 1, 2 and 3. c-cpp's checker is
  `c-cpp/src/pedagog_c_cpp/options.py` (`NAMES`, `DEFAULT_NAMES`, `LANGUAGES`,
  `SANITIZERS`, `LEAKS`), and `cases.py` checks `tests/io/cases.yaml`. Both are on
  python-pytest #19–#22, not released yet.
- **Helper recipes have no human-readable name.** `ToolchainRecipe` has no `info` or
  `label`, so a menu could show only `pedagog-c-cpp`.
- **Platform params** are typed in the recipe (`ParamDef`: bool, int, str with `regex` or
  `values`, list, map; `info`, `label`, `group`, `runtime`).
- **Recipe store** loads only `*.yaml` (`store.rs:68`), so other files beside a recipe are
  ignored, which leaves room for them.
- **A workspace session** starts with `/usr/local/bin/pedagog-start`, with `--auth none`,
  on `{port}`, in `/home/student/workspace`. Sessions copy the starter files in
  (`crates/k8s/src/sessions.rs`), and runtime params arrive as `PEDAGOG_PARAM_*`.
- **Web routes** for the links: `/courses/:course/assignments/:assignment` and
  `…/builds/:build` (`crates/web/src/main.rs`).
- **Homebrew:** no `hammer` formula or cask (`brew info`, 2026-12-29).

## Rationale

- **Authors write YAML blind today.** Mistakes show at `hammer upload`, or at validation
  minutes later. Some never show: an unknown top-level key, or framework options (#260) on an
  assignment with no solution.
- **Pedagog must not go stale.** Each instance's recipes decide which OSes, toolchains,
  platforms, frameworks and framework options exist. Anything pedagog hard-codes about them
  goes wrong the day recipes change, and differs from one instance to the next.
- **The structure has to follow the code.** A hand-written schema drifts from serde.
  Deriving it from `AssignmentYaml` keeps one definition, and the doc comments become hover
  text.
- **Testing should not need an upload.** Today the only real check is an upload, which
  replaces the current build, and students see a new assignment at once.
- **Installing has to be one line on every OS.**
- **Some checks span files** (`cases.yaml` names inputs under `tests/io/`, `program` names a
  source, `submission.include` should match the solution). A schema can't see other files,
  so phase 2 adds a language server.

## What's structural, and what's discovered

| Thing | Where it comes from | Why not baked in |
| --- | --- | --- |
| Keys, nesting, types, defaults of `assignment.yml` | **Structural:** Rust types (`AssignmentYaml`), via schemars | It *is* the code |
| OSes, toolchains and versions, yanks | Recipes (`os/`, `toolchains/`) | Change with every recipes bump |
| Platforms per OS and their params (`web_preview`, …) | Recipes (`platforms/<os>/<kind>.yaml`, `ParamDef`) | Same |
| Frameworks (`pytest:3`, `c-cpp:1`) | Recipes: every `pedagog-<id>` helper toolchain | Same |
| Each framework's options, and its other files' schemas (`cases.yaml`) | The framework's own `*.schema.json`, named by its helper recipe | The framework owns them |
| Each framework's starting files (`hammer new`) | The framework's own `template/`, named by its helper recipe | Same (Q9) |
| A framework's display name and one-line info | A new optional `info:` on helper recipes | Same |
| Example values in hover text (`gcc:13`) | Filled in by the instance's schema from its own recipes | Otherwise they'd name versions that may not exist |
| The checked-in `assignment.schema.json` and reference page | **Structural only:** generated from Rust types, with a test that they match | Can't be stale: the test fails in the same PR |
| Framework pages in the docs | Generated from the pinned recipes' templates and options schemas, with a staleness test (Q23) | Regenerated on every recipes bump |

- **Audit of the first draft, and what changed:**
  - templates built into hammer → the framework's `template/`, through its recipe (Q9);
  - the general schema on GitHub → kept, because it's structural only; local-recipe authors
    get a generated local file (Q7);
  - the checked-in schema copy → kept (structural only);
  - the menus' "pytest / C/C++" and "workspace / upload" lists → read from recipes;
  - hover examples that named versions → filled per instance;
  - framework pages → generated from recipes (Q23).
- **Still in Rust, because they're structural:**
  - `PlatformKind` (workspace, upload): the platform contract, where code differs per kind;
  - the `pedagog-` helper prefix;
  - `Isolation`;
  - the `x-pedagog-*` keyword vocabulary (phase 2).

## Phase 1

### 1. Creating an assignment: `hammer new`

- **Arrow-key menus plus flags (Q8),** with `inquire` (Q22). Every menu is read from
  recipes, either the server's (`/api/recipes`, when signed in) or `--recipes DIR` /
  `HAMMER_RECIPES`:

  ```text
  $ hammer new
  ? Assignment id  linked-list
  ? Name students see  Linked List
  ? Framework  [type to filter]
  > pytest:3    Python tests with pytest: points, visibility, feedback
    c-cpp:1     C and C++: unit tests and I/O tests
  ? Platform (ubuntu-22)
  > workspace   VS Code in the browser
    upload      students upload files
  ? Toolchain for c-cpp:1
  > gcc:13      (newest that offers c-cpp:1)
    gcc:12
  Created linked-list/  (from c-cpp:1's template)
    assignment.yml
    tests/test_list.py  tests/io/cases.yaml  tests/io/1.in  tests/io/1.out
    starter/list.c      solution/list.c
  Next: cd linked-list && hammer test
  Links: https://pedagog.example.edu/courses/cop3502/upload
  ```

  - **The framework menu** lists every `pedagog-<id>` helper recipe's newest non-yanked
    major, with its `info:`.
  - **The OS question** is asked only when recipes define more than one OS.
  - **The platform menu** lists the chosen OS's platform recipes. Their lines come from the
    platform recipe's `info:` (a new optional field beside the helper's).
  - **The toolchain menu** lists the toolchains that declare the helper as an addon, newest
    first, yanks left out.
- **Flags** for scripts and non-terminals: `--id`, `--name`, `--framework`, `--platform`,
  `--os`, `--toolchain`. Without a terminal (`IsTerminal`), a missing flag is an error that
  lists the discovered choices. It refuses a folder that isn't empty.
- **`assignment.yml` is written from Rust types.** hammer fills an `AssignmentYaml`-shaped
  value with the answers and serializes it, so it can't fall out of step with the schema.
  The first line is the schema line (Q7).
- **The rest comes from the framework's template** (Q9).
  - python-pytest ships `template/` beside each framework's package: tests, starter,
    solution, and for c-cpp `tests/io/cases.yaml` with two cases.
  - Its CI checks that each template's solution passes its tests and that its starter
    doesn't.
  - The recipes bump copies it beside the helper recipe, named by the recipe:

    ```yaml
    # recipes: toolchains/ubuntu-22/pedagog-c-cpp/1.yaml
    info: "C and C++: unit tests and I/O tests"
    template: 1/template/              # what `hammer new` copies
    schemas:
      options: 1/options.schema.json   # testing.framework.options
      files:
        tests/io/cases.yaml: 1/cases.schema.json
    ```

  - `RecipeStore::load` checks that the named files exist and parse. `ToolchainRecipe` has no
    `deny_unknown_fields`, so older pedagogs ignore the new keys.
  - YAML files in the template get their schema line from `schemas.files` when hammer
    copies them.
- **By hand, or from an example:** the docs show the folder layout, a generated minimal
  `assignment.yml`, and `pedagog-org/examples`.
- **Web UI:** the upload page already takes a new assignment as a folder or an archive. No
  in-browser editor is planned.

### 2. YAML autocomplete through JSON Schema

#### Layer 1: the structural schema, generated from Rust

- **The `schemars` 1.x dependency sits behind a `schema` feature in core** (Q2). jobs, xtask
  and hammer turn it on; web doesn't.
- **Derive on the whole `AssignmentYaml` tree.** Serde's attributes are followed:
  `rename`, `default`, `deny_unknown_fields`, tagged enums, `untagged`, and `try_from` (the
  source type's schema).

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

- **Hand-written `impl JsonSchema`** sits beside each hand-written `Deserialize`:
  - **custom `Deserialize`:** `Versioned`, `PlatformKind`, `FrameworkSpec`,
    `ToolchainSelection`, `PackageSpec`, `Limit`, `Text`, `Warnings`, and the `limits.rs`
    macro's types (the macro emits both impls);
  - **`try_from = "serde_yaml::Value"`** (`Strip`, `ByteSize`), which schemars can't follow;
  - **patterns** on `try_from = "String"` types (`Id`, `ArchivePath`, `ToolchainPick`, the
    date types).

  ```rust
  #[cfg(feature = "schema")]
  impl schemars::JsonSchema for ToolchainSelection {
      fn schema_name() -> Cow<'static, str> { "ToolchainSelection".into() }
      fn json_schema(_: &mut SchemaGenerator) -> Schema {
          json_schema!({
              "description": "A toolchain and its version, with addons joined by `+`, \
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

  The descriptions name no versions. Layer 2 adds `examples` from the instance's own recipes.
- **Skipped,** because they're read only in stored uploads: `old_policy` and
  `policy.results`.
- **Hover text:** the doc comments, rewritten for authors where they now speak to
  developers. A technical comment that has to stay gets `#[schemars(description = "…")]`. A
  test refuses any description containing "[`". A transform copies `description` into
  `markdownDescription`.
- **Draft 2020-12 (Q3)** if the spike shows hovers, completion and unknown-key warnings
  working in VS Code, code-server and JetBrains; otherwise draft-07
  (`SchemaSettings::draft07()`).
- **The checked-in copy** (`docs/authoring/schema/assignment.schema.json`) is structural
  only. `cargo xtask schema` writes it and the reference page, and a core test fails with
  "run `cargo xtask schema`" when either differs.

#### Where the schema and serde differ (and the test that pins it)

- **Equal by construction:** keys, nesting, defaults, enums, the string/map forms, and
  `deny_unknown_fields`.
- **Unknown keys at the top level and in `environment:`:** the schema refuses them
  (`additionalProperties: false`). New uploads refuse them too, with did-you-mean, using the
  schema's property list, while stored uploads rebuild as they are (Q1, decided).
- **The schema matches where it can:**
  - `session:`/`snapshot:`/`policy.workspace` only on workspace assignments, as `if kind =
    upload then session: false`;
  - name patterns.
- **Caught only in Rust** (the reference page says "checked at upload"):
  - date order;
  - glob syntax;
  - network rules;
  - everything `resolve` checks;
  - retired keys.
- **`schema_agrees_with_serde`:** a table test in core, with the `jsonschema`
  dev-dependency. About 40 snippets, each marked `Both`, `RustOnly(why)` or
  `SchemaOnly(why)`.
- **Everything validates:**
  - `examples/` (when it's checked out, gated as in #275);
  - `crates/jobs/testdata/`;
  - the pinned recipes' templates (each written out as `hammer new` would);
  - the docs' snippets;
  - the inline fixtures in `intake.rs`.

#### Layer 2: the instance's schema, discovered from its recipes

- **`pedagog_core::recipe::schema::assignment_schema(store: &RecipeStore) -> Value`**
  starts from layer 1 and adds:
  - **`environment.os`:** an `enum` of the OSes;
  - **toolchains:** `anyOf: [{enum: every id:version, yanks left out}, {pattern}]`, so
    completion lists versions and `gcc:13+gdb:14` still validates. `examples` are drawn from
    these;
  - **`environment.platform.params`:** per (OS, kind), `if os = … and kind = … then
    params: {…}`, from the platform recipe's `ParamDef`s (types, `values`, `regex`,
    defaults, `info`, and for runtime params, `label` and `group`);
  - **`testing.framework`:** an `enum` of every helper's `<id>:<major>`, with its `info`;
  - **framework options:** `if framework.id = X then options: <X's options.schema.json>`,
    inlined under `$defs`. A framework with no options schema gets `{type: object}`.
- **Tests:** a fixture store gives the expected enums and conditionals; the real recipes'
  schema validates against its meta-schema; examples validate against it.

#### Framework schemas: written once, by the framework (Q5 and Q6, decided)

- **python-pytest ships them by hand,** each beside the parser it describes:
  `options.schema.json` for pedagog-pytest (takes none) and for c-cpp, plus c-cpp's
  `cases.schema.json`.
- **Kept in step with the parser by a test in python-pytest** that uses Python's
  `jsonschema` (test-only):
  - the names and enums equal the parser's (`NAMES`, `DEFAULT_NAMES`, `LANGUAGES`, …;
    `cases.py`'s key lists);
  - a corpus of option sets and `cases.yaml` files, each marked valid or not, gets the same
    answer from the parser and the schema.
- **Found through the helper recipe's `schemas:`** (Q4, decided). The recipes bump copies
  them from the tagged release, in the same PR that moves the pinned bundle.
- **Read by three things:**
  - editors, through layer 2;
  - #266's upload check: names and `enum`s only, by a small walker in core, with #266's
    friendly messages (Q5). #266's own `options:` syntax is dropped, and #266 is amended;
  - phase 2's language server.
- **Served:** `GET /api/schemas/frameworks/<framework>/<major>/<name>.json`, for example
  `…/c-cpp/1/cases.json`.

#### Serving and editors

- **jobs builds the schemas when it starts** and again on `/internal/recipes/rebuild`. A
  schema that fails its meta-schema check is logged, and the previous one is kept.
- **The api serves them publicly:** `GET /api/schemas/assignment.json` and
  `/api/schemas/frameworks/…`, with no sign-in, an `ETag`, and
  `Cache-Control: public, max-age=3600`.
- **`GET /api/recipes` (course staff, Q10):** jobs packs its recipes folder as a `.tar.gz`,
  leaving out `ingredients/` and `examples/`, with an `ETag`. hammer caches it in
  `~/.cache/pedagog/recipes/<etag>/` (`%LOCALAPPDATA%` on Windows).
- **The schema line (Q7):**
  - signed in: the instance's URL;
  - with local recipes: `hammer schema` writes `.pedagog/assignment.schema.json`, built from
    those recipes by the same `assignment_schema`, and the line points at it relatively;
  - `pedagog-org/examples`: the structural schema at the pedagog repo's `main`.
- **Editors:**
  - VS Code and code-server with `redhat.vscode-yaml`, Neovim, Helix and Zed all use
    yaml-language-server and read the line;
  - JetBrains maps the schema by file pattern, if the spike shows it ignores the line.

### 3. Testing locally

#### `hammer test [DIR]`

```text
$ hammer test
✓ assignment.yml          parsed; resolves against pedagog.example.edu's recipes
✓ base image ubuntu-22    cached (built 2026-12-20)
✓ build                   2m 11s
✓ validation              solution passes 12/12 tests, 40/40 points
```

- **`--code DIR`** runs the tests against another folder, such as `starter/` (it should
  fail) or a sample answer, and shows what a student would see.
- **Recipes:** from `/api/recipes` when signed in, or `--recipes DIR` / `HAMMER_RECIPES`.
  Ingredients come through `hammer vend` into the cache.
- **Engine (Q11, decided):**
  - Podman first. Then Docker, through a BuildKit render mode: `RUN --mount=type=bind,
    from=recipes|ingredients,…` and `--build-context recipes=… --build-context
    ingredients=…`, for Docker Desktop on Windows and macOS. Kaniko keeps today's mode.
  - `--engine`, else `PEDAGOG_ENGINE`, else whichever is on `PATH`, Podman first.
  - A missing or stopped engine gets a friendly error: how to install it, or
    `podman machine start`.
- **Code split (Q12, decided):**
  - **core** holds what the server and local runs share: render (both modes), the upload
    checks (factored out of `hammer upload` and intake), the run's specification (isolation
    flags, the capability list, `--network none` unless `mode: allow`, the results path) and
    `judge`;
  - **`pedagog-validate`** (a new in-workspace crate, local only) holds engine detection and
    calls, selection (`--since`, `--all`, for xtask) and the report;
  - hammer and `cargo xtask validate` both use it.
- **Base image:** built once per OS and engine, then reused. hammer says before the first
  build that it takes about 10–20 min (to be measured).
- **Architecture:** it builds for the laptop's own. The Pis are arm64, so an x86 laptop
  doesn't prove arm64; `--server` does.

#### `hammer test --open [DIR]`: try the workspace as a student (included, Q21)

- **What it does:**
  1. builds the session image (the `session` stage) as above;
  2. copies `starter/` into `.pedagog/try/<id>/`, kept between runs (`--fresh` starts
     over);
  3. runs the image with that folder mounted at `/home/student/workspace`, published on
     `127.0.0.1:<port>` only (`--port`, default a free one);
  4. opens the browser.
- **Runtime params** come from the recipe's defaults and the file's
  `environment.platform.params`, through core's runtime-param resolution, as
  `PEDAGOG_PARAM_*`. `--param web_preview=true` tries another value.
- **Extensions and tools** are those the image installs, as a student gets them.
- **Differences from a real session,** printed when it starts:
  - no daemon, so no submit, snapshots or terminal records;
  - no sign-in, so it's bound to localhost only;
  - no egress rules (`session.network` isn't enforced locally);
  - the laptop's architecture.
- **Stops** on Ctrl-C (the container is removed; the folder stays).
- **Upload assignments** have no workspace; `--open` says so and stops.

#### `hammer test --server [DIR]`: a sandbox course (Q13, decided)

- **There's no draft state today,** so uploading to the real course shows the assignment
  to students, and a re-upload replaces the current build.
- **`hammer test --server`** creates (once) and uses `sandbox-<user>`, with the caller as
  its only instructor. A new `courses.sandbox` column refuses students and keeps it out of
  course counts. It then uploads with `--wait --logs`.
- **Links** are printed, as after every upload (see below). The author can open the
  workspace there and submit as course staff.
- **Who can use it:** global staff and admins, who can create courses today. A course-only
  grader gets a friendly refusal that says to ask an admin.
- A GLOSSARY entry: **Sandbox course**.

#### Links after an upload (new)

- **`hammer upload` (and `test --server`)** prints, right after the upload:

  ```text
  Build:       https://pedagog.example.edu/courses/cop3502/assignments/linked-list/builds/812
  Assignment:  https://pedagog.example.edu/courses/cop3502/assignments/linked-list
  ```

- **With `--wait`,** it prints them again when the build finishes, beside the outcome (the
  build page shows validation).
- **URLs** are built from the sign-in's instance and the web routes above, in one function
  with a test.

### 4. Distributing hammer

- **dist config** in `dist-workspace.toml` (from `dist init`, then trimmed):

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
  pr-run-mode = "plan"
  ```

  - All six targets (Q16): macOS arm64 and x86_64, Linux x86_64 and arm64 (static musl),
    Windows x86_64 and arm64.
  - `[package.metadata.dist] dist = true` on hammer, since every crate is
    `publish = false`.
  - TLS is already `rustls` with `ring`, with no OpenSSL. The spike checks arm64 musl and
    Windows arm64 (`ring` needs clang there); GitHub's arm64 runners are the fallback.
- **A release** (`release.yml`, generated by dist) runs on the tag. It builds the six
  targets, makes a GitHub Release with archives, `.sha256` files and both installers, then
  pushes `Formula/hammer.rb` to the tap.
- **Installs:**
  - `brew install pedagog-org/tap/hammer` on macOS and Linux;
  - `curl --proto '=https' --tlsv1.2 -LsSf https://github.com/pedagog-org/pedagog/releases/download/hammer-v0.1.0/hammer-installer.sh | sh`;
  - `powershell -ExecutionPolicy Bypass -c "irm https://github.com/pedagog-org/pedagog/releases/download/hammer-v0.1.0/hammer-installer.ps1 | iex"`;
  - checksum checks for those who'd rather not pipe to a shell.
- **Tags and versioning (Q15, decided):**
  - hammer has its own semver from `0.1.0`, tagged `hammer-v<semver>`;
  - pre-1.0, a minor version may break, a patch may not;
  - pedagog's own versioning stays deferred.
- **Release steps:** a PR bumps `crates/hammer/Cargo.toml` and `HAMMER_LATEST`. After it
  merges, the tag is pushed on `main`.
- **Tap token (Q17, decided), for the user to create:**
  - the public repo `pedagog-org/homebrew-tap`;
  - a fine-grained token with owner `pedagog-org`, only that repo, and Contents read and
    write;
  - stored as the Actions secret `HOMEBREW_TAP_TOKEN`, with a reminder before it expires.
- **Metadata:** `license = "AGPL-3.0-only"` (Q18: the user confirms with UF's Office of
  Technology Licensing), plus `repository`, `homepage` and `description`.
- **The server reports the expected hammer (Q14, decided):**
  - core has `HAMMER_LATEST` (a hammer test asserts it equals `CARGO_PKG_VERSION`) and
    `HAMMER_MINIMUM`, raised only for breaking api changes;
  - every api response carries `Pedagog-Hammer: latest=0.3.1, minimum=0.3.0`;
  - **below the minimum, hammer refuses** every command that talks to that server, and
    prints the exact upgrade command for how it was installed:
    - a Homebrew prefix: `brew upgrade pedagog-org/tap/hammer`;
    - dist's install receipt: the installer line for this OS;
    - otherwise: the docs' install page;
  - commands that don't talk to the server (`--version`, `help`, `plan`, `test` with
    `--recipes`) still run;
  - when it's only behind the latest, it warns at most once a day.
- **Windows readiness:**
  - the sign-in goes in `%APPDATA%\pedagog\session.json` when `HOME`/`XDG_CONFIG_HOME` are
    unset;
  - `expand_tilde` uses `USERPROFILE`;
  - the docs say that executable bits can't be carried from Windows;
  - CI runs hammer's tests on Windows and macOS when hammer or core changes (Q20).
- **Name:** `hammer` is kept (Q19). The Foreman CLI clash is noted in the docs'
  troubleshooting.

### 5. Docs: `docs/authoring/`

```text
docs/authoring/
  README.md            install → new → write → test → upload; links to examples
  install.md           hammer per OS and architecture; Podman or Docker (Windows: Docker
                       Desktop with WSL 2); editor setup
  new-assignment.md    hammer new; by hand; the web upload page
  assignment-yml.md    GENERATED: every key (structural), and what's checked only at upload
  schema/assignment.schema.json   GENERATED, structural only
  frameworks/<id>.md   GENERATED per framework in the pinned recipes (Q23): its info, its
                       template's files as snippets, its options table (from its options
                       schema), a link to the framework's own README
  testing.md           hammer test, --code, --open, --server; what each proves
  uploading.md         hammer upload, the links, --wait/--regrade/--take-dates; the web page
```

- **Concise:** each page fits on a screen or two, and is mostly commands and snippets.
- **Generated pages** come from `cargo xtask schema` (the structural reference) and
  `cargo xtask authoring-docs` (framework pages, from the pinned recipes). Staleness tests
  fail when either differs, so a recipes bump that changes a framework regenerates its page.
- **Worked examples:** `pedagog-org/examples` (`examples/` once #275 merges).
- **Elsewhere:** ARCHITECTURE (hammer's commands, an "Authoring" section), README (install
  hammer), GLOSSARY (Sandbox course).

## Phase 2: `hammer lsp` and the editor extension

Planned here, built after phase 1 ships. The schema stays: editors without the extension
still get it, and the server reuses it.

### `hammer lsp`

- **What it does:**
  - **Diagnostics** from core's own checks:
    - parse errors, with rustc-style messages and `help:`;
    - the upload checks;
    - `resolve` against the recipes (toolchain, addons, frameworks, packages, yanks);
    - framework options, with #266's walker;
    - the checks only Rust does (date order, globs, network).
  - **Cross-file checks:**
    - `files.*` folders exist;
    - `submission.include`/`required` applied to `solution/`, so "the reference solution
      wouldn't be accepted as a submission" shows before an upload;
    - references a framework declares (below): `cases:` globs match files under
      `tests/io/`, `program` names a source that exists, a `compare:` check names a function
      defined in the tests.
  - **Completions:**
    - the instance schema's enums (toolchains, OSes, params, frameworks, options);
    - file and function names for declared references.
  - **Hovers:**
    - schema descriptions;
    - for a toolchain: its versions, yanks and alternatives;
    - for a runtime param: its label, group and default;
    - for a framework: its `info`.
  - **Quick fixes:**
    - did-you-mean (core's `closest`) for keys, toolchains and option names;
    - replace a yanked version with its alternative;
    - add the schema line.
- **Cross-file references are declared by the framework, not coded in pedagog (Q30).**
  Its schemas carry an `x-pedagog-ref` keyword, and `hammer lsp` interprets it generically:

  ```json
  "cases": { "type": "array", "items": { "type": "string",
    "x-pedagog-ref": { "files": "tests/io/{}.in" } } },
  "program": { "type": "string", "x-pedagog-ref": { "files": "{code}/{}" } },
  "compare": { "type": "string", "x-pedagog-ref": { "python-def": "tests/**/*.py" } }
  ```

  - The vocabulary is small and structural: `files` (a glob with the value substituted;
    `{code}` means the starter and solution folders) and `python-def` (a top-level `def`).
  - python-pytest's schema tests check each annotation against its parser.
  - Deeper framework checks stay with the framework: a later "Check with the framework"
    command runs its checker in the built image (#266's option D).
- **Recipes:** the same sources as hammer (`/api/recipes`, cached; or local), so completions
  match what the server accepts. Without either, only the structural checks run.
- **Spans:** serde_yaml reports positions for parse errors only. Diagnostics on a key need a
  YAML parser with positions (Q27), used only to map a key path to its range; parsing stays
  serde's.
- **Server crate (Q26):**
  - `lsp-server` + `lsp-types` (recommended): synchronous, like hammer; small; maintained
    with rust-analyzer;
  - `tower-lsp`: async on tokio; its upstream has slowed, and a community fork
    (`tower-lsp-server`) carries it on.
- **Alongside yaml-language-server (Q31):** `hammer lsp` answers only for `assignment.yml`
  and files a framework's `schemas.files` names. It gives the recipe-based, cross-file and
  Rust-only diagnostics, and leaves structural completion and hover to the schema. The
  extension depends on `redhat.vscode-yaml`, so nothing is reported twice.

### The extension: `pedagog.pedagog-authoring`, on Open VSX

- **Route:** Rust with wasm-bindgen, like the student extension in
  `crates/vscode` (`2026-12-29-sessions-step-10.md`), with no hand-written JS.
  - It lives in `crates/vscode-authoring` and shares the wasm-bindgen glue module.
  - It starts `hammer lsp` through `vscode-languageclient`, an npm package imported through
    wasm-bindgen and bundled in the VSIX (Q28: a JS dependency for the user to approve).
- **Commands** (command palette and the explorer's context menu on a folder with
  `assignment.yml`):
  - New assignment: `hammer new`, asking through VS Code's quick picks, fed by the same
    discovered lists;
  - Test locally: `hammer test`, as a VS Code task with its output in the terminal;
  - Open the workspace: `hammer test --open`, with the opened page in the Simple Browser or
    the system browser;
  - Upload: `hammer upload --wait --json`, with a notification carrying "Open build page"
    and "Open assignment";
  - Open the build page: the latest build's link;
  - Sign in: `hammer login` in a terminal.
- **A status bar item** shows the signed-in instance and course, and whether hammer is
  behind or below the minimum.
- **hammer isn't bundled.** The extension finds it on `PATH`, offers the install command for
  the OS, and checks its version.
- **Publishing (Q29):** Open VSX, as namespace `pedagog` with an `OVSX_PAT` secret, from CI
  on a tag `vscode-authoring-v<semver>`. VS Code desktop installs from Microsoft's
  Marketplace, so publishing there too (with a publisher and a `VSCE_PAT`) is recommended.
- **code-server:** the same extension from Open VSX.

### Other editors

- **Neovim:** a docs snippet,
  `vim.lsp.config('pedagog', { cmd = { 'hammer', 'lsp' }, filetypes = { 'yaml' },
  root_markers = { 'assignment.yml' } })`, with yaml-language-server for the schema.
- **Helix:** a `languages.toml` snippet.
- **JetBrains:** the schema everywhere, and `hammer lsp` through LSP4IJ (Red Hat's free
  plugin, which also works in Community editions), with a config snippet. No native
  JetBrains plugin (Q32).
- **Zed:** the schema only, until asked.

## Alternatives considered

- **A hand-written assignment schema:** it drifts from serde. Rejected by the user.
- **Templates built into hammer:** they go stale as recipes change (toolchain versions,
  framework majors). Rejected under the discovery principle (Q9).
- **Templates from the examples repo:** it's opt-in and not on authors' machines, and it
  doesn't promise one per framework. Examples stay worked examples.
- **A templates folder in recipes, written by hand:** nothing would check it against the
  framework's parser. The framework ships and tests its own.
- **#266's own `options:` syntax:** a second list beside the framework's. Replaced by the
  framework's schema (Q5).
- **Reimplementing framework checks (like `cases.yaml`'s) in Rust for the language
  server:** they'd go stale. Frameworks declare references instead (Q30).
- **SchemaStore registration:**
  - the file name is too generic;
  - no instance data;
  - could be added later for the structural schema.
- **`.vscode/settings.json` written by `hammer new`:** VS Code only, and lost on copy.
- **The api with its own recipes:** jobs has them, and proxying is the existing pattern.
- **Our own Actions build matrix:** dist generates and maintains the targets, installers and
  formula.
- **`cargo install --git`:** a Rust toolchain and a long compile on every laptop. Kept as a
  fallback line in the docs.
- **crates.io or `cargo-binstall`:** pedagog isn't published.
- **`dialoguer`** (Q22): lighter, but no inline validation messages or type-to-filter.
- **A TypeScript extension:** against the Rust-only rule, and the student extension already
  proved the wasm route.
- **Analysis inside the extension (wasm), with no `hammer lsp`:** other editors would get
  nothing, or a second implementation.
- **Trial builds or draft assignments** in place of a sandbox course: more code paths
  (dispatch, supersede, the assignment row). Answered: sandbox (Q13).
- **`hammer test` through a local kind:** heavy on a laptop. `--server` gives the real
  path.

## Risks

- **The schema and serde drift.** Mitigated by `schema_agrees_with_serde`, the staleness
  test, and fixtures that must validate.
- **A framework's schema, template or references drift from its parser.** Mitigated by
  python-pytest's tests and the recipes bump PR. Upload checks only names and enums.
- **Recipes without the new keys** (`info`, `template`, `schemas`): menus show bare ids,
  `hammer new` has no template for that framework (it says so and writes only
  `assignment.yml`), and the options are unchecked.
- **A stricter schema shows red on files that upload fine.** The agreement table lists each
  case.
- **The BuildKit mode diverges from Kaniko's.** Both render from one plan, and a test
  compares the steps. `--server` and the e2e stay the real check.
- **`--open` isn't a real session:** no daemon, egress rules or sign-in. It binds to
  localhost only, and says what differs.
- **The tap token expires,** and a release stops at its last step. The binaries are
  already published; a new token and a re-run fix it.
- **Refusing below the minimum** blocks an author mid-term if the minimum moves. It's raised
  only for breaking api changes, and the message gives the exact command.
- **Unsigned binaries:** Windows SmartScreen may warn. Signing is left for later.
- **"latest" names an unreleased hammer** if the server deploys before the tag. Tag right
  after merging; it's only a daily warning.
- **Phase 2's npm dependency** (`vscode-languageclient`) and the Marketplace account: a
  supply-chain surface and one more publisher. They're pinned in the lockfile and
  published from CI only.
- **Sandbox courses load the Pis** like any build.

## Rollback

- **Schema (steps 2 and 5):** revert. Editors lose completion. If #266 has landed reading
  `schemas.options`, revert together or keep the walker.
- **The new recipe keys** (`info`, `template`, `schemas`): older pedagogs ignore them, so
  either order deploys safely.
- **The upload refusal of unknown top-level keys:** revert; stored uploads were never
  affected.
- **`hammer new` / `test` / `--open`:** revert. Nothing stored changes.
- **`/api/recipes`:** remove the route; hammer falls back to `--recipes`.
- **Sandbox courses:** the column's down migration; existing sandbox courses become ordinary
  courses, and admins can delete them.
- **dist:** delete `release.yml` and `dist-workspace.toml`. Published releases stay. To
  withdraw one, mark it a pre-release and revert the tap's formula commit. Archive the tap;
  never delete it.
- **Version header and refusal:** revert. hammer ignores a missing header.
- **Phase 2:** unpublish the extension version on Open VSX and the Marketplace (both
  allow it), and revert `hammer lsp`. Nothing else depends on them.

## Steps

### Phase 1

| # | Where (branch) | What | Agent h | After |
| --- | --- | --- | --- | --- |
| 1 | scratch | Spike: schemars 1.x on `AssignmentYaml`; 2020-12 vs draft-07 in VS Code, code-server and JetBrains (hover, completion, unknown keys, `if`/`then`, the relative schema line); podman and docker with `--build-context` + `RUN --mount`; `dist plan` for the six targets; web wasm size with and without the feature; `inquire` on Windows | 2 | — |
| 2 | pedagog `feat/assignment-schema` | core `schema` feature, derives and hand impls, author-facing descriptions and their lint, `cargo xtask schema`, checked-in copy and staleness test, `schema_agrees_with_serde`, fixtures validate; upload refuses unknown top-level/`environment` keys (Q1) | 6 | 1 |
| 3 | python-pytest `feat/options-schema` | `options.schema.json` (pytest, c-cpp), `cases.schema.json`, `template/` per framework; tests: schema vs parser (Python `jsonschema`, test-only), template solution passes and starter doesn't; release assets | 4 | c-cpp parts after #19–#22 |
| 4 | recipes `feat/helper-discovery` | `info`, `template`, `schemas` on pedagog-pytest 1–3 (and pedagog-c-cpp 1 when it lands), `info` on platforms; files copied from the release | 0.75 | 3 |
| 5 | pedagog `feat/instance-schema` | Load and check the new recipe keys; `assignment_schema(store)` with `examples` from recipes; jobs `/internal/schemas/…`; public `/api/schemas/…`; `GET /api/recipes`; `hammer schema` (local file); tests. Amend #266 to read `schemas.options` | 5 | 2, 4 |
| 6 | pedagog `docs/authoring` | Pages; `cargo xtask authoring-docs` (framework pages from recipes) and its staleness test; tested snippets; ARCHITECTURE, README | 5 | 2, 5 |
| 7 | pedagog `feat/hammer-new` | `inquire` menus plus flags, all from recipes; `assignment.yml` from Rust types; template copy with schema lines; tests (non-terminal errors, discovered choices, generated files parse, validate and resolve) | 5 | 5 |
| 8 | pedagog `feat/hammer-test` | core: upload checks, run specification and `judge` shared with jobs; `pedagog-validate` (engine, selection, report); `hammer test` with `--code`, `--engine`, `--recipes` (Podman); `--open` (session stage, starter copy, params, localhost, browser); tests | 9 | 1, 5 (`/api/recipes`) |
| 8b | pedagog `feat/buildkit-render` | Docker through BuildKit build contexts; a render test comparing steps with the volume mode | 2 | 8 |
| 9 | pedagog `feat/hammer-test-server` | `courses.sandbox` (migration, students refused, left out of counts); `hammer test --server`; links after every upload and after `--wait` | 3.5 | 8 |
| 10 | pedagog `feat/hammer-release` | Windows fixes; hammer 0.1.0 and its metadata; `dist init` and `release.yml`; `HAMMER_LATEST`/`MINIMUM`, the header, refusal and daily warning with the exact upgrade command; Windows and macOS CI | 5 | 1 |
| 11 | user, then agent | User: the tap repo, token and secret; push `hammer-v0.1.0`. Agent: check brew, `curl \| sh` and `irm \| iex` on each OS to hand | 1 | 10 |
| 12 | pedagog | `cargo xtask review` on kind: schemas, `/api/recipes`, a sandbox run, `hammer test` and `--open` on two examples; GLOSSARY | 1.5 | 5, 9 |

- **Phase 1: about 50 agent hours** (was 41):
  - +4.75: discovery (recipe keys, templates from frameworks, generated framework pages,
    hover examples, the local schema file);
  - +3: `--open`;
  - +1: Docker as its own step after Podman;
  - +1: links after upload and the version refusal;
  - −1: no c-cpp templates in hammer.
- **Examples plan step 10 shrinks by about 1.5 h,** because step 8 builds the shared parts.
  Whichever starts first builds them.
- **Order:**
  - step 1 first;
  - then three lines: schema (2 → 5 → 6, 7), local testing (8 → 8b, 9; step 8 needs
    `/api/recipes` from 5 unless it's run with `--recipes`) and release (10 → 11);
  - the release line can ship first;
  - the c-cpp halves of steps 3 and 4 wait on python-pytest #19–#23.

### Phase 2

| # | Where (branch) | What | Agent h | After |
| --- | --- | --- | --- | --- |
| 13 | pedagog `feat/hammer-lsp` | `hammer lsp` (Q26): document sync, key-path spans (Q27), diagnostics from core's checks against cached recipes, rustc-style messages; tests with scripted sessions | 7 | phase 1 |
| 14 | python-pytest, then recipes | `x-pedagog-ref` annotations in c-cpp's schemas, with tests against the parser | 1.5 | 13 |
| 15 | pedagog `feat/lsp-cross-file` | `x-pedagog-ref` (`files`, `python-def`); `submission` rules against `solution/`; `files.*` exist; tests | 3.5 | 13, 14 |
| 16 | pedagog `feat/lsp-assist` | Completions, hovers, quick fixes (did-you-mean, yanked version, schema line) | 5 | 13 |
| 17 | pedagog `feat/vscode-authoring` | `crates/vscode-authoring` (wasm-bindgen, shared glue); `vscode-languageclient` (Q28); commands, tasks, notifications with links, status bar; `hammer upload --json`; VSIX build; release CI to Open VSX (and the Marketplace, Q29) | 7 | 13 |
| 18 | pedagog docs | Editor pages: VS Code, code-server, Neovim, Helix, JetBrains (LSP4IJ) | 1.5 | 16, 17 |
| 19 | pedagog | Review on kind and in code-server; a first extension release | 1 | 17 |

- **Phase 2: about 26.5 agent hours.**
- **Total for both phases: about 76.5 agent hours.**

## Decisions (2026-12-31, from the user)

- **Yes, as recommended:** Q1, Q2, Q4, Q15, Q17, Q18 (the user is to confirm the licence with
  UF's Office of Technology Licensing), Q19, Q20.
- **Q3:** 2020-12 if the spike shows hovers and unknown-key warnings working in VS Code,
  code-server and JetBrains; otherwise draft-07.
- **Q5, Q6:** yes, on the discovery principle: each framework's options are written once, in
  its `options.schema.json`, found through its `pedagog-<id>` recipe and read by editors and
  #266's check. A test-only Python `jsonschema` test keeps it in step with the parser.
- **Q7, Q9:** first answered yes; reopened by the discovery principle (below).
- **Q8:** arrow-key menus plus flags; the crate is Q22.
- **Q10:** the endpoint is `/api/recipes`.
- **Q11:** Podman first, then Docker through BuildKit.
- **Q12:** `pedagog-validate` is local-only (engine, selection, report); render, upload checks,
  the run's specification and `judge` live in core.
- **Q13:** a sandbox course per author.
- **Q14:** refuse below the minimum, with the exact upgrade command; warn daily when behind;
  the minimum moves only for breaking api changes.
- **Q16:** all six targets.
- **Q21:** `hammer test --open` is in this plan.
- **New:** links to the build page and the assignment page after an upload, and again when
  `--wait` finishes.
- **New:** plan the language server and extension here, as phase 2; phase 1 ships first.

## Open questions

Each is worded so that "yes" takes the recommendation.

- **Q7 (reopened). The schema line:**
  - signed in, the instance's URL;
  - with local recipes, a `.pedagog/assignment.schema.json` that `hammer schema` generates
    from them;
  - in `pedagog-org/examples`, the structural schema at pedagog's `main` (structural only,
    so nothing in it goes stale; it changes only with a breaking schema change, when examples
    change in step)?
- **Q9 (reopened). Templates come from each framework:** python-pytest ships and tests a
  `template/` per framework, recipes name it with `template:`, and hammer writes
  `assignment.yml` itself from Rust types and the discovered choices? The alternatives are
  the examples repo, or a hand-written templates folder in recipes.
- **Q22. `inquire` for the menus** (a new dependency)? It has type-to-filter selects,
  inline validation messages (which fit the friendly-error rule) and a help line, on
  crossterm, which works on Windows. `dialoguer` is lighter but has neither filtering nor
  inline messages.
- **Q23. Framework pages in the docs are generated** from the pinned recipes (each
  framework's `info`, template files and options table) plus a link to its README, with a
  staleness test, rather than written by hand?
- **Q24. New optional recipe keys:** `info:` on helper and platform recipes (menu and hover
  text), `template:` and `schemas:` on helpers? (Recipe format change; older pedagogs ignore
  them.)
- **Q25. `--open`'s folder** is `.pedagog/try/<id>/` inside the assignment, kept between
  runs and listed in a generated `.gitignore` there, with `--fresh` to start over?

**Phase 2:**

- **Q26. The LSP crate:** `lsp-server` + `lsp-types` (recommended: synchronous like hammer,
  maintained with rust-analyzer), or `tower-lsp` (async; upstream slowed, continued as
  `tower-lsp-server`)? A new dependency either way.
- **Q27. A YAML parser with positions** to put diagnostics on the right key:
  `saphyr-parser` (recommended: the maintained successor of yaml-rust2, event-based with
  positions), or `marked-yaml` (spanned values with serde)? A new dependency; used only to
  find ranges, while parsing stays serde's.
- **Q28. The extension's language client:** the npm `vscode-languageclient`, imported
  through wasm-bindgen and bundled in the VSIX (a JS dependency; no hand-written JS)? The
  alternatives are analysis in wasm inside the extension (a second front end, and nothing
  for other editors), or a TypeScript extension (against the Rust-only rule).
- **Q29. Publish the extension to Open VSX and Microsoft's Marketplace?** Open VSX serves
  code-server and VSCodium; most instructors' desktop VS Code installs from the Marketplace.
  Each needs a publisher account and a token (the user creates them).
- **Q30. Frameworks declare cross-file references** with an `x-pedagog-ref` keyword in their
  own schemas, which `hammer lsp` interprets, rather than pedagog reimplementing their
  checks?
- **Q31. `hammer lsp` handles only what the schema can't** (recipes, cross-file, Rust-only
  checks), and the extension depends on `redhat.vscode-yaml` for the schema, so nothing is
  reported twice? The alternative is `hammer lsp` doing everything and replacing
  yaml-language-server for these files.
- **Q32. JetBrains through LSP4IJ and a docs snippet,** with no native JetBrains plugin?

## New dependencies

- **Approved:**
  - `schemars` 1.x (core, behind `schema`);
  - `jsonschema` (core, dev-dependency only);
  - `dist` (CI tool);
  - Python `jsonschema` (python-pytest, test-only; Q6).
- **Asked here:**
  - `inquire` (Q22);
  - phase 2: `lsp-server` + `lsp-types` (Q26), `saphyr-parser` (Q27), npm
    `vscode-languageclient` (Q28).
- **None otherwise:**
  - Windows paths use environment variables;
  - `pedagog-validate` and `crates/vscode-authoring` are in the workspace;
  - the extension reuses the workspace's `wasm-bindgen`, `js-sys` and `web-sys`.
