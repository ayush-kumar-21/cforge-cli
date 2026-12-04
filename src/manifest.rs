//! `cforge.toml`: the one file that describes a project (name, language,
//! standard, kind, compiler pin, folders, dependencies).
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    C,
    Cpp,
}

impl Lang {
    pub fn as_str(self) -> &'static str {
        match self {
            Lang::C => "c",
            Lang::Cpp => "cpp",
        }
    }
    pub fn parse(s: &str) -> Option<Lang> {
        match s {
            "c" => Some(Lang::C),
            "cpp" => Some(Lang::Cpp),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Bin,
    Lib,
    HeaderOnly,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    pub language: Lang,
    #[serde(default)]
    pub standard: String,
    pub kind: Kind,
}

fn default_version() -> String {
    "0.1.0".to_string()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Toolchain {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cxx: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Paths {
    pub src: String,
    pub include: String,
    pub tests: String,
    pub build: String,
}

/// System libraries every link step adds as `-l<name>`; `windows` only on Windows.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Link {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub libs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub project: Project,
    #[serde(default)]
    pub toolchain: Toolchain,
    #[serde(default = "default_paths")]
    pub paths: Paths,
    #[serde(default)]
    pub link: Link,
    #[serde(default)]
    pub dependencies: toml::Table,
    #[serde(default, rename = "dev-dependencies")]
    pub dev_dependencies: toml::Table,
}

fn default_paths() -> Paths {
    Paths { src: "src".into(), include: "include".into(), tests: "tests".into(), build: "build".into() }
}

pub fn valid_standards(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::C => &["c89", "c99", "c11", "c17", "c23"],
        Lang::Cpp => &["c++11", "c++14", "c++17", "c++20", "c++23"],
    }
}

pub fn default_standard(lang: Lang) -> &'static str {
    match lang {
        Lang::C => "c17",
        Lang::Cpp => "c++17",
    }
}

pub fn validate_standard(lang: Lang, value: &str) -> Result<(), String> {
    if valid_standards(lang).contains(&value) {
        return Ok(());
    }
    Err(format!("unknown {} standard '{value}' (expected: {})", lang.as_str(), valid_standards(lang).join("|")))
}

const FILE: &str = "cforge.toml";

pub fn load(dir: &Path) -> Result<Manifest, String> {
    let text = std::fs::read_to_string(dir.join(FILE)).map_err(|e| format!("{FILE}: {e}"))?;
    let mut m: Manifest = toml::from_str(&text).map_err(|e| format!("{FILE}: {e}"))?;
    if m.project.standard.is_empty() {
        m.project.standard = default_standard(m.project.language).to_string();
    }
    validate_standard(m.project.language, &m.project.standard).map_err(|e| format!("{FILE}: {e}"))?;
    validate_names(&m).map_err(|e| format!("{FILE}: {e}"))?;
    Ok(m)
}

/// A folder setting is one relative path of plain names: not empty, no "..",
/// no root or drive, no leading '-' (it would read as a compiler option), no
/// control characters.
pub fn is_plain_folder(value: &str) -> bool {
    let plain = Path::new(value).components().all(|c| matches!(c, std::path::Component::Normal(_)));
    !value.is_empty() && !value.starts_with('-') && plain && !value.chars().any(char::is_control)
}

/// The project name and folders end up in file paths and compiler arguments,
/// and the file ships with the project, so a checkout must not be able to
/// point them outside the project or turn them into compiler options.
pub fn validate_names(m: &Manifest) -> Result<(), String> {
    let name = &m.project.name;
    let name_ok = !name.is_empty()
        && !name.starts_with('-')
        && name != "."
        && name != ".."
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if !name_ok {
        return Err(format!("project name {name:?} may only contain letters, digits, '_', '-' and '.'"));
    }
    for (key, value) in
        [("src", &m.paths.src), ("include", &m.paths.include), ("tests", &m.paths.tests), ("build", &m.paths.build)]
    {
        if !is_plain_folder(value) {
            return Err(format!("paths.{key} = {value:?} must be a folder inside the project"));
        }
    }
    for lib in m.link.libs.iter().chain(&m.link.windows) {
        let ok = !lib.is_empty()
            && !lib.starts_with('-')
            && lib.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '.' | '-'));
        if !ok {
            return Err(format!("link library {lib:?} may only contain letters, digits, '_', '+', '.' and '-'"));
        }
    }
    Ok(())
}

