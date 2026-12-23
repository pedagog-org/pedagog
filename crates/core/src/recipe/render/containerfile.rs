use std::fmt::Write;

use super::{
    AssignmentFiles, BuildPhase, BuildPlan, FRAMEWORK_OPTIONS, FromSource, GRADER_USER, ImageSpec,
    Layer, LayerSource, Render, RenderOptions, ResolvedStep, Runtime, SESSION_ARG, SESSION_STAGE,
    SOLUTION_DIR, STARTER_DIR, TESTS_DIR,
};
use crate::recipe::assignment::Testing;

pub struct Containerfile(String);

// Display gives the `ToString` impl the `Render` trait requires, for free.
impl std::fmt::Display for Containerfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Render for Containerfile {
    // Phase order (Full build). Each phase is one or more RUN layers, in order:
    //   1. os           — base OS package-manager init (only when FROM upstream)
    //   2. platform     — platform build steps (e.g. install code-server)
    //   3. toolchain    — each requested toolchain, in listed order
    //   4. assignment   — the assignment's own build steps
    //   5. os_cleanup   — OS build cleanup
    //   6. framework options — `/pedagog/framework.yaml` (`{}` without options), with testing
    //   7. files        — archive starter/tests/solution; last, so editing tests
    //                     only rebuilds this layer
    // Then runtime metadata: EXPOSE ports, then USER + ENTRYPOINT (see render_runtime).
    //
    // A workspace splits in two stages: `session` (everything but the tests and
    // solution, so the runtime comes before them) and `grading`, built on it.
    fn render(spec: &ImageSpec, opts: &RenderOptions) -> Self {
        let mut to = String::new();
        match spec {
            ImageSpec::Base { upstream, os, .. } => {
                render_from(&mut to, upstream);
                render_phase(&mut to, BuildPhase::Base, &[os]);
            }
            ImageSpec::Full {
                upstream,
                base_image,
                plan,
                runtime,
                ports,
                files,
                session,
                testing,
                ..
            } => {
                let from = opts.full_from(upstream, base_image);
                if session.is_some() {
                    let _ = writeln!(to, "ARG {SESSION_ARG}={SESSION_STAGE}");
                    render_from(&mut to, &format!("{from} AS {SESSION_STAGE}"));
                } else {
                    render_from(&mut to, &from);
                }
                render_phases(&mut to, plan, opts.from);
                render_framework_options(&mut to, testing.as_ref());
                if session.is_some() {
                    render_files(
                        &mut to,
                        &AssignmentFiles {
                            starter: files.starter.clone(),
                            ..Default::default()
                        },
                        BuildPhase::AssignmentFiles,
                    );
                } else {
                    render_files(&mut to, files, BuildPhase::AssignmentFiles);
                }

                for port in ports {
                    let _ = writeln!(to, "EXPOSE {port}");
                }
                render_runtime(&mut to, runtime);
                if session.is_some() {
                    render_grading(&mut to, files, runtime);
                }
            }
        }
        Containerfile(to)
    }
}

fn render_phases(to: &mut String, plan: &BuildPlan, from: FromSource) {
    // The os layer is inline only when building standalone; under PrebuiltBase
    // it already lives in the base image.
    if matches!(from, FromSource::Standalone) {
        render_phase(to, BuildPhase::Base, &[&plan.os]);
    }
    render_phase(to, BuildPhase::Platform, &[&plan.platform]);
    render_phase(
        to,
        BuildPhase::Toolchain,
        &plan.toolchain.iter().collect::<Vec<_>>(),
    );
    render_phase(to, BuildPhase::Assignment, &[&plan.assignment]);
    render_phase(to, BuildPhase::OsCleanup, &[&plan.os_cleanup]);
}

