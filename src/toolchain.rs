//! `cforge toolchain list|install|use|default|remove`.
//!
//! `toolchain.txt` holds `<lang>=<compiler>` lines. Unlike the bash version
//! (which only recorded the mapping), `use` here actually reconfigures the
//! build: `build::configure` reads this file and passes
//! `-DCMAKE_C_COMPILER=<compiler>` / `-DCMAKE_CXX_COMPILER=<compiler>` to
//! cmake for c/cpp entries.
use crate::color;
use crate::platform::{self, command_exists, ensure_pkg_manager, install_pkg, os, run_or_die, Os, PkgManager};
use crate::project::validate_lang;
use std::fs;
use std::path::Path;

const TOOLCHAIN_FILE: &str = "toolchain.txt";

pub fn read_toolchain_file() -> Vec<(String, String)> {
    fs::read_to_string(TOOLCHAIN_FILE)
        .map(|s| s.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect())
        .unwrap_or_default()
}

fn write_toolchain_file(entries: &[(String, String)]) {
    let content: String = entries.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
    platform::write_file(Path::new(TOOLCHAIN_FILE), &content);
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
    let pin = read_toolchain_file().into_iter().find(|(k, _)| k == lang).map(|(_, v)| v)?;
    let project = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    if !is_safe_pin(&pin, &project) {
        eprintln!("Error: {TOOLCHAIN_FILE} pins {lang} to '{pin}', which isn't allowed: it has arguments, is a relative path, or is inside this project.");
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
    let entries = read_toolchain_file();
    if !entries.is_empty() {
        println!();
        println!("project overrides ({TOOLCHAIN_FILE}):");
        for (k, v) in entries {
            println!("  {k}={v}");
        }
    }
}

/// Installs a compiler if the machine has none. Which one gets used is
/// decided by `platform::c_compiler`, without asking; `toolchain use` pins a
/// different one. Safe to call on every build.
pub fn ensure_compiler_selected() {
    // Even for a pinned project: a fresh clone can name a compiler on a
    // machine that has none. Cheap when one is already present.
    platform::ensure_compiler();
    if crate::flags::get().verbose > 0 {
        platform::status(&format!("Compiler: {} / {}", platform::c_compiler(), platform::cxx_compiler()));
    }
}

fn install_objc_macos(wait: bool) {
    let has_clt = platform::run_capture("xcode-select", &["-p"]).is_some() && command_exists("clang");
    if has_clt {
        platform::status("apple-clang already installed.");
        return;
    }

    platform::status("Command Line Tools not found; launching the installer...");
    run_or_die("xcode-select", &["--install"], "failed to launch the Command Line Tools installer");

    if !wait {
        platform::status("A GUI installer was launched. Complete it, then re-run this command.");
        std::process::exit(4);
    }
    if crate::flags::get().dry_run {
        return;
    }
    platform::wait_for_xcode_clt();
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

    let mut entries: Vec<(String, String)> = read_toolchain_file().into_iter().filter(|(k, _)| k != lang).collect();
    entries.push((lang.to_string(), compiler.to_string()));
    write_toolchain_file(&entries);
    platform::status(&format!("installed {compiler} for {lang}"));
}

/// Resolves a compiler *family* (as typed by the user, or read back from
/// toolchain.txt) to the actual binary cmake should invoke for `lang`.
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

pub fn install(lang: &str, compiler: Option<&str>, version: Option<&str>, wait: bool) {
    validate_lang(lang);
    match lang {
        // validate_lang already exited if this is not macOS: obj_c/obj_cpp
        // are Unsupported everywhere else, so there is no second branch.
        "obj_c" | "obj_cpp" => {
            if compiler.is_some() {
                eprintln!("Error: --compiler is not valid for {lang}");
                eprintln!("  Objective-C requires apple-clang; it is the only toolchain that");
                eprintln!("  links Foundation and AppKit. Homebrew gcc provides gobjc but");
                eprintln!("  cannot link Apple frameworks.");
                std::process::exit(2);
            }
            install_objc_macos(wait);
        }
        "c" | "cpp" => install_native(lang, compiler, version),
        _ => unreachable!("validate_lang already rejected anything else"),
    }
}

pub fn use_compiler(lang: &str, compiler: &str) {
    validate_lang(lang);
    let mut entries: Vec<(String, String)> = read_toolchain_file().into_iter().filter(|(k, _)| k != lang).collect();
    entries.push((lang.to_string(), compiler.to_string()));
    write_toolchain_file(&entries);
    platform::status(&format!("toolchain for {lang} set to {compiler} (applied on the next 'cforge build')"));
}

pub fn default_toolchain() {
    if Path::new(TOOLCHAIN_FILE).exists() {
        if crate::flags::get().dry_run {
            println!("+ rm {TOOLCHAIN_FILE}");
        } else {
            fs::remove_file(TOOLCHAIN_FILE).ok();
        }
    }
    platform::status("toolchain mappings reset to system defaults.");
}

/// The bash version's `toolchain remove` was a bare package-manager
/// uninstall with no check that the compiler being removed isn't the last
/// one configured for a language — this refuses that case instead of
/// silently leaving a project unbuildable.
pub fn remove(compiler: &str) {
    let entries = read_toolchain_file();
    let still_needed: Vec<&str> = entries.iter().filter(|(_, v)| v == compiler).map(|(k, _)| k.as_str()).collect();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiler_for_reads_back_use_compiler() {
        crate::platform::in_scratch_dir("use", || {
            use_compiler("c", "gcc");
            assert_eq!(compiler_for("c"), Some("gcc".to_string()));
            assert_eq!(compiler_for("cpp"), None);
        });
    }

    /// toolchain.txt comes with the project, and even `doctor` runs the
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
    fn use_compiler_replaces_existing_entry_for_same_lang() {
        crate::platform::in_scratch_dir("replace", || {
            use_compiler("c", "gcc");
            use_compiler("c", "clang");
            let entries = read_toolchain_file();
            assert_eq!(entries.iter().filter(|(k, _)| k == "c").count(), 1);
            assert_eq!(compiler_for("c"), Some("clang".to_string()));
        });
    }
}
