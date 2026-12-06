//! `cforge toolchain list|install|use|default|remove`.
//!
//! A project's compiler pin lives in `cforge.toml` under `[toolchain]`
//! (`c = "gcc"`, `cxx = "clang++"`); `toolchain use` writes it.
use crate::color;
use crate::manifest::{self, Manifest};
use crate::platform::{self, ensure_pkg_manager, install_pkg, os, run_or_die, Os, PkgManager};
use crate::project::parse_lang;
use std::fs;
use std::path::Path;

fn load_here() -> Manifest {
    manifest::load(Path::new(".")).unwrap_or_else(|e| {
        eprintln!("Error: {e}\n  Run 'cforge init' to start a project here.");
        std::process::exit(1);
    })
}

/// The pins in this project's manifest as `(lang, compiler)`; none without one.
fn pins() -> Vec<(&'static str, String)> {
    let Ok(m) = manifest::load(Path::new(".")) else { return Vec::new() };
    [("c", m.toolchain.c), ("cpp", m.toolchain.cxx)].into_iter().filter_map(|(l, v)| Some((l, v?))).collect()
}

/// A pin may be a name looked up on PATH, or an absolute path outside the
/// project. Either way it is one program: with spaces it must be an existing
/// file, because anything else gets split into a command plus arguments. toolchain.txt ships with the project and cforge *runs* what it
/// names (even for `doctor`), so a relative path or one inside the project
/// would let a checkout choose its own program.
pub fn is_safe_pin(pin: &str, project: &Path) -> bool {
    let path = Path::new(pin);
    if pin.contains(char::is_whitespace) && !(path.is_absolute() && path.is_file()) {
        return false;
    }
    if !pin.contains(['/', '\\']) {
        return true;
    }
    let resolve = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    path.is_absolute() && !path.starts_with(project) && !resolve(path).starts_with(resolve(project))
}

/// The compiler pinned for a cforge language ("c"/"cpp"), or `None` for the
/// platform default.
pub fn compiler_for(lang: &str) -> Option<String> {
    let pin = pins().into_iter().find(|(k, _)| *k == lang).map(|(_, v)| v)?;
    let project = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    if !is_safe_pin(&pin, &project) {
        eprintln!("Error: cforge.toml [toolchain] pins {lang} to '{pin}', which isn't allowed: it has arguments, is a relative path, or is inside this project.");
        eprintln!("  Use a compiler name or a path outside the project, or run 'cforge toolchain default'.");
        std::process::exit(1);
    }
    Some(pin)
}

pub fn list() {
    let found = platform::detect_compilers();
    if found.is_empty() {
        println!("No C/C++ compiler found (run 'cforge build' and cforge will install one).");
    } else {
        println!("Detected compilers:");
        for c in &found {
            println!("  {} ({} / {})", c.version, c.c, c.cxx);
        }
    }
    if os() == Os::Macos {
        let xcode = platform::run_capture("xcode-select", &["-p"]).unwrap_or_else(|| "not found".to_string());
        println!("xcode-select: {xcode}");
    }
    let copies = crate::zig::installed_copies();
    if !copies.is_empty() {
        println!();
        println!("Managed compilers (cforge toolchain install zig):");
        for (v, scope, path) in copies {
            println!("  zig {v} ({}) at {}", scope.as_str(), path.display());
        }
    }
    if let Ok(m) = manifest::load(Path::new(".")) {
        if let Some(spec) = &m.toolchain.managed {
            println!();
            println!(
                "this project uses {spec} ({}): the compiler cforge manages, not the system's",
                crate::zig::scope_of(&m.toolchain).as_str()
            );
        }
    }
    let entries = pins();
    if !entries.is_empty() {
        println!();
        println!("project overrides (cforge.toml [toolchain]):");
        for (k, v) in entries {
            println!("  {k}={v}");
        }
    }
}

