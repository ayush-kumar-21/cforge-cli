use crate::config::Config;
use crate::platform::{
    self, command_exists, ensure_cmake, ensure_ninja, ensure_pkg_manager, ensure_vcpkg, install_pkg, os, vcpkg_exe,
    vcpkg_root, vcpkg_toolchain_file, vcpkg_triplet, Os, PkgManager,
};
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone)]
pub struct TargetFile {
    pub path: std::path::PathBuf,
    pub suffix: &'static str,
    /// True for a directory of files linked into one executable (see
    /// cmake.rs's `add_lang_apps`) — its CMake target name is the
    /// directory name itself, not `<name>_<suffix>` like a standalone
    /// single-file target.
    pub is_app: bool,
}

/// (source directory, file extension, target-name suffix) per language.
type LangDirs = Vec<(String, &'static str, &'static str)>;

#[derive(Debug)]
pub enum ResolvedTarget {
    Found(TargetFile),
    NotFound,
    Ambiguous(Vec<std::path::PathBuf>),
}

/// Per-language (directory, file extension, target-name suffix) triples,
/// used by file resolution, app-directory resolution, and whole-project
/// discovery below.
///
/// Directories come from `.cforge.toml`, not the `C`/`CPP`/... defaults:
/// every other consumer of a source path (template scaffolding, the
/// generated CMakeLists, `cforge info`) already honors the config, so
/// hardcoding them here meant a project with a custom layout discovered
/// its targets via the configured paths and then failed to resolve a
/// single one — `cforge build` built nothing and said nothing.
fn lang_dirs() -> LangDirs {
    lang_dirs_in(Path::new("."))
}

/// The `.cforge.toml` consulted is `base`'s, not the process working
/// directory's. `resolve_target_in` exists precisely so a caller can name
/// its own root; reading config from cwd while resolving paths under
/// `base` is how a function documented as cwd-independent quietly stops
/// being cwd-independent.
fn lang_dirs_in(base: &Path) -> LangDirs {
    let cfg = Config::load_from(base);
    let mut dirs = vec![(cfg.src_dir("c").to_string(), "c", "c"), (cfg.src_dir("cpp").to_string(), "cpp", "cpp")];
    if crate::project::objc_capable_platform() {
        dirs.push((cfg.src_dir("obj_c").to_string(), "m", "objc"));
        dirs.push((cfg.src_dir("obj_cpp").to_string(), "mm", "objcpp"));
    }
    dirs
}

fn dir_contains_ext(dir: &Path, ext: &str) -> bool {
    fs::read_dir(dir)
        .map(|entries| entries.flatten().any(|e| e.path().extension().and_then(|x| x.to_str()) == Some(ext)))
        .unwrap_or(false)
}

/// Checks `<base>/C/<name>.c`, `<base>/CPP/<name>.cpp`,
/// and (macOS/Linux only) `<base>/Obj_C/<name>.m`, `<base>/Obj_CPP/<name>.mm`
/// — a standalone single-file target — as well as `<base>/C/<name>/`,
/// `<base>/CPP/<name>/`, etc. — a directory of same-language files linked
/// into one app-style executable (see cmake.rs's `add_lang_apps`). Takes
/// `base` as a parameter (rather than always using ".") so tests can point
/// it at a scratch directory instead of racing on process cwd.
///
/// If `name` itself carries one of those extensions (e.g. "creditCard.c"),
/// that's a direct pointer to a single file/language — checked on its own
/// without touching the other directories, so it can never come back
/// Ambiguous. This is the only way to build/run one half of two files that
/// share a base name across languages (`C/creditCard.c` and
/// `CPP/creditCard.cpp`), since the bare name is genuinely ambiguous
/// between them.
pub fn resolve_target_in(base: &Path, name: &str) -> ResolvedTarget {
    resolve_with(base, &lang_dirs_in(base), name)
}

/// Resolution against an already-computed `dirs`. `discover_all_targets`
/// resolves every name it discovers, and rebuilding `dirs` inside each
/// call re-read and re-parsed `.cforge.toml` once per target — for a value
/// that cannot change mid-scan.
fn resolve_with(base: &Path, dirs: &LangDirs, name: &str) -> ResolvedTarget {
    let name_path = Path::new(name);
    if let (Some(stem), Some(ext)) =
        (name_path.file_stem().and_then(|s| s.to_str()), name_path.extension().and_then(|e| e.to_str()))
    {
        let qualified = dirs.iter().find(|(_, e, _)| *e == ext);
        if let Some((dir, _, suffix)) = qualified {
            let path = base.join(dir).join(format!("{stem}.{ext}"));
            return if path.is_file() {
                ResolvedTarget::Found(TargetFile { path, suffix, is_app: false })
            } else {
                ResolvedTarget::NotFound
            };
        }
    }

    let mut found: Vec<TargetFile> = Vec::new();
    for (dir, ext, suffix) in dirs {
        let file = base.join(dir).join(format!("{name}.{ext}"));
        if file.is_file() {
            found.push(TargetFile { path: file, suffix, is_app: false });
        }
        let app_dir = base.join(dir).join(name);
        if app_dir.is_dir() && dir_contains_ext(&app_dir, ext) {
            found.push(TargetFile { path: app_dir, suffix, is_app: true });
        }
    }

    // Folders under tests/ are test programs, if this CMakeLists.txt builds
    // them.
    let test_dir = base.join(&Config::load_from(base).paths.tests).join(name);
    if builds_tests_dir(base) && test_dir.is_dir() {
        if let Some((_, _, suffix)) = dirs.iter().find(|(_, ext, _)| dir_contains_ext(&test_dir, ext)) {
            found.push(TargetFile { path: test_dir, suffix, is_app: true });
        }
    }

    match found.len() {
        0 => ResolvedTarget::NotFound,
        1 => ResolvedTarget::Found(found.into_iter().next().unwrap()),
        _ => ResolvedTarget::Ambiguous(found.into_iter().map(|t| t.path).collect()),
    }
}

fn builds_tests_dir(base: &Path) -> bool {
    fs::read_to_string(base.join("CMakeLists.txt")).is_ok_and(|s| crate::cmake::supports_tests_dir(&s))
}

