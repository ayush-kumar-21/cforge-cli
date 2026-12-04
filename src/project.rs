//! Starting projects (`new`, `init`), `info`, `generate` and `std`.
use crate::manifest::{self, Kind, Lang, Manifest};
use crate::platform;
use std::path::Path;

/// `c` or `cpp`; anything else is a usage error that says what is supported.
pub fn parse_lang(s: &str) -> Lang {
    Lang::parse(s).unwrap_or_else(|| {
        if matches!(s, "obj_c" | "obj_cpp" | "objc" | "objcpp") {
            crate::usage_error("Objective-C and Objective-C++ are not supported in this version; use c or cpp");
        }
        crate::usage_error(&format!("unknown language '{s}' (expected: c|cpp)"))
    })
}

fn sanitize_project_name(raw: &str) -> String {
    let s: String = raw.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
    if s.is_empty() {
        "project".to_string()
    } else {
        s
    }
}

/// The project name: the current directory's basename, sanitized. `new`
/// takes whatever the user typed (which may be a path like `/tmp/foo`), so
/// code that needs the real name asks here after entering the folder.
pub fn current_project_name() -> String {
    let cwd = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    let dir_name = cwd.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "project".to_string());
    sanitize_project_name(&dir_name)
}

/// The language of the sources already in `src/`, if they are all one.
fn detect_language(root: &Path, src: &str) -> Option<Lang> {
    let mut files = Vec::new();
    crate::build::walk_files(&root.join(src), &|_| true, &mut Default::default(), &mut files);
    let has = |lang: Lang| {
        files.iter().any(|f| match f.extension().and_then(|e| e.to_str()) {
            Some("c") => lang == Lang::C,
            Some("cpp" | "cc" | "cxx") => lang == Lang::Cpp,
            _ => false,
        })
    };
    match (has(Lang::C), has(Lang::Cpp)) {
        (true, false) => Some(Lang::C),
        (false, true) => Some(Lang::Cpp),
        _ => None,
    }
}

/// Writes cforge.toml and cforge.lock into the current folder, and makes the
/// source folders. `--std` (global flag) sets the standard.
fn write_project(lang: Option<Lang>, kind: Kind) {
    let root = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    if root.join("cforge.toml").exists() {
        println!("cforge.toml already exists; skipping.");
        return;
    }
    let lang = lang
        .or_else(|| detect_language(&root, "src"))
        .or_else(|| crate::templates::prompt_language().map(|l| parse_lang(&l)))
        .unwrap_or(Lang::Cpp);
    let std = crate::flags::get().std;
    if let Some(s) = &std {
        manifest::validate_standard(lang, s).unwrap_or_else(|e| crate::usage_error(&e));
    }
    let m = Manifest::new(&current_project_name(), lang, kind, std.as_deref());
    if !crate::flags::get().dry_run {
        m.save(&root).unwrap_or_else(|e| fail(&e));
        crate::lockfile::Lock::empty().save(&root).unwrap_or_else(|e| fail(&e));
    }
    for dir in [&m.paths.src, &m.paths.include] {
        platform::create_dir_all(Path::new(dir)).unwrap_or_else(|e| fail(&format!("could not create {dir}: {e}")));
    }
    platform::status(&format!(
        "Created cforge.toml ({}, {}) and the project folders.",
        lang.as_str(),
        m.project.standard
    ));
}

fn fail(msg: &str) -> ! {
    eprintln!("Error: {msg}");
    std::process::exit(1);
}

pub fn init(lang: Option<Lang>, kind: Kind) {
    write_project(lang, kind);
}

pub fn new_project(name: &str, lang: Option<Lang>, kind: Kind) {
    if name.is_empty() {
        crate::usage_error("new requires a project name");
    }
    platform::create_dir_all(Path::new(name))
        .unwrap_or_else(|e| fail(&format!("could not create directory '{name}': {e}")));
    // Under --dry-run create_dir_all was a no-op, so there is nothing to enter.
    if !crate::flags::get().dry_run {
        std::env::set_current_dir(name).unwrap_or_else(|e| fail(&format!("could not enter directory '{name}': {e}")));
    }
    crate::toolchain::ensure_compiler_selected();
    write_project(lang, kind);
}

fn load_here() -> Manifest {
    manifest::load(Path::new("."))
        .unwrap_or_else(|e| fail(&format!("{e}\n  Run 'cforge init' to start a project here.")))
}