/// Installs a compiler if the machine has none. Which one gets used is
/// decided by `platform::c_compiler`, without asking; `toolchain use` pins a
/// different one. Safe to call on every build.
pub fn ensure_compiler_selected() {
    // A project on the managed compiler needs no system one: fetch zig if it is missing.
    if let Ok(m) = manifest::load(Path::new(".")) {
        if let Some(spec) = &m.toolchain.managed {
            let version = crate::zig::parse_spec(spec).unwrap_or_else(|e| fail(&e));
            crate::zig::install(&version, crate::zig::scope_of(&m.toolchain), None).unwrap_or_else(|e| fail(&e));
            if let Some(w) = crate::zig::system_library_warning(&m) {
                eprintln!("{} {w}", color::yellow("note:"));
            }
            return;
        }
    }
    // Cross-compiling uses the managed zig whatever the project pins.
    if crate::flags::get().target.is_some() {
        let zig = crate::zig::DEFAULT_VERSION;
        crate::zig::install(zig, crate::zig::Scope::Shared, None).unwrap_or_else(|e| fail(&e));
        return;
    }
    // Even for a pinned project: a fresh clone can name a compiler on a
    // machine that has none. Cheap when one is already present.
    platform::ensure_compiler();
    if crate::flags::get().verbose > 0 {
        platform::status(&format!("Compiler: {} / {}", platform::c_compiler(), platform::cxx_compiler()));
    }
}

fn install_native(lang: &str, compiler: Option<&str>, version: Option<&str>) {
    let Some(compiler) = compiler else {
        crate::platform::ensure_compiler();
        platform::status(&format!("default compiler for {lang} already available."));
        return;
    };

    let pkg = match version {
        Some(v) => format!("{compiler}@{v}"),
        None => compiler.to_string(),
    };
    match compiler {
        "gcc" | "clang" => install_pkg(&pkg),
        "mingw" => match ensure_pkg_manager() {
            // MSYS2's pacman and winget don't share a package namespace —
            // "mingw-w64-x86_64-toolchain" is a pacman-only package name.
            // The winget id below is best-effort: I can't verify it exists
            // from this sandbox (no Windows machine, no network access to
            // winget's catalog) — if it's wrong, `install_pkg` will fail
            // loudly rather than silently, but treat it as unverified.
            PkgManager::Pacman => install_pkg("mingw-w64-x86_64-toolchain"),
            PkgManager::Winget => install_pkg("BrechtSanders.WinLibs.POSIX.UCRT"),
            _ => {
                eprintln!("Error: installing mingw needs MSYS2 (https://www.msys2.org) with pacman, or winget.");
                std::process::exit(1);
            }
        },
        "msvc" | "apple-clang" => {
            platform::status(&format!("{compiler} ships with the platform toolchain; nothing to install."))
        }
        other => crate::usage_error(&format!("unknown --compiler '{other}'")),
    }

    set_pin(lang, Some(compiler));
    platform::status(&format!("installed {compiler} for {lang}"));
}

/// Resolves a compiler *family* (as typed by the user, or read back from
/// toolchain.txt) to the actual binary the build should invoke for `lang`.
/// A family name alone is ambiguous in two ways: it doesn't say which
/// language binary you want (gcc's C++ counterpart is g++, not gcc), and
/// on macOS "gcc"/"g++" are themselves aliases for Apple clang unless
/// resolved to a real versioned Homebrew binary.
pub fn resolve_binary(lang: &str, family: &str) -> String {
    match (lang, family) {
        ("c", "gcc") => platform::resolve_real_gnu_compiler("gcc").unwrap_or_else(|| "gcc".to_string()),
        ("cpp", "gcc") => platform::resolve_real_gnu_compiler("g++").unwrap_or_else(|| "g++".to_string()),
        ("cpp", "clang") => "clang++".to_string(),
        // Family names `toolchain use` documents that aren't program names.
        ("c", "apple-clang") => "clang".to_string(),
        ("cpp", "apple-clang") => "clang++".to_string(),
        (_, "msvc") => "cl".to_string(),
        ("c", "mingw") => "gcc".to_string(),
        ("cpp", "mingw") => "g++".to_string(),
        (_, other) => other.to_string(),
    }
}

pub fn install(lang: &str, compiler: Option<&str>, version: Option<&str>) {
    parse_lang(lang);
    install_native(lang, compiler, version);
}