/// Writes the framework's options, unread, where its `run-tests` finds them:
/// `{}` when the assignment sets none, so authors always find the file. In the
/// session stage on a workspace, so the grading image has them too.
fn render_framework_options(to: &mut String, testing: Option<&Testing>) {
    let Some(testing) = testing else {
        return;
    };
    let yaml = testing.options.as_deref().unwrap_or("{}\n");
    let _ = writeln!(
        to,
        "\n# ===== PHASE: {} =====",
        BuildPhase::FrameworkOptions
    );
    for line in yaml.lines() {
        let _ = writeln!(to, "#   {line}");
    }
    render_run(
        to,
        &format!(
            "mkdir -p /pedagog && echo '{}' | base64 -d > {FRAMEWORK_OPTIONS} && chmod 0644 {FRAMEWORK_OPTIONS}",
            base64(yaml.as_bytes())
        ),
    );
}

/// COPY the archive's directories from the build context. Tests and solution go
/// to grader-owned 0700 dirs (no one else can traverse them); starter is
/// root-owned and read-only.
fn render_files(to: &mut String, files: &AssignmentFiles, phase: BuildPhase) {
    if files.is_empty() {
        return;
    }
    let _ = writeln!(to, "\n# ===== PHASE: {phase} =====");
    let mut fixups = Vec::new();
    if let Some(src) = &files.starter {
        let _ = writeln!(to, "COPY {src}/ {STARTER_DIR}/");
        fixups.push(format!("chmod -R go-w {STARTER_DIR}"));
    }
    let mut private = Vec::new();
    for (src, dest) in [(&files.tests, TESTS_DIR), (&files.solution, SOLUTION_DIR)] {
        if let Some(src) = src {
            let _ = writeln!(
                to,
                "COPY --chown={GRADER_USER}:{GRADER_USER} {src}/ {dest}/"
            );
            private.push(dest);
        }
    }
    if !private.is_empty() {
        fixups.push(format!("chmod 0700 {}", private.join(" ")));
    }
    render_run(to, &fixups.join(" && "));
}

/// The grading stage: the session image plus the tests and solution. Their
/// `chmod` needs root; the entrypoint carries over from the session stage.
fn render_grading(to: &mut String, files: &AssignmentFiles, runtime: &Runtime) {
    let _ = writeln!(to, "\nFROM ${{{SESSION_ARG}}} AS grading");
    let grading = AssignmentFiles {
        starter: None,
        ..files.clone()
    };
    if grading.is_empty() {
        return;
    }
    let _ = writeln!(to, "USER root");
    render_files(to, &grading, BuildPhase::GradingFiles);
    let _ = writeln!(to, "USER {}", runtime.user);
}

fn render_phase(to: &mut String, phase: BuildPhase, layers: &[&Layer]) {
    if layers.iter().all(|l| l.steps.is_empty()) {
        return;
    }
    let _ = writeln!(to, "\n# ===== PHASE: {phase} =====");
    for layer in layers {
        render_layer(to, layer);
    }
}

fn render_layer(to: &mut String, layer: &Layer) {
    if layer.steps.is_empty() {
        return;
    }
    let _ = writeln!(to, "\n# ----- {} -----", layer.source.label());
    // The `vend` helper resolves ingredient paths from these per-layer vars.
    let (ptype, pid) = layer_env(&layer.source);
    let _ = writeln!(to, "ENV PEDAGOG_TYPE={ptype}");
    let _ = writeln!(to, "ENV PEDAGOG_ID={pid}");
    // What its steps can `vend`, pinned: a new file changes this line, so the
    // image's hash and the build cache's key for every step after it.
    if !layer.ingredients.is_empty() {
        let _ = writeln!(
            to,
            "ENV PEDAGOG_INGREDIENTS=\"{}\"",
            layer
                .ingredients
                .iter()
                .map(|p| format!("{}=sha256:{}", p.output, p.sha256))
                .collect::<Vec<_>>()
                .join(" ")
        );
        // `vend` looks in this target's folder first.
        if let Some(t) = layer.ingredients.iter().find_map(|p| p.target) {
            let _ = writeln!(to, "ENV PEDAGOG_TARGET={t}");
        }
    }
    for step in &layer.steps {
        render_step(to, step);
    }
}

