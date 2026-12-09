//! Upstream's ABI manifest, read once per test binary, and the canonical
//! spelling of its types (the form every comparison uses).

use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::OnceLock;

/// The `ghostty` submodule checkout.
pub fn ghostty_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ghostty")
}

/// One enum member: `(enum type, member name, value)`.
pub type Member = (String, String, i128);

/// One option/data key of an enum.
pub struct KeyInfo {
    pub enum_name: String,
    pub member: String,
    /// `"in"` (a setter) or `"out"` (a getter).
    pub direction: String,
    /// The key's type descriptor (`{"type": ..}`).
    pub desc: Value,
}

pub struct Manifest {
    types: Map<String, Value>,
    /// `prefix + member` (the C constant name) -> member.
    members: BTreeMap<String, Member>,
}

pub fn manifest() -> &'static Manifest {
    static CELL: OnceLock<Manifest> = OnceLock::new();
    CELL.get_or_init(|| {
        let path = ghostty_dir().join("src/terminal/c/abi/x86_64-linux-gnu.json");
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{}: {e} (is the submodule checked out?)", path.display()));
        let root: Value = serde_json::from_str(&text).expect("the manifest is JSON");
        assert_eq!(root["schema"], 1, "manifest schema changed");
        assert_eq!(root["abi"]["pointer_size"], 8, "not a 64-bit manifest");
        let types = root["types"].as_object().expect("`types` object").clone();
        let mut members = BTreeMap::new();
        for (name, ty) in &types {
            if ty["kind"] != "enum" {
                continue;
            }
            let prefix = ty["prefix"].as_str().expect("enum prefix");
            for (member, value) in ty["values"].as_object().expect("enum values") {
                let value = i128::from(value.as_i64().expect("enum value"));
                members.insert(
                    format!("{prefix}{member}"),
                    (name.clone(), member.clone(), value),
                );
            }
        }
        Manifest { types, members }
    })
}

impl Manifest {
    pub fn ty(&self, name: &str) -> Option<&Value> {
        self.types.get(name)
    }

    /// Every type name the manifest lists.
    pub fn type_names(&self) -> impl Iterator<Item = &String> {
        self.types.keys()
    }

    pub fn kind(&self, name: &str) -> Option<&str> {
        self.ty(name).and_then(|t| t["kind"].as_str())
    }

    /// The enum member a C constant names, if any.
    pub fn member(&self, c_name: &str) -> Option<&Member> {
        self.members.get(c_name)
    }

    /// The option/data key a C constant names (longest enum prefix wins).
    pub fn key(&self, c_name: &str) -> Option<KeyInfo> {
        let (enum_name, member, _) = self.member(c_name)?;
        let key = self.ty(enum_name)?["keys"].get(member.as_str())?;
        Some(KeyInfo {
            enum_name: enum_name.clone(),
            member: member.clone(),
            direction: key["direction"].as_str()?.to_owned(),
            desc: key.clone(),
        })
    }

    /// The canonical spelling of a type name used in a descriptor.
    ///
    /// Enums are `i32`, aliases and packed types are their integer, structs,
    /// unions, opaque handles and callbacks keep their name.
    pub fn canon_name(&self, name: &str) -> String {
        match name {
            "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64" | "f32" | "f64"
            | "bool" => name.to_owned(),
            "void" => "()".to_owned(),
            "opaque" => "c_void".to_owned(),
            _ => match self.ty(name) {
                Some(t) => match t["kind"].as_str() {
                    Some("enum") => "i32".to_owned(),
                    Some("alias") => self.canon_name(t["type"].as_str().expect("alias type")),
                    Some("packed") => t["underlying"].as_str().expect("packed type").to_owned(),
                    _ => name.to_owned(),
                },
                None => format!("?{name}"),
            },
        }
    }

    /// The canonical spelling of a type descriptor (`{"type": ..}`).
    pub fn canon_desc(&self, d: &Value) -> String {
        match d["type"].as_str().expect("descriptor type") {
            "pointer" => {
                let constness = if d["const"] == true {
                    "*const "
                } else {
                    "*mut "
                };
                format!("{constness}{}", self.canon_elem(&d["elem"]))
            }
            "array" => format!("[{};{}]", self.canon_elem(&d["elem"]), d["count"]),
            name => self.canon_name(name),
        }
    }

    fn canon_elem(&self, e: &Value) -> String {
        match e {
            Value::String(name) => self.canon_name(name),
            other => self.canon_desc(other),
        }
    }
}