/// Sets (or clears) the `[toolchain]` pin for `lang` ("c" or "cpp").
fn set_pin(lang: &str, compiler: Option<&str>) {
    let mut m = load_here();
    let value = compiler.map(str::to_string);
    match parse_lang(lang) {
        manifest::Lang::C => m.toolchain.c = value,
        manifest::Lang::Cpp => m.toolchain.cxx = value,
    }
    if !crate::flags::get().dry_run {
        m.save(Path::new(".")).unwrap_or_else(|e| {
            eprintln!("Error: {e}");
            std::process::exit(1);
        });
    }
}

pub fn use_compiler(lang: &str, compiler: &str) {
    set_pin(lang, Some(compiler));
    platform::status(&format!("toolchain for {lang} set to {compiler} (applied on the next 'cforge build')"));
}

pub fn default_toolchain() {
    let mut m = load_here();
    m.toolchain = manifest::Toolchain::default();
    if !crate::flags::get().dry_run {
        m.save(Path::new(".")).unwrap_or_else(|e| {
            eprintln!("Error: {e}");
            std::process::exit(1);
        });
    }
    platform::status("toolchain pins reset to system defaults.");
}

/// The bash version's `toolchain remove` was a bare package-manager
/// uninstall with no check that the compiler being removed isn't the last
/// one configured for a language — this refuses that case instead of
/// silently leaving a project unbuildable.
pub fn remove(compiler: &str) {
    let entries = pins();
    let still_needed: Vec<&str> = entries.iter().filter(|(_, v)| v == compiler).map(|(k, _)| *k).collect();
    if !still_needed.is_empty() {
        eprintln!(
            "Error: '{compiler}' is still configured for: {} (run 'cforge toolchain use <lang> <other-compiler>' first, or 'cforge toolchain default' to reset).",
            still_needed.join(", ")
        );
        std::process::exit(1);
    }

    match ensure_pkg_manager() {
        PkgManager::Brew => run_or_die("brew", &["uninstall", compiler], "failed to uninstall"),
        PkgManager::Apt => run_or_die("sudo", &["apt-get", "remove", "-y", compiler], "failed to uninstall"),
        PkgManager::Dnf => run_or_die("sudo", &["dnf", "remove", "-y", compiler], "failed to uninstall"),
        PkgManager::Yum => run_or_die("sudo", &["yum", "remove", "-y", compiler], "failed to uninstall"),
        PkgManager::Zypper => run_or_die("sudo", &["zypper", "remove", "-y", compiler], "failed to uninstall"),
        PkgManager::Apk => run_or_die("sudo", &["apk", "del", compiler], "failed to uninstall"),
        PkgManager::Pacman => run_or_die("sudo", &["pacman", "-R", "--noconfirm", compiler], "failed to uninstall"),
        PkgManager::Winget => run_or_die("winget", &["uninstall", "-e", "--id", compiler], "failed to uninstall"),
        PkgManager::None => unreachable!("ensure_pkg_manager exits before returning None"),
    }
    platform::status(&color::green(&format!("Removed '{compiler}'.")));
}

fn fail(e: &str) -> ! {
    eprintln!("{} {e}", color::red_err("error:"));
    std::process::exit(1);
}

/// `zig` or `zig@<version>`: a compiler cforge downloads itself.
pub fn is_managed_spec(s: &str) -> bool {
    s == "zig" || s.starts_with("zig@")
}

/// `--scope` for a managed compiler: `shared` or `isolated`.
fn managed_scope(scope: Option<&str>) -> crate::zig::Scope {
    match scope {
        None | Some("shared") => crate::zig::Scope::Shared,
        Some("isolated") => crate::zig::Scope::Isolated,
        Some(other) => fail(&format!("--scope {other:?} must be shared or isolated")),
    }
}

/// `cforge toolchain install zig[@version] [--scope shared|isolated]`.
pub fn install_managed(spec: &str, scope: Option<&str>, sha256: Option<&str>) {
    let version = crate::zig::parse_spec(spec).unwrap_or_else(|e| fail(&e));
    let scope = managed_scope(scope);
    if crate::flags::get().dry_run {
        println!("+ install zig {version} ({})", scope.as_str());
        return;
    }
    crate::zig::install(&version, scope, sha256).unwrap_or_else(|e| fail(&e));
}

