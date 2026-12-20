use std::collections::HashMap;

use serde::Deserialize;

/// Discriminant-only counterpart to `ParamVal` — used in `ParamDef` declarations.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ParamType {
    Bool,
    Int,
    Str,
    List,
    Map,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(untagged)]
pub enum ParamVal {
    Bool(bool),
    Int(i64),
    Str(String),
    List(Vec<ParamVal>),
    Map(HashMap<String, ParamVal>),
}

impl ParamVal {
    pub fn param_type(&self) -> ParamType {
        match self {
            ParamVal::Bool(_) => ParamType::Bool,
            ParamVal::Int(_) => ParamType::Int,
            ParamVal::Str(_) => ParamType::Str,
            ParamVal::List(_) => ParamType::List,
            ParamVal::Map(_) => ParamType::Map,
        }
    }
}

/// Typed parameter declaration used in platform/toolchain recipe `params:` blocks.
/// The `type` field is the serde tag; defaults are typed to their variant.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ParamDef {
    Bool {
        default: Option<bool>,
        #[serde(default)]
        info: Option<String>,
    },
    Int {
        default: Option<i64>,
        #[serde(default)]
        info: Option<String>,
    },
    Str {
        default: Option<String>,
        #[serde(default)]
        info: Option<String>,
        #[serde(default)]
        regex: Option<String>,
        /// A fixed list the value must be one of.
        #[serde(default)]
        values: Option<Vec<String>>,
    },
    List {
        default: Option<Vec<ParamVal>>,
        #[serde(default)]
        info: Option<String>,
    },
    /// Map params carry recursive typed sub-property declarations.
    /// Their effective default is derived from sub-properties' defaults.
    Map {
        properties: HashMap<String, ParamDef>,
        #[serde(default)]
        info: Option<String>,
    },
}

/// A platform hook's param: its type, and whether it's resolved when a
/// session starts (`runtime`) instead of at build, with the name the Policies
/// tab shows it by (`label`) and the line it shares (`group`).
#[derive(Debug, Deserialize)]
pub struct HookParam {
    #[serde(flatten)]
    pub def: ParamDef,
    #[serde(default)]
    pub runtime: bool,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
}

impl HookParam {
    pub fn info(&self) -> Option<&str> {
        match &self.def {
            ParamDef::Bool { info, .. }
            | ParamDef::Int { info, .. }
            | ParamDef::Str { info, .. }
            | ParamDef::List { info, .. }
            | ParamDef::Map { info, .. } => info.as_deref(),
        }
    }
}

/// A hook's params in the recipe's order (the Policies tab lists runtime
/// params in it).
#[derive(Debug, Default)]
pub struct HookParams(pub Vec<(String, HookParam)>);

impl HookParams {
    pub fn get(&self, name: &str) -> Option<&HookParam> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, p)| p)
    }

    pub fn contains_key(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &HookParam)> {
        self.0.iter().map(|(n, p)| (n, p))
    }
}

