use std::borrow::Cow;

use strum_macros::Display;

use crate::recipe::assignment::{ArchivePath, AssignmentYaml, FileSources, Testing};
use crate::recipe::network::NetworkSpec;
use crate::recipe::platform::PlatformKind;
use crate::recipe::primitives::{OsId, ToolchainRef, command::Command, id::AssignmentId};
use crate::recipe::session::{SessionSpec, SnapshotRules};

pub mod containerfile;
pub mod describe;

#[derive(Debug, Clone)]
pub struct Layer {
    pub source: LayerSource,
    pub steps: Vec<ResolvedStep>,
    /// The ingredients its steps can `vend`.
    pub ingredients: Vec<crate::recipe::primitives::Pin>,
}

#[derive(Debug, Clone)]
pub enum LayerSource {
    Os(OsId),
    Platform(PlatformKind),
    /// `origins` records every place the toolchain was requested (deduped).
    Toolchain {
        tc: ToolchainRef,
        origins: Vec<ToolchainOrigin>,
        /// Not picked by the assignment: added for the toolchains requiring
        /// it, at the newest version they all accept.
        newest_accepted: bool,
    },
    Assignment(AssignmentId),
    OsCleanup(OsId),
}

impl LayerSource {
    /// Human-readable layer name shared by every renderer.
    fn label(&self) -> String {
        match self {
            LayerSource::Os(id) => format!("OS: {id}"),
            LayerSource::Platform(kind) => format!("Platform: {kind}"),
            LayerSource::Toolchain {
                tc,
                origins,
                newest_accepted,
            } => {
                let why: Vec<String> = origins
                    .iter()
                    .filter(|o| !matches!(o, ToolchainOrigin::TopLevel))
                    .map(ToString::to_string)
                    .collect();
                let mut label = format!("Toolchain: {tc}");
                if !why.is_empty() {
                    label.push_str(&format!(" ({})", why.join(", ")));
                }
                if *newest_accepted {
                    let requirers = origins
                        .iter()
                        .filter(|o| matches!(o, ToolchainOrigin::RequiredBy(_)))
                        .count();
                    label.push_str(if requirers > 1 {
                        " (newest they accept)"
                    } else {
                        " (newest it accepts)"
                    });
                }
                label
            }
            LayerSource::Assignment(id) => format!("Assignment: {id}"),
            LayerSource::OsCleanup(id) => format!("OS Cleanup: {id}"),
        }
    }
}

/// Why a toolchain is in the image: listed directly, chosen as an addon of
/// another toolchain, or required by one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolchainOrigin {
    TopLevel,
    AddonOf(ToolchainRef),
    RequiredBy(ToolchainRef),
}

impl std::fmt::Display for ToolchainOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ToolchainOrigin::TopLevel => f.write_str("listed directly"),
            ToolchainOrigin::AddonOf(parent) => write!(f, "addon of {parent}"),
            ToolchainOrigin::RequiredBy(requirer) => write!(f, "required by {requirer}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedStep {
    pub name: Option<String>,
    pub commands: Vec<Command>,
}

#[derive(Display)]
pub enum BuildPhase {
    #[strum(serialize = "BASE")]
    Base,
    #[strum(serialize = "PLATFORM")]
    Platform,
    #[strum(serialize = "TOOLCHAIN")]
    Toolchain,
    #[strum(serialize = "ASSIGNMENT")]
    Assignment,
    #[strum(serialize = "OS CLEANUP")]
    OsCleanup,
    /// The test framework's options (`{}` without any), with testing.
    #[strum(serialize = "FRAMEWORK OPTIONS")]
    FrameworkOptions,
    #[strum(serialize = "ASSIGNMENT FILES")]
    AssignmentFiles,
    /// Tests and solution, after the session image (workspaces only).
    #[strum(serialize = "GRADING FILES")]
    GradingFiles,
}