fn render_step(to: &mut String, step: &ResolvedStep) {
    if let Some(name) = &step.name {
        let _ = writeln!(to, "# {name}");
    }
    for cmd in &step.commands {
        render_run(to, &cmd.0);
    }
}

/// Where a multi-line step's script is written inside the build.
const STEP_SCRIPT: &str = "/tmp/pedagog-step.sh";

fn render_run(to: &mut String, cmd: &str) {
    // Multi-line commands run as one script with `sh -e`. Kaniko doesn't support
    // heredoc RUNs (it silently runs nothing), so the script travels base64-encoded
    // and is shown above the RUN as comments.
    if cmd.contains('\n') {
        for line in cmd.lines() {
            let _ = writeln!(to, "#   {line}");
        }
        let script = format!("{}\n", cmd.trim_end_matches('\n'));
        let _ = writeln!(
            to,
            "RUN echo '{}' | base64 -d > {STEP_SCRIPT} && sh -e {STEP_SCRIPT}; s=$?; rm -f {STEP_SCRIPT}; exit $s",
            base64(script.as_bytes())
        );
    } else {
        let _ = writeln!(to, "RUN {cmd}");
    }
}

/// Standard base64 with padding (RFC 4648), as `base64 -d` reads it.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 0x3f) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn render_from(to: &mut String, from: &str) {
    let _ = writeln!(to, "FROM {from}");
}

fn render_runtime(to: &mut String, rt: &Runtime) {
    let _ = writeln!(to);
    let _ = writeln!(to, "USER {}", rt.user);
    // Platforms without a session have no entrypoint; grading names its command.
    if !rt.entrypoint.is_empty() {
        let _ = writeln!(to, "ENTRYPOINT {}", exec_array(&rt.entrypoint));
    }
}

fn exec_array(words: &[String]) -> String {
    serde_json::to_string(words).unwrap_or_default()
}