impl Manifest {
    pub fn new(name: &str, lang: Lang, kind: Kind, standard: Option<&str>) -> Manifest {
        Manifest {
            project: Project {
                name: name.to_string(),
                version: default_version(),
                language: lang,
                standard: standard.unwrap_or(default_standard(lang)).to_string(),
                kind,
            },
            toolchain: Toolchain::default(),
            paths: default_paths(),
            link: Link::default(),
            dependencies: toml::Table::new(),
            dev_dependencies: toml::Table::new(),
        }
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let text = toml::to_string_pretty(self).map_err(|e| format!("{FILE}: {e}"))?;
        std::fs::write(dir.join(FILE), text).map_err(|e| format!("{FILE}: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_libraries_must_be_plain_names() {
        for bad in ["-Wl,-e,x", "a b", "", "x\u{1b}", "../x"] {
            let mut m = Manifest::new("demo", Lang::C, Kind::Bin, None);
            m.link.libs = vec![bad.to_string()];
            assert!(validate_names(&m).is_err(), "{bad:?}");
        }
        let mut m = Manifest::new("demo", Lang::C, Kind::Bin, None);
        m.link.libs = vec!["m".into(), "stdc++".into()];
        assert!(validate_names(&m).is_ok());
    }

    #[test]
    fn folder_error_does_not_echo_control_characters() {
        let mut m = Manifest::new("demo", Lang::C, Kind::Bin, None);
        m.paths.src = "a\u{1b}[31mb".to_string();
        let e = validate_names(&m).unwrap_err();
        assert!(!e.chars().any(char::is_control), "{e:?}");
    }

    fn temp(label: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("cforge_manifest_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn load_reads_minimal_manifest() {
        let d = temp("min");
        std::fs::write(d.join("cforge.toml"), "[project]\nname = \"hi\"\nlanguage = \"cpp\"\nkind = \"bin\"\n")
            .unwrap();
        let m = load(&d).unwrap();
        assert_eq!(m.project.name, "hi");
        assert_eq!(m.project.standard, "c++17");
        assert_eq!(m.paths.src, "src");
        assert_eq!(m.paths.tests, "tests");
    }

    #[test]
    fn save_then_load_round_trips() {
        let d = temp("rt");
        let m = Manifest::new("lib1", Lang::C, Kind::HeaderOnly, Some("c11"));
        m.save(&d).unwrap();
        let back = load(&d).unwrap();
        assert_eq!(back.project.name, "lib1");
        assert_eq!(back.project.kind, Kind::HeaderOnly);
        assert_eq!(back.project.standard, "c11");
        assert_eq!(back.project.language, Lang::C);
    }

    #[test]
    fn validate_standard_rejects_cpp99_listing_valid_ones() {
        let e = validate_standard(Lang::Cpp, "c++99").unwrap_err();
        assert!(e.contains("c++17") && e.contains("c++99"), "{e}");
    }

    #[test]
    fn c_standards_do_not_accept_cpp_values() {
        assert!(validate_standard(Lang::C, "c++17").is_err());
        assert!(validate_standard(Lang::C, "c23").is_ok());
        assert!(validate_standard(Lang::Cpp, "c17").is_err());
    }

    #[test]
    fn load_error_names_file_and_problem() {
        let d = temp("bad");
        std::fs::write(d.join("cforge.toml"), "this is = = not toml").unwrap();
        let e = load(&d).unwrap_err();
        assert!(e.starts_with("cforge.toml"), "{e}");
    }

    #[test]
    fn load_rejects_invalid_standard_in_file() {
        let d = temp("badstd");
        std::fs::write(
            d.join("cforge.toml"),
            "[project]\nname = \"x\"\nlanguage = \"cpp\"\nkind = \"bin\"\nstandard = \"c++99\"\n",
        )
        .unwrap();
        assert!(load(&d).unwrap_err().contains("c++99"));
    }

    #[test]
    fn unknown_dependencies_table_is_preserved_on_save() {
        let d = temp("deps");
        std::fs::write(
            d.join("cforge.toml"),
            "[project]\nname = \"x\"\nlanguage = \"c\"\nkind = \"bin\"\n[dependencies]\nzlib = { url = \"u\", sha256 = \"h\" }\n",
        )
        .unwrap();
        let m = load(&d).unwrap();
        m.save(&d).unwrap();
        let text = std::fs::read_to_string(d.join("cforge.toml")).unwrap();
        assert!(text.contains("zlib") && text.contains("sha256"), "{text}");
    }

    #[test]
    fn load_rejects_unsafe_paths_and_names() {
        for (field, value) in [
            ("build", "../outside"),
            ("build", "/abs/path"),
            ("build", ""),
            ("include", "-Ievil"),
            ("src", "a/../../b"),
            ("build", "./build"),
            ("build", "a\\nb"),
            ("tests", "/etc"),
        ] {
            let d = temp(&format!("path_{}", value.len() + field.len()));
            let text = "[project]\nname = \"x\"\nlanguage = \"c\"\nkind = \"bin\"\n[paths]\nsrc = \"src\"\ninclude = \"include\"\ntests = \"tests\"\nbuild = \"build\"\n"
            .to_string()
            .replace(&format!("{field} = \""), &format!("{field} = \"{value}\"\n#"));
            std::fs::write(d.join("cforge.toml"), text).unwrap();
            let e = load(&d).unwrap_err();
            assert!(e.contains("paths") && e.contains(field), "{field}={value:?}: {e}");
        }
        for bad in ["../x", "a/b", "-rf", "", ".", "..", "a b"] {
            let d = temp(&format!("name_{}", bad.len()));
            std::fs::write(
                d.join("cforge.toml"),
                format!("[project]\nname = \"{bad}\"\nlanguage = \"c\"\nkind = \"bin\"\n"),
            )
            .unwrap();
            assert!(load(&d).unwrap_err().contains("name"), "{bad:?} accepted");
        }
    }
}
