use std::fmt;

use serde::{Deserialize, Serialize};

/// What a build runs on: an ingredient may pin one file per target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Target {
    #[serde(rename = "linux-arm64")]
    LinuxArm64,
    #[serde(rename = "linux-x64")]
    LinuxX64,
}

impl Target {
    pub const ALL: [Target; 2] = [Target::LinuxArm64, Target::LinuxX64];

    pub fn as_str(self) -> &'static str {
        match self {
            Target::LinuxArm64 => "linux-arm64",
            Target::LinuxX64 => "linux-x64",
        }
    }

    /// Its `kubernetes.io/arch` node label.
    pub fn node_arch(self) -> &'static str {
        match self {
            Target::LinuxArm64 => "arm64",
            Target::LinuxX64 => "amd64",
        }
    }

    /// The target for a Rust `target_arch` (`std::env::consts::ARCH`).
    pub fn of_arch(arch: &str) -> Option<Target> {
        match arch {
            "aarch64" => Some(Target::LinuxArm64),
            "x86_64" => Some(Target::LinuxX64),
            _ => None,
        }
    }

    /// This machine's target: containers here (podman's VM on a Mac too) run
    /// Linux on the same processor.
    pub fn host() -> Result<Target, String> {
        Target::of_arch(std::env::consts::ARCH).ok_or_else(|| {
            format!(
                "no build target for this machine's processor ({}); targets are linux-arm64 and linux-x64",
                std::env::consts::ARCH
            )
        })
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_come_from_rust_architectures() {
        assert_eq!(Target::of_arch("aarch64"), Some(Target::LinuxArm64));
        assert_eq!(Target::of_arch("x86_64"), Some(Target::LinuxX64));
        assert_eq!(Target::of_arch("riscv64"), None);
        assert!(
            Target::host().is_ok(),
            "CI and dev machines are one of the two"
        );
    }

    #[test]
    fn targets_name_themselves_and_their_node_label() {
        let parsed: Target = serde_yaml::from_str("linux-x64").unwrap();
        assert_eq!(parsed, Target::LinuxX64);
        assert_eq!(Target::LinuxArm64.to_string(), "linux-arm64");
        assert_eq!(Target::LinuxArm64.node_arch(), "arm64");
        assert_eq!(Target::LinuxX64.node_arch(), "amd64");
        assert!(serde_yaml::from_str::<Target>("any").is_err());
    }
}
