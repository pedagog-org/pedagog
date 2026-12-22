use std::collections::BTreeMap;
use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::Error;

/// An enum named by strings that keeps names it doesn't know as `Other`, so a
/// newer peer can add values without a new contract version.
macro_rules! open_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum $name {
            $($(#[$vmeta])* $variant,)+
            /// A value from a newer peer.
            Other(String),
        }

        impl $name {
            pub fn as_str(&self) -> &str {
                match self {
                    $($name::$variant => $text,)+
                    $name::Other(other) => other,
                }
            }
        }

        impl From<&str> for $name {
            fn from(text: &str) -> Self {
                match text {
                    $($text => $name::$variant,)+
                    other => $name::Other(other.to_owned()),
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                Ok($name::from(String::deserialize(d)?.as_str()))
            }
        }
    };
}

open_enum! {
    /// What a file runs on. Registries map each to their own variant (a
    /// `manylinux` wheel, an Open VSX target) and name it on the file.
    Target {
        LinuxArm64 = "linux-arm64",
        LinuxX64 = "linux-x64",
        /// One file for every target.
        Any = "any",
    }
}

open_enum! {
    /// What a registry says about a package.
    SignalKind {
        Deprecated = "deprecated",
        /// Removed from the registry's listings.
        Delisted = "delisted",
    }
}

/// What a lock is for: the targets, and the versions of what the packages run
/// in or with (`vscode: 1.127.0`, `python: 3.12`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Context {
    pub targets: Vec<Target>,
    #[serde(default)]
    pub requires: BTreeMap<String, String>,
    /// Packages the recipes know this registry lacks, by id, for the notes
    /// on anything left out. Added after contract 1 began: older interfaces
    /// ignore it, and it isn't sent when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub missing: BTreeMap<String, Missing>,
}

/// Why the registry lacks a package, and what to do instead.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Missing {
    /// `Microsoft licenses Pylance only for its own VS Code.`
    pub why: String,
    /// `For the same features, add detachhead.basedpyright (…).`
    #[serde(default)]
    pub remedy: Option<String>,
}

/// One version a registry has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub version: String,
    #[serde(default)]
    pub prerelease: bool,
    /// An SPDX expression, or the registry's text when it isn't one; `None`
    /// when the package declares none.
    #[serde(default)]
    pub licence: Option<String>,
    #[serde(default)]
    pub targets: Vec<Target>,
    /// What it runs in or with, in the registry's own terms (`vscode: ^1.90.0`).
    #[serde(default)]
    pub requires: BTreeMap<String, String>,
}

/// A package asked for, at one exact version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wanted {
    pub id: String,
    pub version: String,
}

/// One package in a lock: one that was asked for, or one they need.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Locked {
    pub id: String,
    pub version: String,
    /// Asked for, rather than only needed by another.
    pub requested: bool,
    #[serde(default)]
    pub licence: Option<String>,
    /// The ids of the locked packages this one needs.
    #[serde(default)]
    pub depends: Vec<String>,
    pub files: BTreeMap<Target, File>,
}

/// What `lock` answers: the packages, and anything people should know about
/// how they were resolved.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lock {
    pub locked: Vec<Locked>,
    /// Added after contract 1 began: older interfaces send none, and older
    /// clients ignore them.
    #[serde(default)]
    pub notes: Vec<Note>,
}

/// One short sentence for people, such as a pack member the registry
/// doesn't have and so left out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// The package it's about, if one.
    #[serde(default)]
    pub id: Option<String>,
    /// What to call that package in front of its id (`extension pack`).
    /// Added after notes: older peers send or read none.
    #[serde(default)]
    pub label: Option<String>,
    /// One or more lines.
    pub text: String,
}

/// A file to download and check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Download {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// A package's file for one target.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    /// The registry's own name for it
    /// (`numpy-1.26.4-cp312-cp312-manylinux_2_17_aarch64.whl`).
    pub name: String,
    #[serde(flatten)]
    pub download: Download,
    /// `None` for an unsigned file, checked by its checksum only.
    #[serde(default)]
    pub provenance: Option<Provenance>,
}

