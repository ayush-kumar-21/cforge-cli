//! `cforge migrate`: turns a project made by an older cforge (langs.txt,
//! libs.txt, toolchain.txt, .cforge.toml and a generated CMakeLists.txt)
//! into a cforge.toml project. Nothing is deleted.
use crate::manifest::{self, Kind, Lang, Manifest};
use std::fs;
use std::path::Path;

/// Text the old generator always wrote into the CMakeLists.txt it made; a
/// CMakeLists.txt without it was written by hand.
const GENERATED_MARKER: &str = ".cforge_config.cmake";

const OLD_FILES: &[&str] =
    &["CMakeLists.txt", ".cforge_config.cmake", "langs.txt", "libs.txt", "toolchain.txt", ".cforge.toml", "deps.lock"];

pub struct Migrated {
    /// Old files that cforge no longer reads and that can now be deleted.
    pub deletable: Vec<String>,
    /// Things that behave differently now and need a look.
    pub notes: Vec<String>,
}

fn lines(dir: &Path, file: &str) -> Vec<String> {
    fs::read_to_string(dir.join(file))
        .map(|s| s.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
        .unwrap_or_default()
}

/// `set(CMAKE_<var>_STANDARD 20)` -> "20".
fn cmake_standard(cmake: &str, var: &str) -> Option<String> {
    let key = format!("set(CMAKE_{var}_STANDARD ");
    let rest = &cmake[cmake.find(&key)? + key.len()..];
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    (!digits.is_empty()).then_some(digits)
}

pub fn migrate(dir: &Path) -> Result<Migrated, String> {
    if dir.join("cforge.toml").exists() {
        return Err("cforge.toml already exists; nothing to migrate".to_string());
    }
    let cmake = fs::read_to_string(dir.join("CMakeLists.txt")).ok();
    if cmake.as_deref().is_some_and(|t| !t.contains(GENERATED_MARKER)) {
        return Err("this project uses a hand-written CMakeLists.txt, which cforge no longer builds; \
                    cforge cannot convert it"
            .to_string());
    }
    let old: toml::Table =
        fs::read_to_string(dir.join(".cforge.toml")).ok().and_then(|t| t.parse().ok()).unwrap_or_default();
    // Checked as soon as it is read: the folder is walked before the manifest is.
    let old_path = |key: &str, default: &str| -> Result<String, String> {
        let v = old.get("paths").and_then(|p| p.get(key)).and_then(|v| v.as_str()).unwrap_or(default);
        if manifest::is_plain_folder(v) {
            Ok(v.to_string())
        } else {
            Err(format!(".cforge.toml: {key} = {v:?} must be a folder inside the project"))
        }
    };
    let (c_src, cpp_src) = (old_path("c_src", "src")?, old_path("cpp_src", "src")?);
    let (headers, tests, build) =
        (old_path("headers", "include")?, old_path("tests", "tests")?, old_path("build", "build")?);

    let langs = lines(dir, "langs.txt");
    if let Some(l) = langs.iter().find(|l| l.starts_with("obj")) {
        return Err(format!("{l} (Objective-C) is not supported in this version; cforge builds C and C++ for now"));
    }
    if langs.len() > 1 {
        return Err(format!(
            "langs.txt lists {}: a cforge.toml project has one language; remove one and run migrate again",
            langs.join(" ")
        ));
    }
    let lang = match langs.first().map(String::as_str) {
        Some("c") => Lang::C,
        Some("cpp") => Lang::Cpp,
        Some(other) => return Err(format!("langs.txt names an unknown language '{other}'")),
        None => crate::project::detect_language(dir, &cpp_src)
            .or_else(|| crate::project::detect_language(dir, &c_src))
            .ok_or("cannot tell the language: put 'c' or 'cpp' in langs.txt and run migrate again")?,
    };

    let mut notes = Vec::new();
    let mut m = Manifest::new(&crate::project::project_name_for(dir), lang, Kind::Bin, None);
    if let Some(n) = cmake.as_deref().and_then(|t| cmake_standard(t, if lang == Lang::C { "C" } else { "CXX" })) {
        let want = if lang == Lang::C { format!("c{n}") } else { format!("c++{n}") };
        if manifest::validate_standard(lang, &want).is_ok() {
            m.project.standard = want;
        } else {
            let best = manifest::valid_standards(lang).last().copied().unwrap_or("");
            notes.push(format!("the old standard {n} is not supported; using {best} (change it with 'cforge std')"));
            m.project.standard = best.to_string();
        }
    }
    m.paths.src = if lang == Lang::C { c_src } else { cpp_src };
    m.paths.include = headers;
    m.paths.tests = tests;
    m.paths.build = build;
    let libs = lines(dir, "libs.txt");
    for lib in &libs {
        let mut dep = toml::Table::new();
        dep.insert("system".into(), toml::Value::Boolean(true));
        m.dependencies.insert(lib.clone(), toml::Value::Table(dep));
    }
    if !libs.is_empty() {
        notes.push(format!(
            "libs.txt became system libraries ({}): cforge looks for them on this machine; review them, or use 'cforge add <name> --git/--url' to build one from source",
            libs.join(", ")
        ));
    }
    let project = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    for line in lines(dir, "toolchain.txt") {
        let Some((key, pin)) = line.split_once('=') else { continue };
        if !crate::toolchain::is_safe_pin(pin, &project) {
            notes.push(format!(
                "ignored the compiler pin '{pin}': it has arguments, is a relative path, or is inside the project"
            ));
        } else if key == "c" {
            m.toolchain.c = Some(pin.to_string());
        } else if key == "cpp" {
            m.toolchain.cxx = Some(pin.to_string());
        }
    }
    manifest::validate_names(&m)?;

    let mut sources = Vec::new();
    crate::build::walk_files(&dir.join(&m.paths.src), &|_| true, &mut Default::default(), &mut sources);
    let is_source = |f: &&std::path::PathBuf| {
        f.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e, "c" | "cpp" | "cc" | "cxx"))
    };
    if sources.iter().filter(is_source).count() > 1 {
        notes.push(format!(
            "every source file in {}/ is now one program; put extra programs in {}/bin/<name>.<ext>",
            m.paths.src, m.paths.src
        ));
    }
    if sources.iter().any(|f| f.file_name().is_some_and(|n| n == ".cforge_lib")) {
        notes.push("a library marked with .cforge_lib: set 'kind = \"lib\"' in cforge.toml".to_string());
    }

    m.save(dir)?;
    crate::lockfile::Lock::empty().save(dir)?;
    let deletable = OLD_FILES.iter().filter(|f| dir.join(f).exists()).map(|f| f.to_string()).collect();
    Ok(Migrated { deletable, notes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{self, Lang};
    use std::path::PathBuf;

    fn old_project(label: &str, files: &[(&str, &str)]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cforge_migrate_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src")).unwrap();
        for (f, body) in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        d
    }

    #[test]
    fn folder_error_does_not_echo_control_characters() {
        let d = old_project(
            "esc",
            &[(".cforge.toml", "[paths]\nc_src = \"a\\u001b[31mb\"\n"), ("CMakeLists.txt", GENERATED)],
        );
        let e = migrate(&d).err().unwrap();
        assert!(!e.chars().any(char::is_control), "{e:?}");
    }

    const GENERATED: &str = "set(CMAKE_CXX_STANDARD 20)\ninclude(.cforge_config.cmake)\n";

    #[test]
    fn migrates_cpp_project_with_libs() {
        let d = old_project(
            "cpp",
            &[
                ("CMakeLists.txt", GENERATED),
                ("langs.txt", "cpp\n"),
                ("libs.txt", "openssl\nsqlite3\n"),
                (".cforge.toml", "[paths]\ncpp_src = \"code\"\nheaders = \"inc\"\ntests = \"t\"\nbuild = \"out\"\n"),
                ("deps.lock", "x"),
            ],
        );
        let r = migrate(&d).unwrap();
        let m = manifest::load(&d).unwrap();
        assert_eq!(m.project.language, Lang::Cpp);
        assert_eq!(m.project.standard, "c++20");
        assert_eq!((m.paths.src.as_str(), m.paths.include.as_str()), ("code", "inc"));
        assert_eq!((m.paths.tests.as_str(), m.paths.build.as_str()), ("t", "out"));
        assert!(m.dependencies.contains_key("openssl") && m.dependencies.contains_key("sqlite3"));
        assert!(d.join("cforge.lock").exists());
        assert!(
            r.notes.iter().any(|n| n.contains("openssl") && n.contains("sqlite3") && n.contains("system")),
            "{:?}",
            r.notes
        );
        for f in ["CMakeLists.txt", "langs.txt", "libs.txt", ".cforge.toml", "deps.lock"] {
            assert!(r.deletable.contains(&f.to_string()), "{f} not listed");
            assert!(d.join(f).exists(), "{f} must not be deleted");
        }
    }

    #[test]
    fn two_languages_is_error_and_changes_nothing() {
        let d = old_project("two", &[("CMakeLists.txt", GENERATED), ("langs.txt", "c\ncpp\n")]);
        let e = migrate(&d).err().unwrap();
        assert!(e.contains("one language"), "{e}");
        assert!(!d.join("cforge.toml").exists() && !d.join("cforge.lock").exists());
    }

    #[test]
    fn objc_is_error() {
        let d = old_project("objc", &[("CMakeLists.txt", GENERATED), ("langs.txt", "obj_c\n")]);
        let e = migrate(&d).err().unwrap();
        assert!(e.contains("obj_c"), "{e}");
        assert!(!d.join("cforge.toml").exists());
    }

    #[test]
    fn handwritten_cmakelists_is_refused() {
        let d = old_project("hand", &[("CMakeLists.txt", "project(x)\nadd_executable(x src/main.c)\n")]);
        let e = migrate(&d).err().unwrap();
        assert!(e.contains("hand-written CMakeLists.txt"), "{e}");
        assert!(!d.join("cforge.toml").exists());
    }

    #[test]
    fn existing_manifest_is_not_overwritten() {
        let d = old_project("exists", &[("cforge.toml", "keep me"), ("langs.txt", "c\n")]);
        assert!(migrate(&d).err().unwrap().contains("already exists"));
        assert_eq!(std::fs::read_to_string(d.join("cforge.toml")).unwrap(), "keep me");
    }

    #[test]
    fn toolchain_pin_moves_to_manifest() {
        let d = old_project("pin", &[("langs.txt", "cpp\n"), ("toolchain.txt", "cpp=clang\nc=gcc\n")]);
        migrate(&d).unwrap();
        let m = manifest::load(&d).unwrap();
        assert_eq!(m.toolchain.cxx.as_deref(), Some("clang"));
        assert_eq!(m.toolchain.c.as_deref(), Some("gcc"));
    }

    #[test]
    fn unsafe_pin_is_dropped_with_a_note() {
        let d = old_project("evil", &[("langs.txt", "c\n"), ("toolchain.txt", "c=./evil\n")]);
        let r = migrate(&d).unwrap();
        assert_eq!(manifest::load(&d).unwrap().toolchain.c, None);
        assert!(r.notes.iter().any(|n| n.contains("./evil")), "{:?}", r.notes);
    }

    #[test]
    fn standard_beyond_the_supported_list_maps_to_the_highest() {
        let d = old_project(
            "std",
            &[("CMakeLists.txt", "set(CMAKE_CXX_STANDARD 26)\n.cforge_config.cmake\n"), ("langs.txt", "cpp\n")],
        );
        let r = migrate(&d).unwrap();
        assert_eq!(manifest::load(&d).unwrap().project.standard, "c++23");
        assert!(r.notes.iter().any(|n| n.contains("26")), "{:?}", r.notes);
    }

    #[test]
    fn language_comes_from_sources_when_langs_txt_is_missing() {
        let d = old_project("detect", &[("src/main.c", "int main(void){return 0;}")]);
        migrate(&d).unwrap();
        assert_eq!(manifest::load(&d).unwrap().project.language, Lang::C);
        let d = old_project("undetectable", &[]);
        assert!(migrate(&d).err().unwrap().contains("langs.txt"));
    }

    #[test]
    fn folders_from_the_old_config_are_checked_before_they_are_read() {
        // No langs.txt, so migrate would look in cpp_src to find the language.
        let d = old_project("evilpath", &[(".cforge.toml", "[paths]\ncpp_src = \"../../etc\"\n")]);
        let e = migrate(&d).err().unwrap();
        assert!(e.contains("cpp_src") && e.contains("inside the project"), "{e}");
        assert!(!d.join("cforge.toml").exists());
    }
}