/// Names of the folders directly under tests/ that hold sources, or nothing
/// when this project's CMakeLists.txt doesn't build them.
fn test_folder_names(base: &Path, dirs: &LangDirs) -> Vec<String> {
    if !builds_tests_dir(base) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(base.join(&Config::load_from(base).paths.tests)) else { return Vec::new() };
    entries
        .flatten()
        .filter(|e| dirs.iter().any(|(_, ext, _)| dir_contains_ext(&e.path(), ext)))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect()
}

/// An app folder in src/ and a test folder with one name would be two CMake
/// targets with one name. Returns the first such pair.
fn clashing_test_folders(base: &Path) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let dirs = lang_dirs_in(base);
    let tests = base.join(Config::load_from(base).paths.tests);
    test_folder_names(base, &dirs).into_iter().find_map(|name| {
        dirs.iter()
            .map(|(dir, ext, _)| (base.join(dir).join(&name), ext))
            .find(|(app, ext)| dir_contains_ext(app, ext))
            .map(|(app, _)| (app, tests.join(&name)))
    })
}

pub fn resolve_target(name: &str) -> ResolvedTarget {
    resolve_target_in(Path::new("."), name)
}

#[cfg(test)]
mod resolve_tests {
    use super::*;
    use std::fs;

    fn scratch_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("cforge_test_{label}_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn finds_single_match() {
        let base = scratch_dir("single");
        fs::create_dir_all(base.join("src")).unwrap();
        fs::write(base.join("src").join("foo.c"), "").unwrap();
        match resolve_target_in(&base, "foo") {
            ResolvedTarget::Found(t) => assert_eq!(t.suffix, "c"),
            other => panic!("expected Found, got {other:?}"),
        }
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn reports_ambiguous_matches() {
        // c_src and cpp_src both default to "src" now (a project is one
        // language), so this needs an explicit config pointing them at two
        // different directories to even construct the scenario it's
        // testing — the same-name-in-two-language-dirs case can't happen
        // on the default config anymore.
        let base = scratch_dir("ambiguous");
        fs::write(base.join(".cforge.toml"), "[paths]\nc_src = \"C\"\ncpp_src = \"CPP\"\n").unwrap();
        fs::create_dir_all(base.join("C")).unwrap();
        fs::create_dir_all(base.join("CPP")).unwrap();
        fs::write(base.join("C").join("foo.c"), "").unwrap();
        fs::write(base.join("CPP").join("foo.cpp"), "").unwrap();
        match resolve_target_in(&base, "foo") {
            ResolvedTarget::Ambiguous(paths) => assert_eq!(paths.len(), 2),
            other => panic!("expected Ambiguous, got {other:?}"),
        }
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn reports_not_found() {
        let base = scratch_dir("notfound");
        match resolve_target_in(&base, "nope") {
            ResolvedTarget::NotFound => {}
            other => panic!("expected NotFound, got {other:?}"),
        }
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn finds_app_directory_as_one_target() {
        let base = scratch_dir("app");
        fs::create_dir_all(base.join("src").join("mygame")).unwrap();
        fs::write(base.join("src").join("mygame").join("main.cpp"), "").unwrap();
        fs::write(base.join("src").join("mygame").join("Player.cpp"), "").unwrap();
        match resolve_target_in(&base, "mygame") {
            ResolvedTarget::Found(t) => {
                assert!(t.is_app);
                assert_eq!(t.suffix, "cpp");
                assert_eq!(t.path, base.join("src").join("mygame"));
            }
            other => panic!("expected Found (app), got {other:?}"),
        }
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn finds_test_folders_only_when_cmakelists_builds_them() {
        let base = scratch_dir("testsdir");
        fs::create_dir_all(base.join("tests/demo_test")).unwrap();
        fs::write(base.join("tests/demo_test/test_main.cpp"), "").unwrap();

        // An older project's tests/ folder is its own business.
        assert!(matches!(resolve_target_in(&base, "demo_test"), ResolvedTarget::NotFound));

        fs::write(base.join("CMakeLists.txt"), "set(CFORGE_TESTS tests)").unwrap();
        match resolve_target_in(&base, "demo_test") {
            ResolvedTarget::Found(t) => {
                assert!(t.is_app);
                assert_eq!(t.path, base.join("tests").join("demo_test"));
            }
            other => panic!("expected Found, got {other:?}"),
        }
        assert!(clashing_test_folders(&base).is_none());

        fs::create_dir_all(base.join("src/demo_test")).unwrap();
        fs::write(base.join("src/demo_test/test_main.cpp"), "").unwrap();
        match resolve_target_in(&base, "demo_test") {
            ResolvedTarget::Ambiguous(paths) => assert_eq!(paths.len(), 2),
            other => panic!("expected Ambiguous, got {other:?}"),
        }
        assert_eq!(
            clashing_test_folders(&base),
            Some((base.join("src").join("demo_test"), base.join("tests").join("demo_test")))
        );
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn empty_directory_is_not_an_app_target() {
        let base = scratch_dir("emptyapp");
        fs::create_dir_all(base.join("src").join("notanapp")).unwrap();
        match resolve_target_in(&base, "notanapp") {
            ResolvedTarget::NotFound => {}
            other => panic!("expected NotFound, got {other:?}"),
        }
        fs::remove_dir_all(&base).unwrap();
    }

    /// `resolve_target_in` takes `base` so it never depends on the process
    /// working directory — that includes which `.cforge.toml` it reads.
    /// This test runs with cwd left wherever cargo put it (deliberately
    /// *not* inside the scratch dir) and puts the sources somewhere only
    /// `base`'s own config names, so it fails if resolution consults the
    /// cwd's config instead.
    #[test]
    fn resolution_uses_the_config_belonging_to_base_not_the_cwd() {
        let base = scratch_dir("basecfg");
        fs::write(base.join(".cforge.toml"), "[paths]\nc_src = \"sources\"\n").unwrap();
        fs::create_dir_all(base.join("sources")).unwrap();
        fs::write(base.join("sources").join("foo.c"), "").unwrap();

        match resolve_target_in(&base, "foo") {
            ResolvedTarget::Found(t) => assert_eq!(t.path, base.join("sources").join("foo.c")),
            other => panic!("expected Found under base's configured c_src, got {other:?}"),
        }
        // The extension-qualified path takes a different branch; it must
        // honour the same config.
        match resolve_target_in(&base, "foo.c") {
            ResolvedTarget::Found(t) => assert_eq!(t.path, base.join("sources").join("foo.c")),
            other => panic!("expected Found for the qualified name, got {other:?}"),
        }
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn extension_qualified_name_still_resolves_standalone_file() {
        // Needs two distinct language directories to be a meaningful test
        // of extension-qualification at all -- see reports_ambiguous_matches.
        let base = scratch_dir("qualified");
        fs::write(base.join(".cforge.toml"), "[paths]\nc_src = \"C\"\ncpp_src = \"CPP\"\n").unwrap();
        fs::create_dir_all(base.join("C")).unwrap();
        fs::create_dir_all(base.join("CPP")).unwrap();
        fs::write(base.join("C").join("foo.c"), "").unwrap();
        fs::write(base.join("CPP").join("foo.cpp"), "").unwrap();
        match resolve_target_in(&base, "foo.c") {
            ResolvedTarget::Found(t) => {
                assert!(!t.is_app);
                assert_eq!(t.suffix, "c");
            }
            other => panic!("expected Found, got {other:?}"),
        }
        fs::remove_dir_all(&base).unwrap();
    }
}

fn read_libs() -> Vec<String> {
    fs::read_to_string("libs.txt")
        .map(|s| s.lines().filter(|l| !l.is_empty()).map(|l| l.to_string()).collect())
        .unwrap_or_default()
}

fn configure_extra_args() -> Vec<String> {
    // Always exported, so `compdb` and editors need no separate setup.
    let mut args = vec!["-DCMAKE_EXPORT_COMPILE_COMMANDS=ON".to_string()];
    if os() == Os::Windows {
        args.push("-G".to_string());
        args.push("Ninja".to_string());
        if !read_libs().is_empty() {
            args.push(format!("-DCMAKE_TOOLCHAIN_FILE={}", vcpkg_toolchain_file().display()));
        }
    }
    for (var, compiler) in
        [("CMAKE_C_COMPILER", platform::c_compiler()), ("CMAKE_CXX_COMPILER", platform::cxx_compiler())]
    {
        // A $CC like "ccache gcc" is a command line, not a program. CMake
        // splits that itself when it reads the variable, so leave it alone.
        if command_exists(&compiler) || Path::new(&compiler).is_file() {
            args.push(format!("-D{var}={compiler}"));
        }
    }
    args
}

/// CMakeLists.txt resolves every `libs.txt` entry via `pkg_check_modules`
/// (pkg-config), on every platform including Windows — even though
/// `add_library` installs Windows libraries through vcpkg, not a
/// pkg-config-aware manager. vcpkg *does* emit `.pc` files for many (not
/// all) ports, so pointing PKG_CONFIG_PATH at vcpkg's install tree makes
/// those resolve the same way Homebrew's do on macOS. A port that doesn't
/// ship a `.pc` file has no generic fix here — vcpkg's CMake integration
/// for those needs a per-package `find_package()`/target name, which a
/// name-only `add <lib>` wrapper can't guess.
fn extra_pkg_config_path() -> Option<String> {
    if read_libs().is_empty() {
        return None;
    }
    let dirs: Vec<String> = match os() {
        Os::Macos if command_exists("brew") => {
            let out = Command::new("brew").arg("--prefix").output().ok()?;
            let prefix = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let opt = Path::new(&prefix).join("opt");
            fs::read_dir(&opt)
                .map(|entries| {
                    entries
                        .flatten()
                        .filter_map(|e| {
                            let pkgconfig = e.path().join("lib").join("pkgconfig");
                            pkgconfig.is_dir().then(|| pkgconfig.to_string_lossy().to_string())
                        })
                        .collect()
                })
                .unwrap_or_default()
        }
        Os::Windows => {
            let pkgconfig = vcpkg_root().join("installed").join(vcpkg_triplet()).join("lib").join("pkgconfig");
            if pkgconfig.is_dir() {
                vec![pkgconfig.to_string_lossy().to_string()]
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    };
    if dirs.is_empty() {
        return None;
    }
    let sep = if os() == Os::Windows { ";" } else { ":" };
    let existing = std::env::var("PKG_CONFIG_PATH").unwrap_or_default();
    Some(format!("{}{sep}{existing}", dirs.join(sep)))
}

/// pkg-config itself isn't part of a bare Windows/winget install; vcpkg
/// ships `pkgconf` (a pkg-config-compatible implementation) as an
/// installable port, so bootstrap it there when libraries are in use.
fn ensure_pkg_config_windows() {
    if command_exists("pkg-config") || command_exists("pkgconf") {
        return;
    }
    println!("pkg-config not found; installing pkgconf via vcpkg...");
    Command::new(vcpkg_exe()).args(["install", "pkgconf"]).status().ok();
}

/// Currently enabled languages: an empty/absent `langs.txt` means "all
/// platform-supported languages", matching the convention `project.rs`
/// already uses for `lang remove`/`lang list`/`info`.
fn enabled_langs() -> Vec<String> {
    let current = crate::project::read_langs_file();
    if current.is_empty() {
        crate::project::all_langs().iter().map(|s| s.to_string()).collect()
    } else {
        current
    }
}

fn discover_all_targets() -> Vec<TargetFile> {
    let mut names = std::collections::BTreeSet::new();
    let enabled = enabled_langs();

    // Same (dir, ext, suffix) source of truth `resolve_target` uses, so a
    // name discovered here always resolves there. Computed once and reused
    // for every resolution below, rather than re-reading .cforge.toml per
    // discovered target.
    let base = Path::new(".");
    let dirs = lang_dirs_in(base);
    for (dir, ext, suffix) in &dirs {
        if !enabled.iter().any(|l| l == suffix_to_lang(suffix)) {
            continue;
        }
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                // A subdirectory containing at least one matching-extension
                // file is an app target (cmake.rs's add_lang_apps); its
                // name goes through the same resolve_target() call below
                // as a standalone file's stem would.
                if path.is_dir() {
                    if let Some(dir_name) = path.file_name().and_then(|s| s.to_str()) {
                        if dir_contains_ext(&path, ext) {
                            names.insert(dir_name.to_string());
                        }
                    }
                    continue;
                }
                if path.extension().and_then(|e| e.to_str()) == Some(ext) {
                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        // *_ffi.cpp (from `cforge new --ffi rust`) builds as a
                        // SHARED library in CMakeLists.txt, not an executable —
                        // see cmake.rs's FFI_CPP_FILES handling. It has no
                        // main() and no "<name>_ffi_cpp" executable target
                        // exists, so treating it as a normal build target here
                        // would just fail with "no rule to make target".
                        if stem.ends_with("_ffi") {
                            continue;
                        }
                        names.insert(stem.to_string());
                    }
                }
            }
        }
    }
    names.extend(test_folder_names(base, &dirs));
    names
        .into_iter()
        .filter_map(|name| match resolve_with(base, &dirs, &name) {
            ResolvedTarget::Found(t) => Some(t),
            ResolvedTarget::NotFound => None,
            // Two files sharing a base name across languages (e.g.
            // C/creditCard.c and CPP/creditCard.cpp) can't both become a
            // plain `creditCard` target. CMake's `all` still builds both,
            // so only say how to name one of them.
            ResolvedTarget::Ambiguous(paths) => {
                let list = paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
                eprintln!("warning: '{name}' is ambiguous ({list}) — to build or run just one, add the extension, e.g. 'cforge run {name}.c'.");
                None
            }
        })
        .collect()
}

/// Maps a `TargetFile::suffix` (as produced by `resolve_target_in`, e.g.
/// "objc") to the language name used in langs.txt / `cforge lang` (e.g.
/// "obj_c") — the two are spelled differently.
fn suffix_to_lang(suffix: &str) -> &str {
    match suffix {
        "objc" => "obj_c",
        "objcpp" => "obj_cpp",
        other => other,
    }
}

fn resolve_or_die(name: &str) -> TargetFile {
    match resolve_target(name) {
        ResolvedTarget::Found(t) => {
            let lang = suffix_to_lang(t.suffix);
            if !enabled_langs().iter().any(|l| l == lang) {
                eprintln!(
                    "Error: language '{lang}' is not enabled for this project — run 'cforge lang add {lang}' first."
                );
                std::process::exit(1);
            }
            t
        }
        ResolvedTarget::NotFound => {
            // Built from lang_dirs() rather than a hardcoded "C/, CPP/"
            // list, so a project with configured source paths is told
            // where cforge actually looked.
            let looked: Vec<String> =
                lang_dirs().iter().map(|(dir, ext, _)| format!("{dir}/{name}.{ext} or {dir}/{name}/")).collect();
            eprintln!(
                "Error: no source file or app directory found for target '{name}' (looked for {}).",
                looked.join(", ")
            );
            std::process::exit(1);
        }
        ResolvedTarget::Ambiguous(paths) => {
            let list = paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
            crate::usage_error(&format!(
                "'{name}' is ambiguous: found {list} — disambiguate with the extension, e.g. 'cforge build {name}.c' or 'cforge build {name}.cpp'"
            ));
        }
    }
}

const FINGERPRINT_FILE: &str = ".cforge-fingerprint";

/// Every file under `dir`, descending into the folders `enter` accepts.
/// `visited` holds resolved folder paths so symlink loops end: symlinked
/// source folders are still followed, but each real folder only once.
pub fn walk_files(
    dir: &Path,
    enter: &dyn Fn(&Path) -> bool,
    visited: &mut std::collections::HashSet<std::path::PathBuf>,
    out: &mut Vec<std::path::PathBuf>,
) {
    if !fs::canonicalize(dir).is_ok_and(|real| visited.insert(real)) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    // Sorted so that which of two links to one folder wins never varies.
    paths.sort();
    for path in paths {
        if path.is_dir() {
            if enter(&path) {
                walk_files(&path, enter, visited, out);
            }
        } else {
            out.push(path);
        }
    }
}

/// Hash of everything that can change what CMake's setup step produces:
/// its arguments, the project's settings files, and which source files
/// exist. The file list matters because a CMakeLists.txt that globs without
/// CONFIGURE_DEPENDS never notices a new file by itself. Source *contents*
/// are left out: rebuilding those is the build tool's job.
fn configure_fingerprint(root: &Path, args: &[String], pkg_config_path: &str) -> String {
    let cfg = Config::load_from(root);
    let mut input = format!("{args:?}\n{pkg_config_path:?}\n");
    let add_file = |input: &mut String, path: &Path| {
        // Debug formatting keeps "missing" distinct from "empty" and stops
        // one file's contents from running into the next.
        input.push_str(&format!("{path:?}={:?}\n", fs::read(path).ok()));
    };
    for name in ["CMakeLists.txt", ".cforge.toml", "langs.txt", "libs.txt", "toolchain.txt"] {
        add_file(&mut input, &root.join(name));
    }

    let mut paths = Vec::new();
    let dirs = ["c", "cpp", "obj_c", "obj_cpp"]
        .map(|lang| cfg.src_dir(lang))
        .into_iter()
        .chain([cfg.paths.headers.as_str(), cfg.paths.tests.as_str()]);
    // Skips hidden folders and the build tree, which is reachable when a
    // source directory is configured as ".".
    let build_root = root.join(cfg.build_dir());
    let enter = |p: &Path| p != build_root && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'));
    let mut visited = Default::default();
    for dir in dirs.collect::<std::collections::BTreeSet<_>>() {
        walk_files(&root.join(dir), &enter, &mut visited, &mut paths);
    }
    paths.sort();
    paths.dedup();
    for path in paths {
        if path.file_name().is_some_and(|n| n == ".cforge_lib") {
            add_file(&mut input, &path);
        } else {
            input.push_str(&format!("{path:?}\n"));
        }
    }
    crate::sha256::hex(input.as_bytes())
}

/// True when the last successful setup in `build_dir` used `fingerprint`.
fn is_configured(build_dir: &Path, fingerprint: &str) -> bool {
    build_dir.join("CMakeCache.txt").is_file()
        && fs::read_to_string(build_dir.join(FINGERPRINT_FILE)).is_ok_and(|saved| saved == fingerprint)
}

/// Runs CMake's setup step in `build_dir`, unless nothing it depends on has
/// changed since it last succeeded.
pub fn configure(build_dir: &Path) {
    // .cforge_config.cmake is what tells CMake where the sources live. It
    // was only rewritten by `cforge config set`, so hand-editing
    // .cforge.toml (which the generated file's own header tells you to do)
    // left CMake configuring against the old paths while cforge resolved
    // targets against the new ones. Regenerating here — a small file
    // write — keeps the two from ever diverging.
    crate::cmake::generate_cforge_config();

    // Installs a compiler if the machine has none, and picks between them
    // if it has several. No-op once this project has one pinned.
    crate::toolchain::ensure_compiler_selected();
    ensure_cmake();
    if os() == Os::Windows {
        ensure_ninja();
        if !read_libs().is_empty() {
            ensure_vcpkg();
            ensure_pkg_config_windows();
        }
    }
    platform::create_dir_all(build_dir).unwrap_or_else(|e| {
        eprintln!("Error: could not create {}: {e}", build_dir.display());
        std::process::exit(1);
    });

    let flags = crate::flags::get();
    let mut args = configure_extra_args();
    args.push(format!("-DCMAKE_BUILD_TYPE={}", flags.mode().cmake_value()));

    // Not "..": a configured build directory can be nested ("out/debug"),
    // and one `..` from there is not the source tree.
    let source_dir = std::env::current_dir().unwrap_or_else(|e| {
        eprintln!("Error: could not determine the current directory: {e}");
        std::process::exit(1);
    });
    let mut configure_cmd = Command::new("cmake");
    configure_cmd.arg(&source_dir).args(&args).current_dir(build_dir);
    let pkg_config_path = extra_pkg_config_path();
    if let Some(path) = &pkg_config_path {
        configure_cmd.env("PKG_CONFIG_PATH", path);
    }
    // $CC/$CXX join the hash for values passed to CMake through the
    // environment rather than as -D arguments.
    let mut inputs = args.clone();
    inputs.extend(["CC", "CXX"].map(|v| std::env::var(v).unwrap_or_default()));
    let fingerprint = configure_fingerprint(&source_dir, &inputs, pkg_config_path.as_deref().unwrap_or_default());
    if !flags.dry_run && is_configured(build_dir, &fingerprint) {
        return;
    }
    if flags.verbose >= 2 || flags.dry_run {
        println!("+ cmake {} {} (in {})", source_dir.display(), args.join(" "), build_dir.display());
    }
    if flags.dry_run {
        return;
    }
    // Forget the old result first, so a failed or interrupted setup reruns.
    fs::remove_file(build_dir.join(FINGERPRINT_FILE)).ok();
    let status = configure_cmd.stdout(std::process::Stdio::null()).status().unwrap_or_else(|e| {
        eprintln!("Error: failed to run cmake: {e}");
        std::process::exit(1);
    });
    if !status.success() {
        eprintln!("Error: cmake configure failed.");
        std::process::exit(1);
    }
    platform::write_file(&build_dir.join(FINGERPRINT_FILE), &fingerprint);
}

/// The CMake target name for a resolved target: `<name>_<suffix>` for a
/// standalone file (matches cmake.rs's `add_lang_executables`), or just
/// the directory name for an app target (matches `add_lang_apps`).
fn target_name(target_file: &TargetFile) -> String {
    if target_file.is_app {
        target_file.path.file_name().unwrap().to_string_lossy().to_string()
    } else {
        let stem = target_file.path.file_stem().unwrap().to_string_lossy().to_string();
        format!("{stem}_{}", target_file.suffix)
    }
}

/// Finds `<cpp_src>/*_ffi.cpp` files (from `cforge new --ffi rust`) and
/// returns the shared-library target name CMakeLists.txt gives each one
/// (the "_ffi" suffix stripped — see cmake.rs's FFI_CPP_FILES handling).
/// These aren't `TargetFile`s: they have no `main()`, so they're excluded
/// from `discover_all_targets`/`resolve_target_in` and built separately.
fn discover_ffi_lib_targets() -> Vec<String> {
    // CMakeLists only registers these when cpp is an enabled language, so
    // asking for the target otherwise is a guaranteed "No rule to make
    // target" failure rather than a no-op.
    if !enabled_langs().iter().any(|l| l == "cpp") {
        return Vec::new();
    }
    let cfg = Config::load();
    let dir = cfg.src_dir("cpp");
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter(|e| e.path().extension().and_then(|e| e.to_str()) == Some("cpp"))
        .filter_map(|e| e.path().file_stem().and_then(|s| s.to_str()).map(|s| s.to_string()))
        .filter_map(|stem| stem.strip_suffix("_ffi").map(|s| s.to_string()))
        .collect()
}

/// What to ask CMake to build. With nothing requested that is `all`: only
/// then does the Makefile generator compile separate targets in parallel.
fn build_goals(everything: bool, mut names: Vec<String>) -> Vec<String> {
    if everything {
        return vec!["all".to_string()];
    }
    // `cforge build a a` names one target twice.
    names.sort();
    names.dedup();
    names
}

/// One `cmake --build` for every target, so the build tool can compile
/// across targets in parallel.
fn build_named_targets(build_dir: &Path, targets: &[String]) {
    let jobs = crate::flags::get()
        .jobs
        .map(|j| j as usize)
        .unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1));
    let jobs = jobs.to_string();
    let mut args = vec!["--build", ".", "--parallel", &jobs, "--target"];
    args.extend(targets.iter().map(|t| t.as_str()));
    let context = format!("build failed (targets: {})", targets.join(", "));
    platform::run_or_die_in(build_dir, "cmake", &args, &context);
}

/// Builds the given targets (all targets found if `targets` is empty).
/// Returns the resolved TargetFile for each one that was built, in the
/// order they were built, so callers like `run()` can reuse the
/// resolution instead of re-scanning the filesystem.
pub fn build(targets: &[String]) -> Vec<TargetFile> {
    // Checked first: CMake's own error for this doesn't name the folders.
    if let Some((app, test)) = clashing_test_folders(Path::new(".")) {
        eprintln!(
            "Error: {} and {} would both build a target with the same name. Rename or move one.",
            app.display(),
            test.display()
        );
        std::process::exit(1);
    }
    let root = std::path::PathBuf::from(Config::load().build_dir());
    if root.join("CMakeCache.txt").is_file() && !crate::flags::get().quiet {
        eprintln!(
            "warning: {0}/ still holds output from an older cforge. New builds go to {0}/<mode>/, so anything \
             directly in {0}/ is stale. Remove it with 'cforge clean --all'.",
            root.display()
        );
    }
    let build_dir = &mode_dir();
    configure(build_dir);

    let resolved: Vec<TargetFile> = if targets.is_empty() {
        discover_all_targets()
    } else {
        targets.iter().map(|name| resolve_or_die(name)).collect()
    };

    // Only auto-build FFI shared libraries on the no-args "build everything"
    // path — an explicit `cforge build <name>` should build exactly what
    // was asked for, not silently pull in the FFI library too.
    let ffi = if targets.is_empty() { discover_ffi_lib_targets() } else { Vec::new() };
    let names = resolved.iter().map(target_name).collect();
    build_named_targets(build_dir, &build_goals(targets.is_empty(), names));

    for t in &resolved {
        platform::status(&format!("Built {}", t.path.display()));
    }
    for lib in &ffi {
        platform::status(&format!("Built lib{lib} (FFI)"));
    }

    resolved
}

/// Builds a single target then executes it, forwarding `program_args`
/// (everything the caller passed after `--`) and the child's exit code.
pub fn run(target: &str, program_args: &[String]) -> ! {
    let built = build(std::slice::from_ref(&target.to_string()));
    let target_file = built.into_iter().next().unwrap_or_else(|| {
        eprintln!("Error: nothing was built for target '{target}'.");
        std::process::exit(1);
    });

    let exe_name = target_name(&target_file);
    let build_dir = &mode_dir();
    let exe = build_dir.join(&exe_name);

    if crate::flags::get().dry_run {
        println!("+ {} {}", exe.display(), program_args.join(" "));
        std::process::exit(0);
    }

    let exe_win = build_dir.join(format!("{exe_name}.exe"));
    let exe_path = if exe.is_file() {
        exe.clone()
    } else if exe_win.is_file() {
        exe_win
    } else {
        eprintln!("Error: could not find executable '{}' after building.", exe.display());
        std::process::exit(1);
    };

    platform::status(&format!("Running {}...", exe_path.file_name().unwrap().to_string_lossy()));
    let status = Command::new(&exe_path).args(program_args).status();
    match status {
        Ok(s) => std::process::exit(s.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("Error: could not run {}: {e}", exe_path.display());
            std::process::exit(1);
        }
    }
}

/// A folder cforge or CMake made: empty, a flat CMake build, or nothing but
/// mode folders.
fn looks_like_build_dir(dir: &Path) -> bool {
    dir.join("CMakeCache.txt").is_file()
        || fs::read_dir(dir).is_ok_and(|entries| {
            // Finder and Git drop these into folders; they say nothing.
            entries.flatten().filter(|e| e.file_name() != ".DS_Store" && e.file_name() != ".gitignore").all(|e| {
                use crate::flags::Profile::{Debug, RelWithDebInfo, Release};
                [Debug, Release, RelWithDebInfo].iter().any(|m| e.file_name() == m.dir_name())
            })
        })
}

/// Whether `clean --all` may delete `build`: it must resolve to a folder
/// strictly inside `project` that doesn't hold any of the `keep` folders and
/// looks like a build folder.
fn safe_to_remove(project: &Path, build: &str, keep: &[&str]) -> bool {
    let (Ok(project), Ok(target)) = (fs::canonicalize(project), fs::canonicalize(project.join(build))) else {
        return false;
    };
    !build.is_empty()
        && target != project
        && target.starts_with(&project)
        && looks_like_build_dir(&target)
        && !keep.iter().any(|dir| fs::canonicalize(project.join(dir)).is_ok_and(|d| d.starts_with(&target)))
}

pub fn clean(all: bool) {
    let root = std::path::PathBuf::from(Config::load().build_dir());
    let build_dir = if all { root.clone() } else { mode_dir() };
    // Without --all, a mode that was never configured has nothing for CMake
    // to clean.
    if !build_dir.exists() || (!all && !build_dir.join("CMakeCache.txt").exists()) {
        platform::status(&format!("Nothing to clean in {}/.", build_dir.display()));
        return;
    }
    if all {
        let cfg = Config::load();
        let mut keep = vec![cfg.paths.headers.as_str(), cfg.paths.tests.as_str()];
        keep.extend(["c", "cpp", "obj_c", "obj_cpp"].map(|lang| cfg.src_dir(lang)));
        if !safe_to_remove(Path::new("."), cfg.build_dir(), &keep) {
            eprintln!(
                "Error: refusing to delete build directory '{}': it must be a CMake build folder inside the project, holding no sources.",
                cfg.build_dir()
            );
            eprintln!("  Check 'build' in .cforge.toml. If that folder really is disposable, delete it by hand.");
            std::process::exit(1);
        }
        if crate::flags::get().dry_run {
            println!("+ rm -rf {}", root.display());
            return;
        }
        fs::remove_dir_all(&root).unwrap_or_else(|e| {
            eprintln!("Error: could not remove {}: {e}", root.display());
            std::process::exit(1);
        });
        platform::status(&format!("Removed {}/ (every mode, including CMake caches).", root.display()));
    } else {
        platform::run_or_die_in(&build_dir, "cmake", &["--build", ".", "--target", "clean"], "clean failed");
        platform::status(&format!("Cleaned build outputs in {}/ (CMake cache kept).", build_dir.display()));
    }
}

/// The selected mode's folder, e.g. build/debug.
fn mode_dir() -> std::path::PathBuf {
    Config::load().mode_dir(crate::flags::get().mode())
}

/// Named `run_tests` rather than `test` to avoid any confusion with
/// `#[cfg(test)]` in this same file.
pub fn run_tests(filter: Option<&str>) {
    let build_dir = &mode_dir();
    if !build_dir.join("CMakeCache.txt").exists() {
        eprintln!(
            "Error: no configured build in {}/ — run 'cforge build' first, with the same --release/--profile.",
            build_dir.display()
        );
        std::process::exit(1);
    }
    let flags = crate::flags::get();
    let mut args = vec!["--output-on-failure".to_string()];
    if let Some(f) = filter {
        args.push("-R".to_string());
        args.push(f.to_string());
    }
    if let Some(jobs) = flags.jobs {
        args.push("-j".to_string());
        args.push(jobs.to_string());
    }
    args.push("--build-config".to_string());
    args.push(flags.mode().cmake_value().to_string());
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    if !platform::run_in(build_dir, "ctest", &arg_refs) {
        std::process::exit(1);
    }
}

pub fn add_library(lib: &str) {
    if lib.is_empty() {
        crate::usage();
    }

    let libs = read_libs();
    if libs.iter().any(|l| l == lib) {
        println!("'{lib}' is already added.");
        return;
    }

    // Try cross-platform installation
    let Some(resolved_pkg) = crate::pkgmgr::install_library(lib) else {
        eprintln!("Error: failed to install '{lib}'.");
        eprintln!("Tried common package names for this platform.");
        eprintln!("If the library is installed manually, run: cforge add {lib}");
        std::process::exit(1);
    };

    crate::pkgmgr::add_to_libs(lib);

    let mut lock = crate::deps_lock::DepsLock::load();
    lock.record(lib, &resolved_pkg, crate::pkgmgr::platform_key());
    lock.save();

    platform::status(&format!(
        "Added '{lib}' (resolved to package '{resolved_pkg}'). It will be linked into all targets on the next build."
    ));
}

pub fn remove_library(lib: &str) {
    let libs = read_libs();
    if !libs.iter().any(|l| l == lib) {
        eprintln!("Error: '{lib}' is not currently added.");
        std::process::exit(1);
    }
    crate::pkgmgr::remove_from_libs(lib);

    let mut lock = crate::deps_lock::DepsLock::load();
    lock.remove(lib);
    lock.save();

    platform::status(&format!("Removed '{lib}'."));
}

pub fn list_libs() {
    let libs = read_libs();
    if libs.is_empty() {
        println!("No libraries added yet.");
    } else {
        for lib in libs {
            println!("{lib}");
        }
    }
}

/// `cforge deps show`: prints what's tracked in libs.txt alongside the
/// package name each one resolved to on this platform, per deps.lock —
/// makes it obvious at a glance whether a library still needs pinning.
pub fn deps_show() {
    let libs = read_libs();
    if libs.is_empty() {
        println!("No libraries added yet.");
        return;
    }
    let lock = crate::deps_lock::DepsLock::load();
    let platform = crate::pkgmgr::platform_key();
    for lib in libs {
        match lock.find(&lib, platform) {
            Some(entry) => println!("{lib} -> {} ({platform})", entry.package),
            None => println!("{lib} -> (not locked for {platform}; run 'cforge deps sync')"),
        }
    }
}

/// `cforge deps sync`: reinstalls every library in libs.txt, preferring the
/// exact package name pinned in deps.lock for this platform over
/// re-guessing from pkgmgr's candidate list. This is what a teammate or CI
/// runs on a fresh checkout instead of repeating `cforge add` for everything.
pub fn deps_sync() {
    let libs = read_libs();
    if libs.is_empty() {
        println!("No libraries to sync.");
        return;
    }
    let platform = crate::pkgmgr::platform_key();
    let mut lock = crate::deps_lock::DepsLock::load();
    let mut failed = Vec::new();

    for lib in &libs {
        if let Some(entry) = lock.find(lib, platform) {
            let pkg = entry.package.clone();
            platform::status(&format!("Installing '{lib}' (locked package: {pkg})..."));
            install_pkg(&pkg);
            if crate::pkgmgr::verify_pkg_config(lib) {
                continue;
            }
            platform::status(&format!("Locked package '{pkg}' for '{lib}' didn't verify; re-resolving..."));
        }
        match crate::pkgmgr::install_library(lib) {
            Some(resolved) => lock.record(lib, &resolved, platform),
            None => failed.push(lib.clone()),
        }
    }

    lock.save();

    if failed.is_empty() {
        platform::status("All dependencies synced.");
    } else {
        eprintln!("Error: failed to install: {}", failed.join(", "));
        std::process::exit(1);
    }
}

pub fn search(query: &str) {
    if query.is_empty() {
        crate::usage();
    }

    if os() == Os::Windows {
        ensure_vcpkg();
        println!("Searching vcpkg for '{query}'...");
        Command::new(vcpkg_exe()).args(["search", query]).status().ok();
        return;
    }

    let mgr = ensure_pkg_manager();
    println!("Searching for '{query}'...");
    match mgr {
        PkgManager::Brew => {
            Command::new("brew").args(["search", query]).status().ok();
        }
        PkgManager::Apt => {
            Command::new("apt-cache").args(["search", query]).status().ok();
        }
        PkgManager::Dnf => {
            Command::new("dnf").args(["search", query]).status().ok();
        }
        PkgManager::Yum => {
            Command::new("yum").args(["search", query]).status().ok();
        }
        PkgManager::Pacman => {
            Command::new("pacman").args(["-Ss", query]).status().ok();
        }
        PkgManager::Zypper => {
            Command::new("zypper").args(["search", query]).status().ok();
        }
        PkgManager::Apk => {
            Command::new("apk").args(["search", query]).status().ok();
        }
        PkgManager::Winget | PkgManager::None => {}
    }
}

#[cfg(test)]
mod clean_tests {
    use super::*;

    /// `paths.build` comes from the project's .cforge.toml and `clean --all`
    /// deletes it recursively.
    #[test]
    fn clean_all_only_deletes_a_dedicated_folder_inside_the_project() {
        let base = std::env::temp_dir().join(format!("cforge_test_cleanall_{}", std::process::id()));
        let project = base.join("project");
        for dir in ["project/src", "project/include", "project/build", "project/out/debug", "outside"] {
            fs::create_dir_all(base.join(dir)).unwrap();
        }
        let keep = ["src", "include"];
        for good in ["build", "out/debug"] {
            assert!(safe_to_remove(&project, good, &keep), "{good} was refused");
        }
        let outside = base.join("outside").display().to_string();
        for bad in ["", ".", "..", "../outside", "src", "include", "build/..", outside.as_str()] {
            assert!(!safe_to_remove(&project, bad, &keep), "'{bad}' would have been deleted");
        }
        // Not named like sources, but not a build folder either.
        for other in ["docs", ".git"] {
            fs::create_dir_all(project.join(other)).unwrap();
            fs::write(project.join(other).join("keep.txt"), "").unwrap();
            assert!(!safe_to_remove(&project, other, &keep), "'{other}' would have been deleted");
        }
        // Real build folders: per-mode, and the pre-0.2 flat layout.
        fs::write(project.join("out/debug/CMakeCache.txt"), "").unwrap();
        assert!(safe_to_remove(&project, "out", &keep));
        fs::write(project.join("build/CMakeCache.txt"), "").unwrap();
        fs::write(project.join("build/app"), "").unwrap();
        assert!(safe_to_remove(&project, "build", &keep));
        fs::remove_dir_all(&base).unwrap();
    }
}

#[cfg(test)]
mod libs_tests {
    use super::*;
    use std::fs;

    #[test]
    fn remove_deletes_only_matching_line() {
        crate::platform::in_scratch_dir("remove", || {
            fs::write("libs.txt", "openssl\nsqlite3\n").unwrap();
            remove_library("openssl");
            let remaining = fs::read_to_string("libs.txt").unwrap();
            assert_eq!(remaining, "sqlite3\n");
        });
    }
}

#[cfg(test)]
mod fingerprint_tests {
    use super::*;

    /// Naming targets one by one makes CMake's Makefile build them in turn
    /// (its top level is .NOTPARALLEL), so "everything" must mean `all`.
    #[test]
    fn building_everything_asks_cmake_for_all() {
        let named = vec!["b".to_string(), "a".to_string(), "b".to_string()];
        assert_eq!(build_goals(true, named.clone()), ["all"]);
        assert_eq!(build_goals(false, named), ["a", "b"]);
    }

    /// Two links back to the parent would otherwise be walked about 2^32
    /// times before the OS gave up on the path.
    #[cfg(unix)]
    #[test]
    fn symlink_loops_are_walked_once() {
        let base = std::env::temp_dir().join(format!("cforge_test_symloop_{}", std::process::id()));
        fs::remove_dir_all(&base).ok();
        fs::create_dir_all(base.join("src")).unwrap();
        fs::write(base.join("src/main.c"), "").unwrap();
        std::os::unix::fs::symlink(".", base.join("src/a")).unwrap();
        std::os::unix::fs::symlink(".", base.join("src/b")).unwrap();

        let (done, wait) = std::sync::mpsc::channel();
        let root = base.clone();
        std::thread::spawn(move || {
            let mut files = Vec::new();
            walk_files(&root.join("src"), &|_| true, &mut Default::default(), &mut files);
            done.send(files.len()).ok();
        });
        assert_eq!(wait.recv_timeout(std::time::Duration::from_secs(5)), Ok(1));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn fingerprint_changes_exactly_when_setup_must_rerun() {
        let base = std::env::temp_dir().join(format!("cforge_test_fingerprint_{}", std::process::id()));
        fs::remove_dir_all(&base).ok();
        fs::create_dir_all(base.join("src/app")).unwrap();
        fs::write(base.join("src/app/main.c"), "").unwrap();
        let args = ["-DCMAKE_BUILD_TYPE=Debug".to_string()];
        let current = || configure_fingerprint(&base, &args, "");

        let first = current();
        assert_eq!(first, current());
        assert_ne!(first, configure_fingerprint(&base, &["-DCMAKE_BUILD_TYPE=Release".to_string()], ""));
        assert_ne!(first, configure_fingerprint(&base, &args, "/x"));

        // Editing a source file's contents is the build tool's business.
        fs::write(base.join("src/app/main.c"), "int main(void) { return 0; }").unwrap();
        assert_eq!(first, current());

        let mut last = first;
        for path in [
            "src/new.c",
            "tests/app_test/test_main.c",
            "src/app/more.c",
            "src/app/.cforge_lib",
            "include/app/app.h",
            "CMakeLists.txt",
            ".cforge.toml",
            "langs.txt",
            "libs.txt",
            "toolchain.txt",
        ] {
            fs::create_dir_all(base.join(path).parent().unwrap()).unwrap();
            fs::write(base.join(path), "").unwrap();
            let next = current();
            assert_ne!(last, next, "adding {path} must rerun setup");
            last = next;
        }
        for path in ["CMakeLists.txt", "libs.txt", "src/app/.cforge_lib"] {
            fs::write(base.join(path), "# edited").unwrap();
            let next = current();
            assert_ne!(last, next, "editing {path} must rerun setup");
            last = next;
        }

        let build = base.join("build");
        fs::create_dir_all(&build).unwrap();
        fs::write(build.join(FINGERPRINT_FILE), &last).unwrap();
        assert!(!is_configured(&build, &last), "no CMakeCache.txt");
        fs::write(build.join("CMakeCache.txt"), "").unwrap();
        assert!(is_configured(&build, &last));
        assert!(!is_configured(&build, "different"));
        fs::remove_dir_all(&base).unwrap();
    }
}