/// Who vouches for a file. Pedagog stores it, shows its kind, compares its key
/// with the one recorded before, and passes it back to `verify`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provenance {
    /// e.g. `open-vsx-signature`, `pypi-attestation`.
    pub kind: String,
    /// The signing key; a different one from the recorded one needs review.
    #[serde(default)]
    pub key: Option<String>,
    /// A signature kept apart from the file, downloaded and passed to `verify`.
    #[serde(default)]
    pub signature: Option<Download>,
    /// Anything else the registry needs; only it reads this.
    #[serde(default)]
    pub data: Opaque,
}

/// Data only a registry interface reads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Opaque(serde_json::Value);

impl Opaque {
    pub fn new<T: Serialize>(value: &T) -> Result<Opaque, Error> {
        serde_json::to_value(value)
            .map(Opaque)
            .map_err(|e| Error::Invalid {
                why: format!("couldn't record the registry's data: {e}"),
            })
    }

    pub fn read<T: DeserializeOwned>(&self) -> Result<T, Error> {
        T::deserialize(&self.0).map_err(|e| Error::Invalid {
            why: format!("the registry's data doesn't read: {e}"),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_null()
    }
}

/// Something a registry says about a package, or about one version of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signal {
    pub id: String,
    pub kind: SignalKind,
    /// `None` when it's about every version.
    #[serde(default)]
    pub version: Option<String>,
    /// The package the registry suggests instead.
    #[serde(default)]
    pub replacement: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

/// What `verify` found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "kebab-case")]
pub enum Verified {
    /// The provenance vouches for the file, signed with `key`.
    Matches {
        #[serde(default)]
        key: Option<String>,
    },
    /// The provenance doesn't vouch for this file: refuse it.
    Mismatch { why: String },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn targets_are_named_like_pedagogs() {
        for (target, text) in [
            (Target::LinuxArm64, "linux-arm64"),
            (Target::LinuxX64, "linux-x64"),
            (Target::Any, "any"),
        ] {
            assert_eq!(serde_json::to_value(&target).unwrap(), json!(text));
            assert_eq!(
                serde_json::from_value::<Target>(json!(text)).unwrap(),
                target
            );
            assert_eq!(target.to_string(), text);
        }
    }

    #[test]
    fn targets_from_a_newer_peer_are_kept() {
        let target: Target = serde_json::from_value(json!("linux-riscv64")).unwrap();
        assert_eq!(target, Target::Other("linux-riscv64".into()));
        assert_eq!(
            serde_json::to_value(&target).unwrap(),
            json!("linux-riscv64")
        );
        let kind: SignalKind = serde_json::from_value(json!("renamed")).unwrap();
        assert_eq!(kind, SignalKind::Other("renamed".into()));
    }

    #[test]
    fn files_are_keyed_by_target() {
        let file = File {
            name: "a.vsix".into(),
            download: Download {
                url: "https://example.org/a.vsix".into(),
                sha256: "ab".into(),
                size: 3,
            },
            provenance: None,
        };
        let locked = Locked {
            id: "a".into(),
            version: "1.0.0".into(),
            requested: true,
            licence: Some("MIT".into()),
            depends: vec![],
            files: [
                (Target::LinuxX64, file.clone()),
                (Target::Any, file.clone()),
            ]
            .into(),
        };
        let value = serde_json::to_value(&locked).unwrap();
        assert_eq!(
            value["files"]["linux-x64"]["url"],
            "https://example.org/a.vsix"
        );
        assert_eq!(value["files"]["any"]["size"], 3);
        assert_eq!(serde_json::from_value::<Locked>(value).unwrap(), locked);
    }

    #[test]
    fn provenance_is_optional() {
        let unsigned: File = serde_json::from_value(json!({
            "name": "a.whl", "url": "https://example.org/a.whl", "sha256": "ab", "size": 1
        }))
        .unwrap();
        assert_eq!(unsigned.provenance, None);
        assert!(
            serde_json::to_value(&unsigned).unwrap()["provenance"].is_null(),
            "written as null"
        );

        let bare: Provenance =
            serde_json::from_value(json!({ "kind": "pypi-attestation" })).unwrap();
        assert_eq!(bare.key, None);
        assert_eq!(bare.signature, None);
        assert!(bare.data.is_empty());
    }

    #[test]
    fn opaque_data_round_trips_for_the_registry() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct Mine {
            sigzip: String,
        }
        let mine = Mine {
            sigzip: "a.sigzip".into(),
        };
        let provenance = Provenance {
            kind: "open-vsx-signature".into(),
            key: Some("key-1".into()),
            signature: None,
            data: Opaque::new(&mine).unwrap(),
        };
        let back: Provenance =
            serde_json::from_str(&serde_json::to_string(&provenance).unwrap()).unwrap();
        assert_eq!(back.data.read::<Mine>().unwrap(), mine);
        assert!(matches!(
            back.data.read::<Vec<u8>>(),
            Err(Error::Invalid { .. })
        ));
    }

    #[test]
    fn lock_notes_round_trip_and_are_optional() {
        let lock = Lock {
            locked: vec![],
            notes: vec![
                Note {
                    id: Some("ms-python.python".into()),
                    label: Some("extension pack".into()),
                    text: "Open VSX has no ms-python.vscode-pylance".into(),
                },
                Note {
                    id: None,
                    label: None,
                    text: "about the whole lock".into(),
                },
            ],
        };
        let value = serde_json::to_value(&lock).unwrap();
        assert_eq!(
            value["notes"],
            json!([
                { "id": "ms-python.python", "label": "extension pack", "text": "Open VSX has no ms-python.vscode-pylance" },
                { "id": null, "label": null, "text": "about the whole lock" },
            ])
        );
        assert_eq!(serde_json::from_value::<Lock>(value).unwrap(), lock);

        let quiet = Lock::default();
        assert_eq!(
            serde_json::from_str::<Lock>(&serde_json::to_string(&quiet).unwrap()).unwrap(),
            quiet
        );
        let bare: Note = serde_json::from_value(json!({ "text": "x" })).unwrap();
        assert_eq!((bare.id, bare.label), (None, None));
    }

    #[test]
    fn what_the_registry_lacks_is_optional_and_unsent_when_empty() {
        let plain = Context {
            targets: vec![Target::Any],
            requires: Default::default(),
            missing: Default::default(),
        };
        let value = serde_json::to_value(&plain).unwrap();
        assert_eq!(
            value,
            json!({ "targets": ["any"], "requires": {} }),
            "as before `missing`"
        );
        assert_eq!(serde_json::from_value::<Context>(value).unwrap(), plain);

        let with = Context {
            missing: [(
                "ms-python.vscode-pylance".to_owned(),
                Missing {
                    why: "Microsoft licenses Pylance only for its own VS Code.".into(),
                    remedy: Some("Add detachhead.basedpyright.".into()),
                },
            )]
            .into(),
            ..plain
        };
        let value = serde_json::to_value(&with).unwrap();
        assert_eq!(
            value["missing"]["ms-python.vscode-pylance"]["remedy"],
            "Add detachhead.basedpyright."
        );
        assert_eq!(
            serde_json::from_value::<Context>(value.clone()).unwrap(),
            with
        );
        let bare: Missing = serde_json::from_value(json!({ "why": "x" })).unwrap();
        assert_eq!(bare.remedy, None);

        // How interfaces from before `missing` read the context.
        #[derive(Deserialize)]
        struct BeforeMissing {
            #[allow(dead_code)]
            targets: Vec<Target>,
        }
        assert!(serde_json::from_value::<BeforeMissing>(value).is_ok());
    }

    #[test]
    fn verified_says_which() {
        assert_eq!(
            serde_json::to_value(Verified::Matches { key: None }).unwrap(),
            json!({ "result": "matches", "key": null })
        );
        assert_eq!(
            serde_json::to_value(Verified::Mismatch { why: "x".into() }).unwrap(),
            json!({ "result": "mismatch", "why": "x" })
        );
    }
}