pub fn info() {
    let m = load_here();
    let p = &m.project;
    println!("Project:   {} {}", p.name, p.version);
    println!("Language:  {} ({})", p.language.as_str(), p.standard);
    println!(
        "Kind:      {}",
        match p.kind {
            Kind::Bin => "bin",
            Kind::Lib => "lib",
            Kind::HeaderOnly => "header-only",
        }
    );
    let compiler = match p.language {
        Lang::C => platform::c_compiler(),
        Lang::Cpp => platform::cxx_compiler(),
    };
    println!("Compiler:  {compiler}");
    println!(
        "Folders:   src={} include={} tests={} build={}",
        m.paths.src, m.paths.include, m.paths.tests, m.paths.build
    );
    if m.dependencies.is_empty() {
        println!("Libraries: (none)");
    } else {
        println!("Libraries: {}", m.dependencies.keys().cloned().collect::<Vec<_>>().join(" "));
    }
}

/// One empty source file in the project's language.
pub fn generate(name: &str, lang: Option<Lang>) {
    if name.is_empty() {
        crate::usage_error("generate requires a name");
    }
    let m = load_here();
    if lang.is_some_and(|l| l != m.project.language) {
        crate::usage_error(&format!("this project is {}; a project has one language", m.project.language.as_str()));
    }
    let ext = if m.project.language == Lang::C { "c" } else { "cpp" };
    let file = Path::new(&m.paths.src).join(format!("{name}.{ext}"));
    if file.exists() {
        fail(&format!("{} already exists.", file.display()));
    }
    platform::create_dir_all(Path::new(&m.paths.src)).unwrap_or_else(|e| fail(&e.to_string()));
    platform::write_file(&file, "");
    platform::status(&format!("Created {}", file.display()));
}

/// Old `std set <c|cxx> <year|latest>` values, as a manifest standard.
fn standard_from_old(lang: Lang, key: &str, value: &str) -> Result<String, String> {
    let want = if lang == Lang::C { "c" } else { "cxx" };
    if key != want {
        return Err(format!("this project is {}; use '{want}' not '{key}'", lang.as_str()));
    }
    if value == "latest" {
        return Ok(manifest::valid_standards(lang).last().copied().unwrap_or("").to_string());
    }
    Ok(if lang == Lang::C { format!("c{value}") } else { format!("c++{value}") })
}

/// `std <value>`, `std set <c|cxx> <year>`, `std set --all latest`, `std list`.
pub fn std_cmd(args: &[String]) {
    let mut m = load_here();
    let lang = m.project.language;
    let compiler = if lang == Lang::C { platform::c_compiler() } else { platform::cxx_compiler() };
    let value = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] | ["list"] => {
            println!("Standards for {} (current: {}):", lang.as_str(), m.project.standard);
            for s in manifest::valid_standards(lang) {
                let ok =
                    platform::probe_std(&compiler, &format!("-std={s}"), if lang == Lang::C { "c" } else { "c++" });
                println!(
                    "  {s:<8} {}",
                    if ok {
                        "supported by ".to_string() + &compiler
                    } else {
                        "not supported by ".to_string() + &compiler
                    }
                );
            }
            return;
        }
        ["set", "--all", v] => standard_from_old(lang, if lang == Lang::C { "c" } else { "cxx" }, v),
        ["set", key, v] => standard_from_old(lang, key, v),
        [v] => Ok((*v).to_string()),
        _ => crate::usage_error("usage: cforge std <value> | cforge std list"),
    }
    .unwrap_or_else(|e| crate::usage_error(&e));
    manifest::validate_standard(lang, &value).unwrap_or_else(|e| crate::usage_error(&e));
    m.project.standard = value.clone();
    m.save(Path::new(".")).unwrap_or_else(|e| fail(&e));
    platform::status(&format!("Standard set to {value}."));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_std_set_values_map_to_manifest_standards() {
        assert_eq!(standard_from_old(Lang::Cpp, "cxx", "20").unwrap(), "c++20");
        assert_eq!(standard_from_old(Lang::C, "c", "11").unwrap(), "c11");
        assert_eq!(standard_from_old(Lang::Cpp, "cxx", "latest").unwrap(), "c++23");
        assert!(standard_from_old(Lang::Cpp, "c", "11").is_err());
    }

    #[test]
    fn language_is_detected_from_existing_sources() {
        platform::in_scratch_dir("detect", || {
            std::fs::create_dir_all("src").unwrap();
            assert_eq!(detect_language(Path::new("."), "src"), None);
            std::fs::write("src/a.c", "").unwrap();
            assert_eq!(detect_language(Path::new("."), "src"), Some(Lang::C));
            std::fs::write("src/b.cpp", "").unwrap();
            assert_eq!(detect_language(Path::new("."), "src"), None, "mixed is ambiguous");
        });
    }

    #[test]
    fn project_names_are_sanitized() {
        assert_eq!(sanitize_project_name("my app-1"), "my_app_1");
        assert_eq!(sanitize_project_name(""), "project");
    }
}