/// (PEDAGOG_TYPE, PEDAGOG_ID) for a layer — the `vend` helper joins these into
/// the ingredient path `/pedagog/ingredients/<type>/<id>/<file>`, matching how
/// `hammer vend` lays ingredients out on disk.
pub(crate) fn layer_env(source: &LayerSource) -> (String, String) {
    match source {
        LayerSource::Os(id) => ("os".to_owned(), id.to_string()),
        LayerSource::Platform(kind) => ("platform".to_owned(), kind.to_string()),
        LayerSource::Toolchain { tc, .. } => {
            ("toolchain".to_owned(), format!("{}/{}", tc.id, tc.version))
        }
        LayerSource::Assignment(id) => ("assignment".to_owned(), id.to_string()),
        LayerSource::OsCleanup(id) => ("os".to_owned(), id.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipe::network::NetworkSpec;
    use crate::recipe::platform::PlatformKind;
    use crate::recipe::primitives::{Command, Id};

    fn id(s: &str) -> Id {
        Id::try_from(s.to_owned()).unwrap()
    }

    fn step(name: &str, cmds: &[&str]) -> ResolvedStep {
        ResolvedStep {
            name: Some(name.to_owned()),
            commands: cmds.iter().map(|c| Command((*c).to_owned())).collect(),
        }
    }

    fn os_layer() -> Layer {
        Layer {
            source: LayerSource::Os(id("ubuntu-22")),
            steps: vec![step("init", &["apt-get update"])],
            ingredients: Vec::new(),
        }
    }

    fn full_plan() -> BuildPlan {
        BuildPlan {
            os: os_layer(),
            platform: Layer {
                source: LayerSource::Platform(PlatformKind::Workspace),
                steps: vec![step("code-server", &["install cs"])],
                ingredients: Vec::new(),
            },
            toolchain: vec![],
            assignment: Layer {
                source: LayerSource::Assignment(id("hw1")),
                steps: vec![],
                ingredients: Vec::new(),
            },
            os_cleanup: Layer {
                source: LayerSource::OsCleanup(id("ubuntu-22")),
                steps: vec![],
                ingredients: Vec::new(),
            },
        }
    }

    fn full_spec(entrypoint: &[&str], ports: Vec<u16>, network: NetworkSpec) -> ImageSpec {
        ImageSpec::Full {
            upstream: "ubuntu:22.04".to_owned(),
            base_image: "pedagog/ubuntu:22".to_owned(),
            plan: full_plan(),
            runtime: Runtime {
                user: "student".to_owned(),
                entrypoint: entrypoint.iter().map(|s| (*s).to_owned()).collect(),
                params: Vec::new(),
            },
            ports,
            network,
            testing: None,
            files: AssignmentFiles::default(),
            session: None,
        }
    }

    fn opts(registry: Option<&str>, from: FromSource) -> RenderOptions {
        RenderOptions {
            registry: registry.map(|r| r.to_owned()),
            from,
        }
    }

    #[test]
    fn base_renders_from_upstream_without_runtime() {
        let spec = ImageSpec::Base {
            upstream: "ubuntu:22.04".to_owned(),
            image: "pedagog/ubuntu:22".to_owned(),
            os: os_layer(),
        };
        let out = Containerfile::render(&spec, &opts(None, FromSource::Standalone)).to_string();
        assert!(out.starts_with("FROM ubuntu:22.04\n"), "{out}");
        assert!(out.contains("RUN apt-get update"));
        assert!(!out.contains("ENTRYPOINT"));
        assert!(!out.contains("USER"));
    }

    #[test]
    fn full_standalone_has_user_and_exec_entrypoint() {
        let spec = full_spec(
            &[
                "code-server",
                "--bind",
                "0.0.0.0:8080",
                "/home/student/my work",
            ],
            vec![8080],
            NetworkSpec::Allow,
        );
        let out = Containerfile::render(&spec, &opts(None, FromSource::Standalone)).to_string();
        assert!(out.contains("FROM ubuntu:22.04"));
        assert!(out.contains("PHASE: BASE"));
        assert!(out.contains("PHASE: PLATFORM"));
        assert!(
            !out.contains("PHASE: OS CLEANUP"),
            "empty phase must be skipped"
        );
        assert!(out.contains("EXPOSE 8080"));
        assert!(out.contains("USER student"));
        assert!(
            out.contains(
                r#"ENTRYPOINT ["code-server","--bind","0.0.0.0:8080","/home/student/my work"]"#
            ),
            "{out}"
        );
    }

    #[test]
    fn no_entrypoint_without_a_session() {
        let spec = full_spec(&[], vec![], NetworkSpec::Allow);
        let out = Containerfile::render(&spec, &opts(None, FromSource::Standalone)).to_string();
        assert!(out.contains("USER student"), "{out}");
        assert!(!out.contains("ENTRYPOINT"), "{out}");
    }

    #[test]
    fn full_prebuilt_skips_os_layer() {
        let spec = full_spec(&["code-server"], vec![], NetworkSpec::Allow);
        let out = Containerfile::render(&spec, &opts(Some("localhost"), FromSource::PrebuiltBase))
            .to_string();
        assert!(out.contains("FROM localhost/pedagog/ubuntu:22"), "{out}");
        assert!(
            !out.contains("PHASE: BASE"),
            "os layer baked into base image"
        );
    }

    #[test]
    fn registry_never_prefixes_upstream() {
        let base = ImageSpec::Base {
            upstream: "ubuntu:22.04".to_owned(),
            image: "pedagog/ubuntu:22".to_owned(),
            os: os_layer(),
        };
        let out = Containerfile::render(&base, &opts(Some("localhost"), FromSource::Standalone))
            .to_string();
        assert!(out.starts_with("FROM ubuntu:22.04\n"), "{out}");

        let full = full_spec(&["code-server"], vec![], NetworkSpec::Allow);
        let out = Containerfile::render(&full, &opts(Some("localhost"), FromSource::Standalone))
            .to_string();
        assert!(out.starts_with("FROM ubuntu:22.04\n"), "{out}");
    }

    #[test]
    fn prebuilt_without_registry_is_unprefixed() {
        let spec = full_spec(&["code-server"], vec![], NetworkSpec::Allow);
        let out = Containerfile::render(&spec, &opts(None, FromSource::PrebuiltBase)).to_string();
        assert!(out.starts_with("FROM pedagog/ubuntu:22\n"), "{out}");
    }

    #[test]
    fn network_policy_does_not_change_the_image() {
        let render = |network| {
            Containerfile::render(
                &full_spec(&["code-server"], vec![], network),
                &opts(None, FromSource::Standalone),
            )
            .to_string()
        };
        assert_eq!(
            render(NetworkSpec::Allow),
            render(NetworkSpec::Deny { allow: vec![] })
        );
    }

    #[test]
    fn layers_emit_pedagog_env_for_vend() {
        let spec = full_spec(&["code-server"], vec![], NetworkSpec::Allow);
        let out = Containerfile::render(&spec, &opts(None, FromSource::PrebuiltBase)).to_string();
        assert!(out.contains("ENV PEDAGOG_TYPE=platform"), "{out}");
        assert!(out.contains("ENV PEDAGOG_ID=workspace"), "{out}");
        assert!(!out.contains("PEDAGOG_INGREDIENTS"), "none declared: {out}");
    }

    #[test]
    fn a_build_needs_the_ingredients_of_the_layers_it_renders() {
        use crate::recipe::render::Needed;
        let ImageSpec::Full {
            mut plan,
            upstream,
            base_image,
            runtime,
            ports,
            network,
            testing,
            files,
            session,
        } = full_spec(&["code-server"], vec![], NetworkSpec::Allow)
        else {
            unreachable!()
        };
        let pin = |output: &str, sha: &str, target| crate::recipe::primitives::Pin {
            output: output.into(),
            sha256: sha.into(),
            target,
        };
        plan.os.ingredients = vec![pin("os.tar", "11", None)];
        plan.platform.ingredients = vec![pin(
            "code-server.deb",
            "22",
            Some(crate::recipe::primitives::Target::LinuxX64),
        )];
        let spec = ImageSpec::Full {
            plan,
            upstream,
            base_image,
            runtime,
            ports,
            network,
            testing,
            files,
            session,
        };
        assert_eq!(
            spec.needed_ingredients(FromSource::PrebuiltBase),
            [Needed {
                path: "platform/workspace/linux-x64/code-server.deb".into(),
                sha256: "22".into()
            }],
            "the base image already has the os layer"
        );
        assert_eq!(spec.needed_ingredients(FromSource::Standalone).len(), 2);
    }

    #[test]
    fn a_layers_pinned_ingredients_come_before_its_steps() {
        let render = |pin: &str, target| {
            let ImageSpec::Full {
                mut plan,
                upstream,
                base_image,
                runtime,
                ports,
                network,
                testing,
                files,
                session,
            } = full_spec(&["code-server"], vec![], NetworkSpec::Allow)
            else {
                unreachable!()
            };
            plan.platform.ingredients = vec![crate::recipe::primitives::Pin {
                output: "code-server.deb".into(),
                sha256: pin.into(),
                target,
            }];
            let spec = ImageSpec::Full {
                plan,
                upstream,
                base_image,
                runtime,
                ports,
                network,
                testing,
                files,
                session,
            };
            Containerfile::render(&spec, &opts(None, FromSource::PrebuiltBase)).to_string()
        };
        let out = render("aa", None);
        let env = out
            .find("ENV PEDAGOG_INGREDIENTS=\"code-server.deb=sha256:aa\"")
            .expect(&out);
        assert!(env > out.find("ENV PEDAGOG_ID=workspace").unwrap());
        assert!(
            env < out.find("RUN install cs").unwrap(),
            "before the step that vends it"
        );
        assert_ne!(
            render("aa", None),
            render("bb", None),
            "a new file changes the Containerfile"
        );
        assert!(
            !out.contains("PEDAGOG_TARGET"),
            "the same file for every target"
        );
        let x64 = render("aa", Some(crate::recipe::primitives::Target::LinuxX64));
        let target = x64.find("ENV PEDAGOG_TARGET=linux-x64").expect(&x64);
        assert!(target < x64.find("RUN install cs").unwrap());
    }

    #[test]
    fn multiline_command_runs_as_an_encoded_script() {
        let spec = ImageSpec::Base {
            upstream: "ubuntu:22.04".to_owned(),
            image: "pedagog/ubuntu:22".to_owned(),
            os: Layer {
                source: LayerSource::Os(id("ubuntu-22")),
                steps: vec![step("multi", &["if true; then\n  echo hi\nfi"])],
                ingredients: Vec::new(),
            },
        };
        let out = Containerfile::render(&spec, &opts(None, FromSource::Standalone)).to_string();
        assert!(
            !out.contains("<<"),
            "no heredocs (Kaniko skips them): {out}"
        );
        assert!(
            out.contains("#   if true; then\n#     echo hi\n#   fi\n"),
            "the script is shown as comments: {out}"
        );
        let encoded = base64(b"if true; then\n  echo hi\nfi\n");
        assert!(
            out.contains(&format!(
                "RUN echo '{encoded}' | base64 -d > /tmp/pedagog-step.sh && sh -e /tmp/pedagog-step.sh; s=$?; rm -f /tmp/pedagog-step.sh; exit $s"
            )),
            "{out}"
        );
    }

    #[test]
    fn base64_matches_rfc_4648() {
        for (input, expected) in [
            (&b""[..], ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg=="),
            (b"fooba", "Zm9vYmE="),
            (b"foobar", "Zm9vYmFy"),
            (&[0xff, 0xfe, 0x00][..], "//4A"),
        ] {
            assert_eq!(base64(input), expected);
        }
    }

    fn render_with(files: AssignmentFiles) -> String {
        let spec = full_spec(&["code-server"], vec![], NetworkSpec::Allow).with_files(files);
        Containerfile::render(&spec, &opts(None, FromSource::PrebuiltBase)).to_string()
    }

    #[test]
    fn assignment_files_phase_bakes_archive_dirs_before_runtime() {
        let out = render_with(AssignmentFiles {
            starter: Some("starter".into()),
            tests: Some("tests".into()),
            solution: Some("solution".into()),
        });
        assert!(
            out.contains(
                "# ===== PHASE: ASSIGNMENT FILES =====\n\
                 COPY starter/ /pedagog/starter/\n\
                 COPY --chown=grader:grader tests/ /pedagog/tests/\n\
                 COPY --chown=grader:grader solution/ /pedagog/solution/\n\
                 RUN chmod -R go-w /pedagog/starter && chmod 0700 /pedagog/tests /pedagog/solution\n"
            ),
            "{out}"
        );
        let files_at = out.find("ASSIGNMENT FILES").unwrap();
        assert!(files_at < out.find("USER student").unwrap(), "{out}");
    }

    #[test]
    fn only_present_dirs_are_copied() {
        let out = render_with(AssignmentFiles {
            tests: Some("tests".into()),
            ..Default::default()
        });
        assert!(!out.contains("COPY starter/"), "{out}");
        assert!(!out.contains("solution/"), "{out}");
        assert!(out.contains("RUN chmod 0700 /pedagog/tests\n"), "{out}");
    }

    #[test]
    fn configured_sources_copy_to_fixed_image_paths() {
        let out = render_with(AssignmentFiles {
            starter: Some("src".into()),
            tests: Some("grading/hidden".into()),
            solution: Some("reference".into()),
        });
        assert!(out.contains("COPY src/ /pedagog/starter/\n"), "{out}");
        assert!(
            out.contains("COPY --chown=grader:grader grading/hidden/ /pedagog/tests/\n"),
            "{out}"
        );
        assert!(
            out.contains("COPY --chown=grader:grader reference/ /pedagog/solution/\n"),
            "{out}"
        );
    }

    fn workspace_with(files: AssignmentFiles) -> String {
        let mut spec =
            full_spec(&["code-server"], vec![8080], NetworkSpec::Allow).with_files(files);
        if let ImageSpec::Full { session, plan, .. } = &mut spec {
            *session = Some(crate::recipe::render::SessionSettings::default());
            plan.toolchain.push(Layer {
                source: LayerSource::Toolchain {
                    tc: "pedagog-pytest:3".to_owned().try_into().unwrap(),
                    origins: vec![],
                    newest_accepted: false,
                },
                steps: vec![step("Install pedagog-pytest 3", &["install helper"])],
                ingredients: Vec::new(),
            });
        }
        Containerfile::render(&spec, &opts(None, FromSource::PrebuiltBase)).to_string()
    }

    fn all_files() -> AssignmentFiles {
        AssignmentFiles {
            starter: Some("starter".into()),
            tests: Some("tests".into()),
            solution: Some("solution".into()),
        }
    }

    /// The Containerfile up to the grading stage: what the session image has.
    fn session_stage(out: &str) -> &str {
        &out[..out.find("\nFROM ${SESSION} AS grading").expect(out)]
    }

    #[test]
    fn the_session_image_has_no_tests_or_solution() {
        let out = workspace_with(all_files());
        let session = session_stage(&out);
        assert!(
            out.starts_with("ARG SESSION=session\nFROM pedagog/ubuntu:22 AS session\n"),
            "{out}"
        );
        assert!(!session.contains("/pedagog/tests"), "{session}");
        assert!(!session.contains("/pedagog/solution"), "{session}");
        assert!(!session.contains("grader"), "{session}");
        assert!(
            session
                .contains("COPY starter/ /pedagog/starter/\nRUN chmod -R go-w /pedagog/starter\n"),
            "the starter files: {session}"
        );
        assert!(
            session.contains("RUN install helper"),
            "the test framework: {session}"
        );
        assert!(
            session.contains("RUN install cs"),
            "the platform: {session}"
        );
        assert!(
            session.ends_with("EXPOSE 8080\n\nUSER student\nENTRYPOINT [\"code-server\"]\n"),
            "the runtime ends the session stage: {session}"
        );
    }

    #[test]
    fn the_grading_stage_adds_tests_and_solution_to_the_session_image() {
        let out = workspace_with(all_files());
        let grading = &out[session_stage(&out).len()..];
        assert_eq!(
            grading,
            "\nFROM ${SESSION} AS grading\n\
             USER root\n\
             \n# ===== PHASE: GRADING FILES =====\n\
             COPY --chown=grader:grader tests/ /pedagog/tests/\n\
             COPY --chown=grader:grader solution/ /pedagog/solution/\n\
             RUN chmod 0700 /pedagog/tests /pedagog/solution\n\
             USER student\n"
        );
    }

    fn with_options(session: bool, framework: &str) -> String {
        let mut spec =
            full_spec(&["code-server"], vec![], NetworkSpec::Allow).with_files(all_files());
        if let ImageSpec::Full {
            session: s,
            testing,
            ..
        } = &mut spec
        {
            *s = session.then(crate::recipe::render::SessionSettings::default);
            *testing = assignment(&format!("testing:\n  framework: {framework}\n")).testing;
        }
        Containerfile::render(&spec, &opts(None, FromSource::PrebuiltBase)).to_string()
    }

    /// Runs the rendered RUN that writes the options, into a scratch folder
    /// standing in for `/`, and reads back what it wrote.
    fn written_options(out: &str) -> String {
        let run = out
            .lines()
            .find(|l| l.contains(FRAMEWORK_OPTIONS))
            .and_then(|l| l.strip_prefix("RUN "))
            .expect(out);
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "pedagog-options-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let run = run.replace("/pedagog", &root.join("pedagog").display().to_string());
        let status = std::process::Command::new("sh")
            .args(["-c", &run])
            .status()
            .unwrap();
        assert!(status.success(), "{run}");
        let written = std::fs::read_to_string(root.join("pedagog/framework.yaml")).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        written
    }

    #[test]
    fn framework_options_are_written_unread_in_the_session_image() {
        let out = with_options(
            true,
            "\n    id: c-cpp:1\n    options:\n      language: c++20\n      sources: ['*.cpp']\n      note: \"it's 'quoted'\"\n",
        );
        let session = session_stage(&out);
        assert!(
            session.contains(
                "\n# ===== PHASE: FRAMEWORK OPTIONS =====\n#   language: c++20\n#   sources:\n#   - '*.cpp'\n"
            ),
            "{session}"
        );
        assert!(
            session.find("FRAMEWORK OPTIONS") < session.find("ASSIGNMENT FILES"),
            "before the files, which change more often: {session}"
        );
        assert_eq!(
            out.lines()
                .filter(|l| l.contains(FRAMEWORK_OPTIONS))
                .count(),
            1,
            "the grading image inherits it"
        );
        assert_eq!(
            written_options(&out),
            "language: c++20\nsources:\n- '*.cpp'\nnote: it's 'quoted'\n"
        );
    }

    #[test]
    fn an_upload_gets_framework_options_and_no_options_means_an_empty_map() {
        let out = with_options(
            false,
            "{ id: c-cpp:1, options: { defaults: { stack_mb: 64 } } }",
        );
        assert_eq!(written_options(&out), "defaults:\n  stack_mb: 64\n");
        assert_eq!(
            written_options(&with_options(false, "{ id: c-cpp:1, options: {} }")),
            "{}\n"
        );
        for absent in ["pytest:3", "c-cpp:1", "{ id: c-cpp:1 }"] {
            assert_eq!(
                written_options(&with_options(true, absent)),
                "{}\n",
                "{absent}"
            );
        }
        let mut spec =
            full_spec(&["code-server"], vec![], NetworkSpec::Allow).with_files(all_files());
        if let ImageSpec::Full { testing, .. } = &mut spec {
            *testing = None;
        }
        let out = Containerfile::render(&spec, &opts(None, FromSource::PrebuiltBase)).to_string();
        assert!(
            !out.contains(FRAMEWORK_OPTIONS),
            "no framework, no file: {out}"
        );
    }

    #[test]
    fn a_workspace_without_tests_has_an_empty_grading_stage() {
        let out = workspace_with(AssignmentFiles {
            starter: Some("starter".into()),
            ..Default::default()
        });
        assert!(out.ends_with("\nFROM ${SESSION} AS grading\n"), "{out}");
        assert!(!out.contains("USER root"), "{out}");
    }

    #[test]
    fn uploads_stay_one_stage() {
        let out = render_with(all_files());
        assert!(!out.contains("AS session"), "{out}");
        assert!(!out.contains("${SESSION}"), "{out}");
    }

    #[test]
    fn no_files_means_no_phase() {
        assert!(!render_with(AssignmentFiles::default()).contains("ASSIGNMENT FILES"));
    }

    fn assignment(extra: &str) -> crate::recipe::assignment::AssignmentYaml {
        serde_yaml::from_str(&format!(
            "id: t\nname: T\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: workspace\n{extra}"
        ))
        .unwrap()
    }

    #[test]
    fn testing_requires_tests_but_starter_and_solution_are_optional() {
        let with_testing =
            assignment("testing:\n  framework: pytest:1\nfiles:\n  tests: grading\n");
        let none = AssignmentFiles::default();
        assert_eq!(
            none.problems(&with_testing),
            ["testing.framework is pytest:1 but the archive has no grading/ directory"]
        );
        let tests_only = AssignmentFiles {
            tests: Some("grading".into()),
            ..Default::default()
        };
        assert!(tests_only.problems(&with_testing).is_empty());
        assert!(
            none.problems(&assignment("")).is_empty(),
            "no testing, nothing required"
        );
    }
}
