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

/// A folder name as a project name: letters, digits, '_', '-' and '.' stay
/// (so `my-app` is a fine name); anything else becomes '_', and a leading
/// '-' or '.' is dropped.
fn sanitize_project_name(raw: &str) -> String {
    let s: String =
        raw.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') { c } else { '_' }).collect();
    let s = s.trim_start_matches(['-', '.']).to_string();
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
    project_name_for(&std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf()))
}

/// The project name for the folder `dir`: its basename, sanitized.
pub fn project_name_for(dir: &Path) -> String {
    let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let dir_name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "project".to_string());
    sanitize_project_name(&dir_name)
}

/// The language of the sources already in `src/`, if they are all one.
pub fn detect_language(root: &Path, src: &str) -> Option<Lang> {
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

/// The manifest for a new project; the standard is checked against the language.
fn make_manifest(name: &str, lang: Lang, kind: Kind, std: Option<&str>) -> Result<Manifest, String> {
    if let Some(s) = std {
        manifest::validate_standard(lang, s)?;
    }
    Ok(Manifest::new(name, lang, kind, std))
}

/// Writes cforge.toml and cforge.lock into the current folder, and makes the
/// source folders.
fn write_project(lang: Option<Lang>, kind: Kind, std: Option<&str>) {
    let root = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    if root.join("cforge.toml").exists() {
        println!("cforge.toml already exists; skipping.");
        return;
    }
    let lang = lang
        .or_else(|| detect_language(&root, "src"))
        .or_else(|| crate::templates::prompt_language().map(|l| parse_lang(&l)))
        .unwrap_or(Lang::Cpp);
    let m = make_manifest(&current_project_name(), lang, kind, std).unwrap_or_else(|e| crate::usage_error(&e));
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

pub fn init(lang: Option<Lang>, kind: Kind, std: Option<&str>) {
    write_project(lang, kind, std);
}

pub fn new_project(name: &str, lang: Option<Lang>, kind: Kind, std: Option<&str>) {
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
    write_project(lang, kind, std);
}

#[derive(Debug, PartialEq, Eq)]
pub enum GitOutcome {
    Created,
    AlreadyInRepo,
    GitMissing,
}

/// The .gitignore line for the build folder: anchored to the project, with
/// every character git would read as pattern syntax escaped, so it names this
/// folder and nothing else. A name that cannot be written safely is an error.
fn gitignore_line(build: &str) -> Result<String, String> {
    if build.is_empty() || build.chars().any(char::is_control) {
        return Err(format!("the build folder {build:?} cannot be written to a .gitignore"));
    }
    let escaped: String =
        build.chars().flat_map(|c| if "\\*?[]!# ".contains(c) { vec!['\\', c] } else { vec![c] }).collect();
    Ok(format!("/{escaped}/\n"))
}

/// `git init` in `dir` plus a .gitignore that lists the build folder. Nothing is
/// created when `dir` is already inside a repository (no nested repos), and
/// an existing .gitignore is never overwritten.
pub fn git_init(dir: &Path, build: &str) -> Result<GitOutcome, String> {
    use std::process::Command;
    if !platform::command_exists("git") {
        return Ok(GitOutcome::GitMissing);
    }
    let ignore = gitignore_line(build)?; // before anything is created
    let inside = Command::new("git").args(["rev-parse", "--is-inside-work-tree"]).current_dir(dir).output();
    // Any successful answer ("true", or "false" inside a .git folder or a bare
    // repo) means a repository is already here. A failure is what a folder
    // outside every repository gives, so it falls through to `git init`.
    if inside.is_ok_and(|o| o.status.success()) {
        return Ok(GitOutcome::AlreadyInRepo);
    }
    let out =
        Command::new("git").arg("init").current_dir(dir).output().map_err(|e| format!("could not run git: {e}"))?;
    if !out.status.success() {
        return Err(format!("git init failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    platform::write_new(&dir.join(".gitignore"), &ignore);
    Ok(GitOutcome::Created)
}

/// What `new --git` / `init --git` do once the project exists.
pub fn start_repository() {
    let build = manifest::load(Path::new(".")).map(|m| m.paths.build).unwrap_or_else(|_| "build".to_string());
    if crate::flags::get().dry_run {
        println!("+ git init");
        return;
    }
    match git_init(Path::new("."), &build) {
        Ok(GitOutcome::Created) => platform::status("Created a git repository and a .gitignore."),
        Ok(GitOutcome::AlreadyInRepo) => platform::status("Already inside a git repository; not creating another."),
        Ok(GitOutcome::GitMissing) => platform::status("git is not installed, so no repository was created."),
        Err(e) => fail(&e),
    }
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
            Kind::Shared => "shared",
            Kind::HeaderOnly => "header-only",
        }
    );
    let compiler = match (&m.toolchain.managed, p.language) {
        (Some(spec), _) => format!(
            "{spec} ({}, managed by cforge{})",
            crate::zig::scope_of(&m.toolchain).as_str(),
            if crate::zig::command_for(&m).is_some_and(|c| c.is_ok()) { "" } else { "; installed by the next build" }
        ),
        (None, Lang::C) => platform::c_compiler(),
        (None, Lang::Cpp) => platform::cxx_compiler(),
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

/// `generate`'s file name: snake_case like the scaffolded files, and never a
/// path (`../x` or `a/b` cannot leave `src/`).
fn generated_file_name(name: &str, lang: Lang) -> String {
    format!("{}.{}", crate::templates::ident(name), if lang == Lang::C { "c" } else { "cpp" })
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
    let file = Path::new(&m.paths.src).join(generated_file_name(name, m.project.language));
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
    let compiler = match crate::zig::command_for(&m) {
        Some(Ok(c)) => c,
        _ if lang == Lang::C => platform::c_compiler(),
        _ => platform::cxx_compiler(),
    };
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
        assert_eq!(sanitize_project_name("my app-1"), "my_app-1");
        assert_eq!(sanitize_project_name("-.hidden"), "hidden");
        assert_eq!(sanitize_project_name("my-app.v2"), "my-app.v2");
        assert_eq!(sanitize_project_name(""), "project");
    }

    #[test]
    fn new_with_std_writes_it_to_manifest() {
        let m = make_manifest("x", Lang::Cpp, Kind::Bin, Some("c++20")).unwrap();
        assert_eq!(m.project.standard, "c++20");
        assert_eq!(make_manifest("x", Lang::C, Kind::Bin, None).unwrap().project.standard, "c17");
    }

    #[test]
    fn new_rejects_invalid_std() {
        let e = make_manifest("x", Lang::Cpp, Kind::Bin, Some("c++99")).unwrap_err();
        assert!(e.contains("c++17"), "{e}");
        assert!(make_manifest("x", Lang::C, Kind::Bin, Some("c++17")).is_err());
    }

    #[test]
    fn init_does_not_overwrite_an_existing_manifest() {
        platform::in_scratch_dir("init_twice", || {
            write_project(Some(Lang::C), Kind::Bin, Some("c11"));
            let first = std::fs::read_to_string("cforge.toml").unwrap();
            write_project(Some(Lang::Cpp), Kind::Lib, None);
            assert_eq!(std::fs::read_to_string("cforge.toml").unwrap(), first);
        });
    }

    #[test]
    fn creating_a_project_makes_no_git_repo() {
        platform::in_scratch_dir("nogit", || {
            write_project(Some(Lang::C), Kind::Bin, None);
            assert!(Path::new("cforge.toml").exists() && Path::new("cforge.lock").exists());
            assert!(!Path::new(".git").exists());
        });
    }

    #[test]
    fn git_init_creates_repo_and_gitignore() {
        if !platform::command_exists("git") {
            return;
        }
        platform::in_scratch_dir("gitinit", || {
            assert_eq!(git_init(Path::new("."), "build").unwrap(), GitOutcome::Created);
            assert!(Path::new(".git").exists());
            assert_eq!(std::fs::read_to_string(".gitignore").unwrap(), "/build/\n");
        });
    }

    #[test]
    fn git_init_inside_repo_does_not_nest() {
        if !platform::command_exists("git") {
            return;
        }
        platform::in_scratch_dir("gitnest", || {
            git_init(Path::new("."), "build").unwrap();
            std::fs::create_dir_all("sub").unwrap();
            assert_eq!(git_init(Path::new("sub"), "build").unwrap(), GitOutcome::AlreadyInRepo);
            assert!(!Path::new("sub/.git").exists() && !Path::new("sub/.gitignore").exists());
        });
    }

    #[test]
    fn git_init_keeps_an_existing_gitignore() {
        if !platform::command_exists("git") {
            return;
        }
        platform::in_scratch_dir("gitkeep", || {
            std::fs::write(".gitignore", "mine\n").unwrap();
            git_init(Path::new("."), "build").unwrap();
            assert_eq!(std::fs::read_to_string(".gitignore").unwrap(), "mine\n");
        });
    }

    #[test]
    fn git_init_inside_a_git_folder_does_not_nest() {
        if !platform::command_exists("git") {
            return;
        }
        platform::in_scratch_dir("gitinside", || {
            git_init(Path::new("."), "build").unwrap();
            // Inside .git, rev-parse succeeds but prints "false".
            assert_eq!(git_init(Path::new(".git"), "build").unwrap(), GitOutcome::AlreadyInRepo);
            assert!(!Path::new(".git/.git").exists());
        });
    }

    #[test]
    fn the_build_folder_is_written_to_gitignore_literally() {
        assert_eq!(gitignore_line("build").unwrap(), "/build/\n");
        assert_eq!(gitignore_line("out/debug").unwrap(), "/out/debug/\n");
        // Characters git would read as syntax are escaped, so the line still
        // names exactly this folder and nothing else.
        assert_eq!(gitignore_line("!src").unwrap(), "/\\!src/\n");
        assert_eq!(gitignore_line("#c").unwrap(), "/\\#c/\n");
        assert_eq!(gitignore_line("a b*[x]?").unwrap(), "/a\\ b\\*\\[x\\]\\?/\n");
        for bad in ["", "x\n!src", "a\rb"] {
            assert!(gitignore_line(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn git_init_with_an_unusable_build_name_makes_no_repo() {
        if !platform::command_exists("git") {
            return;
        }
        platform::in_scratch_dir("gitbad", || {
            assert!(git_init(Path::new("."), "x\n!src").is_err());
            assert!(!Path::new(".git").exists(), "nothing should be created for an unusable name");
        });
    }

    #[test]
    fn generated_files_are_snake_case_and_stay_inside_src() {
        assert_eq!(generated_file_name("MyThing", Lang::Cpp), "my_thing.cpp");
        assert_eq!(generated_file_name("my-thing", Lang::C), "my_thing.c");
        let evil = generated_file_name("../../etc/x", Lang::C);
        assert!(!evil.contains('/') && !evil.contains(".."), "{evil}");
    }
}