impl<'de> Deserialize<'de> for HookParams {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Ordered;
        impl<'de> serde::de::Visitor<'de> for Ordered {
            type Value = HookParams;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a map of param names to declarations")
            }

            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut m: M,
            ) -> Result<HookParams, M::Error> {
                let mut out: Vec<(String, HookParam)> = Vec::new();
                while let Some((name, p)) = m.next_entry::<String, HookParam>()? {
                    if out.iter().any(|(n, _)| *n == name) {
                        return Err(serde::de::Error::custom(format!(
                            "param {name:?} is declared twice"
                        )));
                    }
                    out.push((name, p));
                }
                Ok(HookParams(out))
            }
        }
        d.deserialize_map(Ordered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn param_val_param_type() {
        assert_eq!(ParamVal::Bool(true).param_type(), ParamType::Bool);
        assert_eq!(ParamVal::Int(42).param_type(), ParamType::Int);
        assert_eq!(ParamVal::Str("hi".into()).param_type(), ParamType::Str);
        assert_eq!(ParamVal::List(vec![]).param_type(), ParamType::List);
        assert_eq!(ParamVal::Map(HashMap::new()).param_type(), ParamType::Map);
    }

    #[test]
    fn paramdef_bool() {
        let yaml = "type: bool\ndefault: true\n";
        let def: ParamDef = serde_yaml::from_str(yaml).unwrap();
        assert!(matches!(
            def,
            ParamDef::Bool {
                default: Some(true),
                ..
            }
        ));
    }

    #[test]
    fn paramdef_bool_no_default() {
        let yaml = "type: bool\n";
        let def: ParamDef = serde_yaml::from_str(yaml).unwrap();
        assert!(matches!(def, ParamDef::Bool { default: None, .. }));
    }

    #[test]
    fn paramdef_int() {
        let yaml = "type: int\ndefault: 42\n";
        let def: ParamDef = serde_yaml::from_str(yaml).unwrap();
        assert!(matches!(
            def,
            ParamDef::Int {
                default: Some(42),
                ..
            }
        ));
    }

    #[test]
    fn paramdef_str() {
        let yaml = "type: str\ndefault: hello\n";
        let def: ParamDef = serde_yaml::from_str(yaml).unwrap();
        assert!(matches!(def, ParamDef::Str { default: Some(ref s), .. } if s == "hello"));
    }

    #[test]
    fn paramdef_list_empty_default() {
        let yaml = "type: list\ndefault: []\n";
        let def: ParamDef = serde_yaml::from_str(yaml).unwrap();
        assert!(matches!(def, ParamDef::List { default: Some(ref v), .. } if v.is_empty()));
    }

    #[test]
    fn paramdef_map_with_properties() {
        let yaml = "type: map\nproperties:\n  install:\n    type: list\n    default: []\n  allow:\n    type: list\n    default: []\n";
        let def: ParamDef = serde_yaml::from_str(yaml).unwrap();
        match def {
            ParamDef::Map { properties, .. } => {
                assert!(properties.contains_key("install"));
                assert!(properties.contains_key("allow"));
                assert!(matches!(properties["install"], ParamDef::List { .. }));
            }
            _ => panic!("expected Map variant"),
        }
    }

    #[test]
    fn paramdef_unknown_type_errors() {
        let yaml = "type: foobar\ndefault: true\n";
        assert!(serde_yaml::from_str::<ParamDef>(yaml).is_err());
    }

    #[test]
    fn paramdef_info_roundtrip() {
        let yaml = "type: bool\ndefault: true\ninfo: 'enable terminal'\n";
        let def: ParamDef = serde_yaml::from_str(yaml).unwrap();
        assert!(matches!(def, ParamDef::Bool { info: Some(ref s), .. } if s == "enable terminal"));
    }

    #[test]
    fn a_hook_param_carries_runtime_label_and_group() {
        let yaml = "type: bool\ndefault: false\nruntime: true\nlabel: Uploads\ngroup: File transfer\ninfo: from their computer\n";
        let p: HookParam = serde_yaml::from_str(yaml).unwrap();
        assert!(p.runtime);
        assert_eq!(p.label.as_deref(), Some("Uploads"));
        assert_eq!(p.group.as_deref(), Some("File transfer"));
        assert_eq!(p.info(), Some("from their computer"));
        assert!(matches!(
            p.def,
            ParamDef::Bool {
                default: Some(false),
                ..
            }
        ));
        let plain: HookParam = serde_yaml::from_str("type: int\ndefault: 3\n").unwrap();
        assert!(!plain.runtime && plain.label.is_none() && plain.group.is_none());
    }

    #[test]
    fn hook_params_keep_the_recipes_order() {
        let yaml = "zeta: {type: bool, default: true}\nalpha: {type: int, default: 1}\nmid: {type: str, default: a, values: [a, b]}\n";
        let ps: HookParams = serde_yaml::from_str(yaml).unwrap();
        let names: Vec<&str> = ps.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["zeta", "alpha", "mid"]);
        assert!(
            matches!(&ps.get("mid").unwrap().def, ParamDef::Str { values: Some(v), .. } if v == &["a", "b"])
        );
        let twice = serde_yaml::from_str::<HookParams>("a: {type: bool}\na: {type: int}\n");
        assert!(twice.is_err());
    }

    #[test]
    fn paramdef_str_regex_field() {
        let yaml = "type: str\nregex: '^[a-z]+$'\n";
        let def: ParamDef = serde_yaml::from_str(yaml).unwrap();
        assert!(matches!(def, ParamDef::Str { regex: Some(ref r), .. } if r == "^[a-z]+$"));
    }
}