/// `cforge toolchain use zig[@version] [--scope shared|isolated|global]`:
/// the project's compiler becomes the one cforge manages. `global` (or
/// `system`) goes back to the system compiler.
pub fn use_managed(spec: &str, scope: Option<&str>, sha256: Option<&str>) {
    if spec == "system" || scope == Some("global") {
        return default_toolchain();
    }
    let version = crate::zig::parse_spec(spec).unwrap_or_else(|e| fail(&e));
    let scope = managed_scope(scope);
    let mut m = load_here();
    if crate::flags::get().dry_run {
        println!("+ use zig {version} ({}) for this project", scope.as_str());
        return;
    }
    crate::zig::install(&version, scope, sha256).unwrap_or_else(|e| fail(&e));
    m.toolchain = manifest::Toolchain {
        managed: Some(format!("zig@{version}")),
        scope: Some(scope.as_str().to_string()),
        ..Default::default()
    };
    m.save(Path::new(".")).unwrap_or_else(|e| fail(&e));
    platform::status(&format!("this project now builds with zig {version} ({})", scope.as_str()));
}

/// `cforge toolchain remove zig[@version] [--scope shared|isolated]`.
pub fn remove_managed(spec: &str, scope: Option<&str>) {
    let version = crate::zig::parse_spec(spec).unwrap_or_else(|e| fail(&e));
    let scope = managed_scope(scope);
    if let Ok(m) = manifest::load(Path::new(".")) {
        let uses = m.toolchain.managed.as_deref().and_then(|s| crate::zig::parse_spec(s).ok());
        if uses.as_deref() == Some(&version) && crate::zig::scope_of(&m.toolchain) == scope {
            fail("this project still uses it; run 'cforge toolchain default' (or use another compiler) first");
        }
    }
    match crate::zig::remove(&version, scope) {
        Ok(true) => platform::status(&format!("Removed zig {version} ({})", scope.as_str())),
        Ok(false) => fail(&format!("zig {version} ({}) is not installed", scope.as_str())),
        Err(e) => fail(&e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_project_here() {
        Manifest::new("t", manifest::Lang::C, manifest::Kind::Bin, None).save(Path::new(".")).unwrap();
    }

    #[test]
    fn compiler_for_reads_back_use_compiler() {
        crate::platform::in_scratch_dir("use", || {
            new_project_here();
            use_compiler("c", "gcc");
            assert_eq!(compiler_for("c"), Some("gcc".to_string()));
            assert_eq!(compiler_for("cpp"), None);
            default_toolchain();
            assert_eq!(compiler_for("c"), None);
        });
    }

    /// cforge.toml comes with the project, and even `doctor` runs the
    /// compiler it names, so it must not point at a program in the project.
    #[test]
    fn pins_cannot_point_at_a_program_inside_the_project() {
        let project = std::env::temp_dir();
        let inside = project.join("evil").display().to_string();
        for bad in ["./evil", "tools/cc", "..\\evil.exe", inside.as_str()] {
            assert!(!is_safe_pin(bad, &project), "{bad} was accepted");
        }
        let outside = if cfg!(windows) { "C:\\LLVM\\bin\\clang.exe" } else { "/usr/bin/clang" };
        for good in ["gcc", "clang", "gcc-14", "apple-clang", outside] {
            assert!(is_safe_pin(good, &project), "{good} was rejected");
        }
    }

    /// $CC may be a command line, so settings get split at spaces. A pin comes
    /// from the project and must never be able to add arguments that way.
    #[test]
    fn pins_cannot_smuggle_arguments() {
        let project = std::env::temp_dir().join("some_project");
        for bad in ["sh -c reboot", "python3\t-cprint(1)", "/bin/sh -c reboot", "env sh"] {
            assert!(!is_safe_pin(bad, &project), "'{bad}' was accepted");
        }
        // A real program whose path contains a space is still one program.
        let dir = std::env::temp_dir().join(format!("cforge test space {}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let spaced = dir.join("my clang");
        fs::write(&spaced, "").unwrap();
        assert!(is_safe_pin(&spaced.display().to_string(), &project));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn use_compiler_replaces_existing_pin_for_same_lang() {
        crate::platform::in_scratch_dir("replace", || {
            new_project_here();
            use_compiler("c", "gcc");
            use_compiler("c", "clang");
            assert_eq!(pins().len(), 1);
            assert_eq!(compiler_for("c"), Some("clang".to_string()));
        });
    }
}