/// The archive directories baked into the image, by source path inside the
/// build context (the unpacked archive). `None` means not present / not baked;
/// all `None` for environment-only renders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssignmentFiles {
    /// → `/pedagog/starter` (root, read-only)
    pub starter: Option<String>,
    /// → `/pedagog/tests` (grader only)
    pub tests: Option<String>,
    /// → `/pedagog/solution` (grader only)
    pub solution: Option<String>,
}

impl AssignmentFiles {
    pub fn is_empty(&self) -> bool {
        self.starter.is_none() && self.tests.is_none() && self.solution.is_none()
    }

    /// Which source directories the archive has, given a test for "is this a
    /// directory in the archive". A missing directory under its default name
    /// just isn't baked; a missing directory the assignment configured is an
    /// error (likely a typo).
    pub fn detect(
        sources: &FileSources,
        is_dir: impl Fn(&str) -> bool,
    ) -> Result<AssignmentFiles, String> {
        let defaults = FileSources::default();
        let find = |src: &ArchivePath, default: &ArchivePath| {
            if is_dir(src.as_str()) {
                Ok(Some(src.to_string()))
            } else if src == default {
                Ok(None)
            } else {
                Err(format!("files: {src}/ not found next to assignment.yml"))
            }
        };
        Ok(AssignmentFiles {
            starter: find(&sources.starter, &defaults.starter)?,
            tests: find(&sources.tests, &defaults.tests)?,
            solution: find(&sources.solution, &defaults.solution)?,
        })
    }

    /// What the assignment requires of the archive: tests whenever `testing:`
    /// is set. Starter and solution are optional (no solution ⇒ validation is
    /// skipped, not failed).
    pub fn problems(&self, assignment: &AssignmentYaml) -> Vec<String> {
        let mut problems = assignment
            .policy_block()
            .problems(&assignment.environment.platform.kind);
        problems.extend(assignment.session_problems());
        if let Some(testing) = &assignment.testing
            && self.tests.is_none()
        {
            problems.push(format!(
                "testing.framework is {} but the archive has no {}/ directory",
                testing.framework, assignment.files.tests
            ));
        }
        problems
    }
}

pub const STARTER_DIR: &str = "/pedagog/starter";
pub const TESTS_DIR: &str = "/pedagog/tests";
pub const SOLUTION_DIR: &str = "/pedagog/solution";
/// The test framework's `options`, in the grading and session images.
pub const FRAMEWORK_OPTIONS: &str = "/pedagog/framework.yaml";
/// Owns the baked tests and solution; see the OS init contract.
pub const GRADER_USER: &str = "grader";
/// A workspace Containerfile's first stage: the session image.
pub const SESSION_STAGE: &str = "session";
/// The build arg naming what the grading stage builds on: the session stage
/// locally, the pushed session image in the cluster.
pub const SESSION_ARG: &str = "SESSION";

/// Runtime metadata for the final image: the user the entrypoint runs as and the
/// entrypoint command, and the runtime params a session's start-up script
/// reads (not baked in: each session's pod passes them).
#[derive(Clone)]
pub struct Runtime {
    pub user: String,
    pub entrypoint: Vec<String>,
    pub params: Vec<crate::recipe::runtime::RuntimeParam>,
}

#[derive(Clone)]
pub struct BuildPlan {
    pub os: Layer,
    pub platform: Layer,
    pub toolchain: Vec<Layer>,
    pub assignment: Layer,
    pub os_cleanup: Layer,
}

/// The two kinds of image the resolver produces. `Base` is a reusable OS base
/// image; `Full` is an assignment image with every build phase and runtime.
// Constructed once per invocation and passed by reference; the size gap between
// the variants doesn't matter here.
#[allow(clippy::large_enum_variant)]
pub enum ImageSpec {
    Base {
        upstream: String,
        image: String,
        os: Layer,
    },
    Full {
        upstream: String,
        base_image: String,
        plan: BuildPlan,
        runtime: Runtime,
        ports: Vec<u16>,
        /// Egress policy for the platform to enforce; does not affect the image.
        network: NetworkSpec,
        testing: Option<Testing>,
        files: AssignmentFiles,
        /// `None` for platforms without a session.
        session: Option<SessionSettings>,
    },
}

