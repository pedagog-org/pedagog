# Instructor authoring: `hammer new`, YAML autocomplete, local tests, installing hammer, docs, and a language server

- **Status:** draft, revised with the answers of 2026-12-31 and 2027-01-01 (Decisions), and
  amended on 2027-01-02 to follow map decisions #288 and #294 (Amendments). Nothing here is
  implemented.
- **Two phases:**
  - Phase 1 ships first: `hammer new`, the JSON Schema, `hammer test` (with `--open`),
    `hammer test --server`, releases, `docs/authoring/`, and a thin VS Code extension that
    recognises assignment files and gives them their schemas from memory.
  - Phase 2 comes next: `hammer lsp`, and the extension grows a language client that starts
    it, plus commands.
- **Nothing to configure (the user):** "i should be able to install an extension and it
  recognize the file and autocomplete and stuff should just work." No `$schema` line in
  `assignment.yml`, and no file written to the course for any editor (Q7).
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
    with wasm-bindgen. The authoring extension follows the same route. Whichever is built
    first writes the shared glue module.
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
               types, no schema line) + the           (the framework's options.schema.json,
               framework's template (from its          named by its pedagog-<id> recipe)
               pedagog-<id> recipe)
VS Code / code-server: pedagog.pedagog-authoring (Open VSX + Marketplace), beside redhat.vscode-yaml
  recognises assignment.yml and cases.yaml ─► schemas from memory (pedagog-schema://):
  embedded structural ─► then the instance's (ETag) or `hammer schema` (local recipes); watches files
hammer test ─► podman (then docker) build + run-tests + judge (core)
hammer test --open ─► the workspace on localhost, in the browser
hammer test --server ─► a sandbox course (real build path, no students) + links
hammer upload ─► the course + links to the build page and the assignment page
phase 2: hammer lsp ◄─ the same extension (+ language client, commands), Neovim, Helix, JetBrains (LSP4IJ)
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
- **Recipe store** loads every `*.yaml` under `toolchains/` and the other kinds' folders, at
  any depth (`WalkDir`, `store.rs:64`). Other extensions are ignored. So a template's
  `tests/io/cases.yaml` under a helper's folder would load as a toolchain recipe and fail,
  on every pedagog that still walks at any depth (Q34).
- **Recipe depths are already uniform** (recipes@76d1aa1): `os/<id>.yaml` and
  `registries/<id>.yaml` at depth 1, `platforms/<os>/<kind>.yaml` and
  `packages/<registry>/<x>.yaml` at 2, `toolchains/<os>/<id>/<n>.yaml` at 3.
- **Test fixtures don't follow those depths:** about 45 in-code fixtures in core, hammer
  and jobs write `toolchains/gcc.yaml`, `toolchains/{id}-{version}.yaml`,
  `platforms/workspace.yaml` and the like, at depth 1.
- **Recipe structs allow new keys:** `ToolchainRecipe` and `PlatformRecipe` don't use
  `deny_unknown_fields`, so older pedagogs ignore `info:`, `template:` and `schemas:`.
- **The recipes repo has no CI** (no `.github/`).
- **hammer's sign-in file** (`~/.config/pedagog/session.json`) holds `api`, `email`, `token`
  and the `hammer use` course. A `course.yml` may name an `api:` too (`course.rs`).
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
- **Autocomplete should need no setup:** install the extension, and it works. Nothing to
  add to a course.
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
| The schema embedded in the extension | **Structural only:** the checked-in copy, at the extension's build | Same; the fuller schema replaces it once fetched |
| Which files are assignment files, and which schema each gets | The extension, at run time: a `course.yml` at or above, or an assignment's top-level keys; the instance or the local recipes | Nothing in the course names a schema (Q7) |
| Framework pages in the docs | Generated from the pinned recipes' templates and options schemas, with a staleness test (Q23) | Regenerated on every recipes bump |

- **Audit of the first draft, and what changed:**
  - templates built into hammer → the framework's `template/`, through its recipe (Q9);
  - the schema line (the instance's URL, a generated local file, or the schema at
    pedagog's `main`) → none; the extension recognises the files and serves each its
    schema from memory (Q7);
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
  It has no schema line (Q7): the extension, or the editor's own setting, finds the schema.
- **The rest comes from the framework's template** (Q9, decided).
  - python-pytest ships `template/` beside each framework's package: tests, starter,
    solution, and for c-cpp `tests/io/cases.yaml` with two cases.
  - Its CI checks that each template's solution passes its tests and that its starter
    doesn't.
  - hammer copies the files as they are; it adds nothing to them.
- **Recipe layout (Q24, decided):** a helper's files sit under `versions/<major>/`, beside
  its recipe files, so the helper's folder holds only `1.yaml`, `2.yaml`, … at its root:

  ```text
  toolchains/ubuntu-22/pedagog-c-cpp/
    1.yaml
    versions/1/template/…
    versions/1/options.schema.json
    versions/1/cases.schema.json
  ```

  ```yaml
  # recipes: toolchains/ubuntu-22/pedagog-c-cpp/1.yaml
  info: "C and C++: unit tests and I/O tests"
  template: versions/1/template/              # what `hammer new` copies
  schemas:
    options: versions/1/options.schema.json   # environment.framework.options
    files:
      tests/io/cases.yaml: versions/1/cases.schema.json
  ```

  - `RecipeStore::load` reads recipes only at each folder's fixed depth (Q34, below), so
    `versions/<n>/…` is never read as a recipe. It checks that the named files exist and
    parse.
  - `ToolchainRecipe` and `PlatformRecipe` have no `deny_unknown_fields`, so older pedagogs
    ignore the new keys.
- **Pinning, end to end:**
  - pedagog pins recipes through the submodule;
  - `<n>.yaml` pins its bundle by tag and sha256;
  - `versions/<n>/` is a copy taken from that tag, never read from python-pytest's `main`.
  - So moving a framework from v1 to v2 adds `2.yaml` and `versions/2/`, and keeps v1.
    python-pytest's `main` dropping v1's code changes nothing here. v1 goes only through a
    yank of `1.yaml`.
  - A patch bump of `<n>.yaml` (a new tag) refreshes `versions/<n>/` in the same PR.
- **Recipes load at a fixed depth (Q34, decided).** `RecipeStore::collect_dir`
  (`store.rs:59`) reads `.yaml` only at each folder's depth, through `WalkDir`'s
  `min_depth`/`max_depth`:
  - `os/<id>.yaml`, `registries/<id>.yaml`: depth 1;
  - `platforms/<os>/<kind>.yaml`, `packages/<registry>/<x>.yaml`: depth 2;
  - `toolchains/<os>/<id>/<n>.yaml`: depth 3.
  - Anything deeper isn't a recipe. That's where `versions/<n>/…` lives, with no special
    case and nothing asked of authors.
  - A `.yaml` **shallower** than its folder's depth is a load error, so a misplaced recipe
    isn't silently ignored:

    ```text
    error: toolchains/ubuntu-22/foo.yaml isn't where a toolchain recipe goes
      --> recipes/toolchains/ubuntu-22/foo.yaml
      = note: toolchain recipes sit three folders down, at toolchains/<os>/<id>/<version>.yaml;
              this one is two folders down, so it would never be loaded
      = help: move it to toolchains/ubuntu-22/foo/<version>.yaml
    ```

  - **Tests pin the depths:** a table test in `store.rs`, one row per folder, with a recipe
    at its depth (loads), one shallower (the error above) and one deeper (an invalid
    `versions/1/template/tests/io/cases.yaml`, ignored). The ~45 fixtures at depth 1 move
    to their real depths, so every fixture exercises them too.
  - It deploys before recipes gains any `versions/` folder (Steps, Rollback).
- **Recipes CI checks the copy (Q33, decided):** each `versions/<n>/` must match, by sha256,
  the files in the python-pytest release that `<n>.yaml` pins. python-pytest puts each
  framework's `template/` and schemas in that release's bundle, under `authoring/` (Q35,
  decided), so the check unpacks the bundle the recipe already pins by sha256 and compares
  file by file. It's the recipes repo's first CI workflow.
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
  `validation:`, `scoring:` and `page:` join the known keys when the features behind them ship
  (#294, #297; see Amendments).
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
    defaults, `info`, and for runtime params, `label` and `group`). `platform` also takes a
    string short form, `platform: upload` for `{ kind: upload }`; the map form stays for
    params (#288);
  - **`environment.framework`:** an `enum` of every helper's `<id>:<major>`, with its `info`;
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
  them from the tagged release into `versions/<n>/`, in the same PR that moves the pinned
  bundle, and recipes CI checks the copy (Q33).
- **Read by three things:**
  - editors, through layer 2 and the extension (`cases.yaml` and other `schemas.files`);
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
- **No schema line, and no settings file in the course (Q7, decided).** Nothing in a course
  names a schema. `hammer new` writes none, and no `.vscode/settings.json` or other file is
  written for any editor.
- **`hammer schema`** prints a schema to stdout, built by the same `assignment_schema` from
  the recipes hammer is using (local, or the instance's through `/api/recipes`):
  - `hammer schema` for `assignment.yml`;
  - `hammer schema c-cpp:1 cases` for a framework's file, as named in its `schemas.files`;
  - it writes no file. The extension runs it for local recipes.
- **Editors:**
  - **VS Code and code-server:** the extension (section 3), with `redhat.vscode-yaml`.
  - **Neovim, Helix, Zed:** a one-time setting in the editor's own user config, mapping
    `**/assignment.yml` (and each framework file's pattern) to the instance's URL or the
    structural schema. Documented in `docs/authoring/editors.md`.
  - **JetBrains:** a JSON Schema mapping in the IDE, by file pattern, documented the same
    way. The IDE keeps it per project, in its own `.idea/` (Q38, decided): JetBrains'
    file, usually git-ignored, never one pedagog writes. JetBrains only; VS Code stays
    zero-config through the extension.

### 3. The extension, thin: `pedagog.pedagog-authoring`

- **What phase 1's version does:** recognises assignment files and gives them their
  schemas. No language server (phase 2), no commands.
- **Route:** Rust with wasm-bindgen, like the student extension in `crates/vscode`
  (`2026-12-29-sessions-step-10.md`), with no hand-written JS.
  - It lives in `crates/vscode-authoring` and shares the wasm-bindgen glue module.
  - No npm dependencies in phase 1. Node's built-ins (`fetch`, `child_process`) come
    through wasm-bindgen. `vscode-languageclient` arrives in phase 2.
  - `extensionDependencies: ["redhat.vscode-yaml"]`, so installing it installs Red Hat
    YAML (Q31).
- **Recognition:**
  - an `assignment.yml` with a `course.yml` at or above it, or with an assignment's
    top-level keys (`id` and `environment`, `testing` or `files`);
  - `tests/io/cases.yaml`, and other paths a framework's `schemas.files` names, inside such
    an assignment; the framework comes from its `assignment.yml`'s `environment.framework`.
- **Schemas in memory:**
  - registered with Red Hat YAML's schema-contributor API
    (`registerContributor`), under a `pedagog-schema://` scheme that the extension answers
    from memory;
  - each recognised file gets its own context's URI, such as
    `pedagog-schema://<instance>/assignment.json` or `pedagog-schema://local/c-cpp/1/cases.json`;
  - nothing is written to disk.
- **At startup:**
  - the structural schema is embedded (the checked-in copy, at build time), so it works
    offline and without hammer;
  - then the fuller schema for each context is fetched:
    - signed in, or a `course.yml` naming an `api:`: the instance's public
      `/api/schemas/…`, with an `ETag`;
    - with local recipes (`HAMMER_RECIPES`, Q36, decided): the local hammer, `hammer schema`.
      Local recipes, when set, win over the signed-in instance, in hammer and the
      extension alike;
  - chosen per context, as Q7 intended, but by the extension.
  - It reads only `api` from hammer's sign-in file, never the token: the schemas are
    public.
- **Watches (`FileSystemWatcher`):**
  - new and renamed `assignment.yml` and `cases.yaml` files (and other `schemas.files`);
  - the local recipes folder and `course.yml`: regenerate;
  - hammer's sign-in file: switch schemas on sign-in, sign-out or a change of instance;
  - the instance: re-checked on window focus, with an `ETag` request.
  - If Red Hat YAML doesn't re-validate open files when a contributed schema changes, the
    extension re-registers (spike, step 1).
- **With no instance and no local recipes:** the embedded structural schema only, and a
  one-time note that signing in with `hammer` brings the instance's toolchains and
  frameworks.
- **Publishing (Q29, decided):** from CI on a tag `vscode-authoring-v<semver>`, to both:
  - Open VSX, namespace `pedagog`, with an `OVSX_PAT` secret (code-server and VSCodium);
  - Microsoft's Marketplace, publisher `pedagog`, with a `VSCE_PAT` secret (desktop VS Code).
  - The user creates both publisher accounts and tokens (step 11b).
  - Packaging and publishing use `@vscode/vsce` and `ovsx`, pinned, run in the release CI
    job only (Q37, decided).
- **code-server:** the same extension from Open VSX.

### 4. Testing locally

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
  2. copies `starter/` into `.pedagog/try/<id>/`, kept between runs and listed in a
     generated `.gitignore` there (`--fresh` starts over; Q25, decided);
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

### 5. Distributing hammer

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

### 6. Docs: `docs/authoring/`

```text
docs/authoring/
  README.md            install → new → write → test → upload; links to examples
  install.md           hammer per OS and architecture; Podman or Docker (Windows: Docker
                       Desktop with WSL 2)
  editors.md           VS Code and code-server: install the extension, nothing else;
                       Neovim, Helix, Zed, JetBrains: the one-time setting in the editor
                       (never a file in the course)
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

Planned here, built after phase 1 ships. The schema stays: the extension keeps serving it,
other editors keep their one-time setting, and the server reuses it.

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
    - replace a yanked version with its alternative.
- **Cross-file references are declared by the framework, not coded in pedagog (Q30, decided).**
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
  YAML parser with positions, `saphyr-parser` (Q27, decided), used only to map a key path to
  its range; parsing stays serde's.
- **Server crate:** `lsp-server` + `lsp-types` (Q26, decided): synchronous, like hammer;
  small; maintained with rust-analyzer.
- **Alongside yaml-language-server (Q31, decided):** `hammer lsp` answers only for
  `assignment.yml` and files a framework's `schemas.files` names. It gives the recipe-based,
  cross-file and Rust-only diagnostics, and leaves structural completion and hover to the
  schema, which Red Hat YAML shows. The extension depends on `redhat.vscode-yaml`
  (`extensionDependencies`, since phase 1), so nothing is reported twice.

### The extension grows: a language client and commands

- **It extends phase 1's extension** (section 3), which already recognises the files,
  serves the schemas, and is published to both registries.
- **The language client:** it starts `hammer lsp` through `vscode-languageclient`, an npm
  package imported through wasm-bindgen and bundled in the VSIX (Q28, decided). Its
  document selector is the files phase 1 recognises.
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
- **Publishing:** the same CI and tokens as phase 1, to Open VSX and the Marketplace.

### Other editors

- **Neovim:** a docs snippet in the user's own config,
  `vim.lsp.config('pedagog', { cmd = { 'hammer', 'lsp' }, filetypes = { 'yaml' },
  root_markers = { 'assignment.yml' } })`, beside phase 1's schema setting.
- **Helix:** a snippet for the user's `languages.toml`.
- **JetBrains:** the schema through phase 1's mapping, and `hammer lsp` through LSP4IJ (Red
  Hat's free plugin, which also works in Community editions), with a config snippet. No
  native JetBrains plugin (Q32, decided).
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
- **A `$schema` line in `assignment.yml`** (the instance's URL, a generated
  `.pedagog/assignment.schema.json`, or the structural schema at pedagog's `main`): the
  author would manage a line per file, per instance. Rejected by the user (Q7).
- **`.vscode/settings.json` or any other file written to the course:** VS Code only, lost
  on copy, and configuration the author didn't ask for. Rejected by the user (Q7).
- **The extension writing schemas to its storage and adding them to the user's
  `yaml.schemas` setting:** it edits the user's settings and leaves stale entries behind.
  The contributor API serves them from memory.
- **No extension until phase 2:** authors would need a schema line or a settings file until
  then.
- **Building the full schema inside the extension (core in wasm) for local recipes:** a
  larger extension and a second build of `assignment_schema`. Local recipes already need
  hammer, which has it.
- **A separate release asset for the authoring files** (Q35): one more file to pin; the
  bundle is already pinned by sha256.
- **The store skipping `versions/` folders** (Q34): a special case that any other folder
  of helper files would need too. Fixed depth needs nothing of authors.
- **A VS Code setting `pedagog.recipes`** (Q36): VS Code only, and hammer and the
  extension could disagree. `HAMMER_RECIPES` serves both.
- **An xtask that zips the VSIX and posts to Open VSX's API** (Q37): the Marketplace has no
  documented publish API besides `vsce`.
- **No schema in JetBrains** (Q38): JetBrains authors would get no completion at all.
- **The api with its own recipes:** jobs has them, and proxying is the existing pattern.
- **Our own Actions build matrix:** dist generates and maintains the targets, installers and
  formula.
- **`cargo install --git`:** a Rust toolchain and a long compile on every laptop. Kept as a
  fallback line in the docs.
- **crates.io or `cargo-binstall`:** pedagog isn't published.
- **`dialoguer`** (Q22): lighter, but no inline validation messages or type-to-filter.
- **`tower-lsp`** (Q26): async on tokio; its upstream has slowed, continued as
  `tower-lsp-server`.
- **`marked-yaml`** (Q27): spanned values with serde, but a second parse path.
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
- **Red Hat YAML may not re-validate open files when a contributed schema changes.** The
  spike checks it; if not, the extension re-registers its contributor on each change.
- **`registerContributor` is Red Hat YAML's API, not VS Code's,** and could change. The
  extension checks the export at start and, if it's missing, says so and names the Red Hat
  YAML version it needs.
- **Recognition misfires:** an unrelated `assignment.yml` with no `course.yml` above it is
  recognised only if it has `id` and one of `environment`, `testing` or `files`.
- **The sign-in file holds a token.** The extension reads only `api` from it and never
  sends the token; the schemas it fetches are public.
- **`versions/` folders break older recipe stores:** they walk at any depth, so the
  template's `cases.yaml` would load as a toolchain recipe. Fixed-depth loading (step 2) is
  deployed before any pedagog pins recipes with a `versions/` folder (Q34).
- **A recipe at the wrong depth would be ignored** under fixed-depth loading. One that's
  too shallow is a load error with a `help:` line; one that's too deep looks like a helper's
  files, which is the price of needing no special case.
- **JetBrains' one-time mapping is per project** (`.idea/`, Q38), so a JetBrains author
  repeats it in each course folder. The docs show it; pedagog never writes it.
- **The thin extension ships before the student extension** (#273) may: whichever comes
  first writes the shared glue module, and the other adapts to it.
- **The Marketplace and Open VSX accounts and tokens** (phase 1) and **phase 2's npm
  dependency** (`vscode-languageclient`): a supply-chain surface and two publishers.
  They're pinned in the lockfile and published from CI only. A token that expires stops
  only the publish step.
- **Sandbox courses load the Pis** like any build.

## Rollback

- **Schema (steps 2 and 5):** revert. The extension keeps its embedded structural schema
  (until it's rebuilt); other editors lose completion. If #266 has landed reading
  `schemas.options`, revert together or keep the walker.
- **The new recipe keys** (`info`, `template`, `schemas`): older pedagogs ignore them.
- **`versions/` folders and fixed-depth loading:** older pedagogs read them as recipes
  (Q34), so revert the recipes change (keys and folders, and the submodule pin) before
  reverting fixed-depth loading, never after. The moved test fixtures load either way.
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
- **The thin extension (phase 1):** unpublish the version on Open VSX and the Marketplace
  (both allow it), or publish the previous one under a higher version. Nothing was written
  to any course or to the user's settings, so there's nothing else to undo. Other editors'
  settings keep working.
- **Phase 2:** publish the phase 1 extension again under a higher version, and revert
  `hammer lsp`. Nothing else depends on them.

## Steps

### Phase 1

| # | Where (branch) | What | Agent h | After |
| --- | --- | --- | --- | --- |
| 1 | scratch | Spike: schemars 1.x on `AssignmentYaml`; 2020-12 vs draft-07 in VS Code, code-server and JetBrains (hover, completion, unknown keys, `if`/`then`); Red Hat YAML's `registerContributor` with a `pedagog-schema://` scheme (does it re-validate open files when the schema changes? if not, re-register), and a watcher on the sign-in file outside the workspace; JetBrains' per-project schema mapping, for the docs (Q38); podman and docker with `--build-context` + `RUN --mount`; `dist plan` for the six targets; web wasm size with and without the feature; `inquire` on Windows | 2.5 | — |
| 2 | pedagog `feat/assignment-schema` | core `schema` feature, derives and hand impls, author-facing descriptions and their lint, `cargo xtask schema`, checked-in copy and staleness test, `schema_agrees_with_serde`, fixtures validate; upload refuses unknown top-level/`environment` keys (Q1); recipes load at each folder's fixed depth, with a friendly error for a shallower `.yaml`, a depth table test, and the ~45 depth-1 fixtures in core, hammer and jobs moved to real depths (Q34) | 7 | 1 |
| 3 | python-pytest `feat/options-schema` | `options.schema.json` (pytest, c-cpp), `cases.schema.json`, `template/` per framework; tests: schema vs parser (Python `jsonschema`, test-only), template solution passes and starter doesn't; each framework's `template/` and schemas in the release bundle under `authoring/` (Q35) | 4.25 | c-cpp parts after #19–#22 |
| 4 | recipes `feat/helper-discovery` | `info`, `template`, `schemas` on pedagog-pytest 1–3 (and pedagog-c-cpp 1 when it lands), `info` on platforms; `versions/<n>/` copied from the pinned release; the repo's first CI workflow: each `versions/<n>/` matches its pinned bundle by sha256 (Q33) | 1.75 | 2 (fixed depth, deployed), 3 |
| 5 | pedagog `feat/instance-schema` | Load and check the new recipe keys; `assignment_schema(store)` with `examples` from recipes; jobs `/internal/schemas/…`; public `/api/schemas/…`; `GET /api/recipes`; `hammer schema` (stdout: `assignment.yml` and framework files); tests. Amend #266 to read `schemas.options` | 5 | 2, 4 |
| 5b | pedagog `feat/vscode-authoring` | The thin extension: `crates/vscode-authoring` (wasm-bindgen, shared glue, no npm dependencies); recognition; `registerContributor` with `pedagog-schema://` from memory; embedded structural schema; the instance's schemas with `ETag`, or `hammer schema` for local recipes; watchers (files, recipes, `course.yml`, the sign-in file, focus re-check); `extensionDependencies` on Red Hat YAML; VSIX build; release CI to Open VSX and the Marketplace (Q29); tests | 5 | 2, 5 |
| 6 | pedagog `docs/authoring` | Pages, including `editors.md` (the extension; one-time settings for Neovim, Helix, Zed, JetBrains); `cargo xtask authoring-docs` (framework pages from recipes) and its staleness test; tested snippets; ARCHITECTURE, README | 5.5 | 2, 5 |
| 7 | pedagog `feat/hammer-new` | `inquire` menus plus flags, all from recipes; `assignment.yml` from Rust types, with no schema line; template copy; tests (non-terminal errors, discovered choices, generated files parse, validate and resolve) | 4.75 | 5 |
| 8 | pedagog `feat/hammer-test` | core: upload checks, run specification and `judge` shared with jobs; `pedagog-validate` (engine, selection, report); `hammer test` with `--code`, `--engine`, `--recipes` (Podman); `--open` (session stage, starter copy, params, localhost, browser); tests | 9 | 1, 5 (`/api/recipes`) |
| 8b | pedagog `feat/buildkit-render` | Docker through BuildKit build contexts; a render test comparing steps with the volume mode | 2 | 8 |
| 9 | pedagog `feat/hammer-test-server` | `courses.sandbox` (migration, students refused, left out of counts); `hammer test --server`; links after every upload and after `--wait` | 3.5 | 8 |
| 10 | pedagog `feat/hammer-release` | Windows fixes; hammer 0.1.0 and its metadata; `dist init` and `release.yml`; `HAMMER_LATEST`/`MINIMUM`, the header, refusal and daily warning with the exact upgrade command; Windows and macOS CI | 5 | 1 |
| 11 | user, then agent | User: the tap repo, token and secret; push `hammer-v0.1.0`. Agent: check brew, `curl \| sh` and `irm \| iex` on each OS to hand | 1 | 10 |
| 11b | user, then agent | User: the Open VSX namespace `pedagog` and an `OVSX_PAT`; the Marketplace publisher `pedagog` and a `VSCE_PAT` (both as Actions secrets, with expiry reminders). Agent: push `vscode-authoring-v0.1.0`; install from each registry in VS Code and code-server; check offline, signed in, and with local recipes | 1 | 5b |
| 12 | pedagog | `cargo xtask review` on kind: schemas, `/api/recipes`, the extension in code-server (recognition, schemas, a sign-in switch), a sandbox run, `hammer test` and `--open` on two examples; GLOSSARY | 2 | 5, 5b, 9 |

- **Phase 1: about 59 agent hours** (59.25; was 50, and 41 before that):
  - +5: the thin extension (step 5b);
  - +1: publishing it, with the user's accounts and tokens (step 11b);
  - +1: `versions/<n>/` and the recipes repo's first CI check (Q33);
  - +0.5 each: the contributor-API spike, `editors.md`, the extension in review;
  - +1: fixed-depth recipe loading, its error and test, and moving the fixtures (Q34);
  - +0.25: the authoring files in python-pytest's bundle;
  - −0.25: no schema lines in `hammer new`.
- **Before that (50 over 41):** discovery +4.75, `--open` +3, Docker as its own step +1,
  links and the version refusal +1, no c-cpp templates in hammer −1.
- **Examples plan step 10 shrinks by about 1.5 h,** because step 8 builds the shared parts.
  Whichever starts first builds them.
- **Order:**
  - step 1 first;
  - then three lines: schema (2 → 5 → 5b → 11b, and 5 → 6, 7), local testing (8 → 8b, 9;
    step 8 needs `/api/recipes` from 5 unless it's run with `--recipes`) and release
    (10 → 11);
  - step 4 merges only after step 2's fixed-depth loading is deployed (Q34);
  - the release line can ship first;
  - the c-cpp halves of steps 3 and 4 wait on python-pytest #19–#23.

### Phase 2

| # | Where (branch) | What | Agent h | After |
| --- | --- | --- | --- | --- |
| 13 | pedagog `feat/hammer-lsp` | `hammer lsp` (`lsp-server` + `lsp-types`, Q26): document sync, key-path spans (`saphyr-parser`, Q27), diagnostics from core's checks against cached recipes, rustc-style messages; tests with scripted sessions | 7 | phase 1 |
| 14 | python-pytest, then recipes | `x-pedagog-ref` annotations in c-cpp's schemas, with tests against the parser | 1.5 | 13 |
| 15 | pedagog `feat/lsp-cross-file` | `x-pedagog-ref` (`files`, `python-def`); `submission` rules against `solution/`; `files.*` exist; tests | 3.5 | 13, 14 |
| 16 | pedagog `feat/lsp-assist` | Completions, hovers, quick fixes (did-you-mean, yanked version) | 4.75 | 13 |
| 17 | pedagog `feat/vscode-authoring-lsp` | Extend step 5b's extension: `vscode-languageclient` (Q28) starting `hammer lsp` for the files it recognises; commands, tasks, notifications with links, status bar; `hammer upload --json`; tests. The crate, VSIX build and release CI are step 5b's | 4.5 | 5b, 13 |
| 18 | pedagog docs | `editors.md` gains `hammer lsp`: the extension's commands, Neovim, Helix, JetBrains (LSP4IJ) | 1.25 | 16, 17 |
| 19 | pedagog | Review on kind and in code-server; the extension's phase 2 release | 1 | 17 |

- **Phase 2: about 23.5 agent hours** (was 26.5): the extension's crate, VSIX build and
  publishing moved to phase 1 (−2.5), the schema-line quick fix is gone (−0.25), and
  editor pages start in phase 1 (−0.25).
- **Total for both phases: about 83 agent hours** (82.75; was 76.5).

## Decisions (2026-12-31, from the user)

- **Yes, as recommended:** Q1, Q2, Q4, Q15, Q17, Q18 (the user is to confirm the licence with
  UF's Office of Technology Licensing), Q19, Q20.
- **Q3:** 2020-12 if the spike shows hovers and unknown-key warnings working in VS Code,
  code-server and JetBrains; otherwise draft-07.
- **Q5, Q6:** yes, on the discovery principle: each framework's options are written once, in
  its `options.schema.json`, found through its `pedagog-<id>` recipe and read by editors and
  #266's check. A test-only Python `jsonschema` test keeps it in step with the parser.
- **Q7, Q9:** first answered yes; reopened by the discovery principle, and answered on
  2027-01-01 (below).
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

## Decisions (2027-01-01, from the user)

- **Q7 (revised): no `$schema` line and no config files.** In the user's words: "i should be
  able to install an extension and it recognize the file and autocomplete and stuff should
  just work."
  - `hammer new` writes no schema line, and nothing is written to the course for any editor
    (no `.vscode/settings.json`).
  - VS Code and code-server: the extension recognises the files and serves their schemas
    from memory, chosen per context (the instance, or local recipes).
  - Other editors (JetBrains, Neovim, Helix, Zed): a one-time setting in the editor itself,
    documented in `docs/authoring/editors.md`; never a file in the course.
- **New: a thin extension in phase 1** (section 3, step 5b): it only recognises files and
  provides schemas; the language server waits for phase 2.
  - Recognition: an `assignment.yml` with a `course.yml` at or above it, or with an
    assignment's top-level keys; `tests/io/cases.yaml` and other `schemas.files` paths
    inside such an assignment.
  - Schemas in memory: Red Hat YAML's `registerContributor`, under a `pedagog-schema://`
    scheme the extension answers; nothing written to disk.
  - At startup: the embedded structural schema, then the fuller one, from the instance's
    endpoint (with an `ETag`) or from the local hammer (`hammer schema`).
  - Watches: new and renamed assignment and framework files; the recipes folder and
    `course.yml`; hammer's sign-in file; the instance, re-checked on window focus.
  - Whether Red Hat YAML re-validates open files when a contributed schema changes is a
    spike item (step 1); if not, the extension re-registers.
  - Rust through wasm-bindgen, with no npm dependencies in phase 1.
  - Phase 1 also publishes it to Open VSX and the Marketplace (step 11b); phase 2's step 17
    extends it.
- **Q9:** templates come from each framework. python-pytest ships and tests a `template/` per
  framework, the recipe names it with `template:`, and hammer writes `assignment.yml` from
  Rust types.
- **Q22:** `inquire`.
- **Q23:** framework pages are generated from the pinned recipes, with a staleness test.
- **Q24:** all three optional recipe keys: `info:` (helper and platform recipes),
  `template:` and `schemas:` (helpers).
  - A helper's files live under `versions/<major>/` beside its recipe files, so the
    helper's folder holds only `1.yaml`, `2.yaml`, … at its root.
  - Pinning: pedagog pins recipes through the submodule; `<n>.yaml` pins its bundle by tag
    and sha256; `versions/<n>/` is a copy taken from that tag, never read from
    python-pytest's `main`. Moving v1 to v2 adds `2.yaml` and `versions/2/` and keeps v1;
    v1 goes only through a yank of `1.yaml`.
  - `ToolchainRecipe` and `PlatformRecipe` don't use `deny_unknown_fields`, so older
    pedagogs ignore the keys (checked by the user).
- **Q25:** `.pedagog/try/<id>/`, kept between runs, with a generated `.gitignore` and
  `--fresh`.
- **Q26:** `lsp-server` + `lsp-types`.
- **Q27:** `saphyr-parser`.
- **Q28:** npm `vscode-languageclient` through wasm-bindgen, bundled in the VSIX.
- **Q29:** publish to both Open VSX and Microsoft's Marketplace. The user creates both
  publisher accounts and tokens.
- **Q30:** `x-pedagog-ref` in framework schemas.
- **Q31:** `hammer lsp` handles only what the schema can't. Red Hat YAML
  (`redhat.vscode-yaml`, an `extensionDependencies` entry) does schema completion and
  hovers.
- **Q32:** JetBrains through LSP4IJ, plus a docs snippet.
- **Q33 (new):** recipes CI checks that each `versions/<n>/` matches the files in the
  python-pytest tagged release that `<n>.yaml` pins, by comparing hashes.
- **Q34 (new):** recipes load at each folder's fixed depth, not through a `versions/` skip.
  The user: "i feel that fixed depth is the solution that is most resilient and requires
  nothing of authors." A `.yaml` shallower than its folder's depth is a friendly load
  error; deeper files aren't recipes. It deploys before recipes gains `versions/`.
- **Q35 (new):** the authoring files go inside the pinned release bundle, under
  `authoring/`.
- **Q36 (new):** local recipes come from `HAMMER_RECIPES`, and win over the signed-in
  instance in both hammer and the extension.
- **Q37 (new):** `@vscode/vsce` and `ovsx`, pinned, in the release CI job only.
- **Q38 (new):** JetBrains uses the IDE's own per-project mapping in `.idea/`, and the docs
  show the one-time setup. JetBrains only; VS Code stays zero-config through the
  extension.

## Amendments (2027-01-02, from map #286)

These follow map decisions #288 and #294; nothing else changed.

- **`framework` moves under `environment` (#288).** Schema paths and the framework-options
  conditional are `environment.framework`; `options.schema.json` maps to
  `environment.framework.options`. `testing:` stays, holding only `isolation` and
  `cross_check`. `testing.framework` gets no alias (#294 Q5).
- **`platform` accepts a string short form (#288):** `platform: upload` for `{ kind: upload }`.
- **`validation:`, `scoring:` and `page:` become known top-level keys (#294, #297) only when
  the features behind them ship:** the validation-samples, manual-grading and panels steps
  that add each key add it to the known list (panels step 3 adds `page:`; clarified
  2027-01-02, asked after #307). Step 2 doesn't list them. This
  plan's step 2 owns refusing unknown keys; the validation-samples plan's `fix/unknown-blocks`
  step is dropped as a duplicate.
- **Recognising `assignment.yml` by its top-level keys still works:** `id` and one of
  `environment`, `testing` or `files`.

## Open questions

- None. Q1–Q38 are decided.

## New dependencies

- **Approved:**
  - `schemars` 1.x (core, behind `schema`);
  - `jsonschema` (core, dev-dependency only);
  - `dist` (CI tool);
  - Python `jsonschema` (python-pytest, test-only; Q6);
  - `inquire` (hammer; Q22);
  - phase 2: `lsp-server` + `lsp-types` (hammer; Q26), `saphyr-parser` (hammer; Q27), npm
    `vscode-languageclient` (the extension, bundled in the VSIX; Q28);
  - npm `@vscode/vsce` and `ovsx`: CI-only, pinned, in the extension's release job; never
    bundled or needed locally (Q37).
- **Asked here:** none.
- **None otherwise:**
  - Windows paths use environment variables;
  - `pedagog-validate` and `crates/vscode-authoring` are in the workspace;
  - the extension reuses the workspace's `wasm-bindgen`, `js-sys` and `web-sys`, and
    Node's built-ins; phase 1's extension has no npm dependencies;
  - Red Hat YAML is an `extensionDependencies` entry, installed by the editor, not bundled;
  - recipes CI's hash check uses `gh`, `tar` and `sha256sum` on the runner.