/// What a session of the image may do, for sessions to enforce; doesn't
/// affect the image.
#[derive(Clone, Debug, Default)]
pub struct SessionSettings {
    pub spec: SessionSpec,
    pub snapshot: SnapshotRules,
    /// The platform's `submission_dir` (relative to the workspace), when
    /// it's a folder in it; `None` submits the whole workspace.
    pub submission_dir: Option<String>,
}

/// A file a build needs where `vend` looks: `<type>/<id>/<file>` under
/// `/pedagog/ingredients`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Needed {
    pub path: String,
    pub sha256: String,
}

impl ImageSpec {
    /// The ingredients a build of this image needs, by where `vend` finds them
    /// (`from` decides whether the os layer is part of the build).
    pub fn needed_ingredients(&self, from: FromSource) -> Vec<Needed> {
        let layers: Vec<&Layer> = match self {
            ImageSpec::Base { os, .. } => vec![os],
            ImageSpec::Full { plan, .. } => {
                let mut l = Vec::new();
                if matches!(from, FromSource::Standalone) {
                    l.push(&plan.os);
                }
                l.push(&plan.platform);
                l.extend(plan.toolchain.iter());
                l.push(&plan.assignment);
                if matches!(from, FromSource::Standalone) {
                    l.push(&plan.os_cleanup);
                }
                l
            }
        };
        let mut out = Vec::new();
        for layer in layers {
            let (ptype, pid) = containerfile::layer_env(&layer.source);
            for pin in &layer.ingredients {
                let needed = Needed {
                    path: format!("{ptype}/{pid}/{}", pin.path()),
                    sha256: pin.sha256.clone(),
                };
                if !out.contains(&needed) {
                    out.push(needed);
                }
            }
        }
        out
    }
}

/// Where a `Full` image's FROM comes from: `Standalone` builds from upstream and
/// emits the os layer inline; `PrebuiltBase` builds from the base image, which
/// already contains the os layer.
#[derive(Clone, Copy)]
pub enum FromSource {
    Standalone,
    PrebuiltBase,
}

pub struct RenderOptions {
    pub registry: Option<String>,
    pub from: FromSource,
}

impl ImageSpec {
    /// Sets which archive directories to bake in; no-op for base images.
    pub fn with_files(mut self, baked: AssignmentFiles) -> Self {
        if let ImageSpec::Full { files, .. } = &mut self {
            *files = baked;
        }
        self
    }

    /// The runtime params a session's start-up script reads (none for a
    /// base image).
    /// What a session submits from: its `submission_dir` (`None` for the
    /// whole workspace, and for images without a session).
    pub fn submission_dir(&self) -> Option<&str> {
        match self {
            ImageSpec::Full {
                session: Some(s), ..
            } => s.submission_dir.as_deref(),
            _ => None,
        }
    }

    pub fn runtime_params(&self) -> &[crate::recipe::runtime::RuntimeParam] {
        match self {
            ImageSpec::Full { runtime, .. } => &runtime.params,
            ImageSpec::Base { .. } => &[],
        }
    }
}

impl RenderOptions {
    /// FROM image for a `Full` build. The registry prefix only applies to images
    /// pedagog builds; upstream images are pulled as written.
    fn full_from<'a>(&self, upstream: &'a str, base_image: &'a str) -> Cow<'a, str> {
        match self.from {
            FromSource::Standalone => Cow::Borrowed(upstream),
            FromSource::PrebuiltBase => self.prefixed(base_image),
        }
    }

    fn prefixed<'a>(&self, image: &'a str) -> Cow<'a, str> {
        match &self.registry {
            Some(reg) => format!("{reg}/{image}").into(),
            None => image.into(),
        }
    }
}

pub trait Render: ToString {
    fn render(spec: &ImageSpec, opts: &RenderOptions) -> Self;
}
