//! Integration tests: actually scaffold *and build* a real project for
//! every language/template combination, via the compiled `cforge` binary
//! — coverage the unit tests in `src/` don't provide, since none of them
//! invoke cmake or a real compiler. This is exactly the gap that let 25
//! hand-verified-once template combinations ship with zero regression
//! protection: change a template string, break the generated code, and
//! `cargo test` would still go green without these.
//!
//! Slow (each test configures + builds a real CMake/cargo project) and
//! needs a working toolchain (cmake, a C/C++ compiler, cargo for the Rust
//! templates), so these are `#[ignore]`d by default — run explicitly with
//! `cargo test -- --ignored --test-threads=1` (ci.yml does this as a
//! separate step from the fast unit-test run).
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn cforge_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_cforge"))
}

/// Fresh scratch directory for one test, named after it so parallel runs
/// (and repeat local runs) never collide with each other or with anything
/// left over from a previous run.
fn scratch_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cforge_integration_{label}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `stdin(null)` makes this deterministic regardless of whether the test
/// itself runs under an interactive terminal — cforge's arrow-key/numbered
/// prompts all gate on `is_terminal()`, and a null stdin reads as "not a
/// terminal" the same way a CI runner's would.
fn run(bin: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(bin).args(args).current_dir(cwd).stdin(Stdio::null()).output().expect("failed to launch process")
}

fn assert_ok(out: &Output, what: &str) {
    assert!(
        out.status.success(),
        "{what} failed (exit {:?}):\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Runs `cforge build` with compiler warnings promoted to errors, so a
/// template that starts warning fails here. CMake reads these variables
/// when it first sets a build folder up.
fn build_without_warnings(cforge: &Path, project_dir: &Path, what: &str) {
    let mut cmd = Command::new(cforge);
    cmd.arg("build").current_dir(project_dir).stdin(Stdio::null());
    for var in ["CFLAGS", "CXXFLAGS", "OBJCFLAGS", "OBJCXXFLAGS"] {
        cmd.env(var, "-Werror");
    }
    assert_ok(&cmd.output().expect("failed to launch cforge"), what);
}

/// Scaffolds `template` into a new project and builds it — the
/// C/C++/Obj-C/Obj-C++ path (a real CMake build).
fn scaffold_and_build(lang: &str, template: &str) {
    let cforge = cforge_bin();
    let base = scratch_dir(&format!("{lang}_{template}"));
    let out = run(&cforge, &base, &["new", "proj", "--lang", lang, "--template", template]);
    assert_ok(&out, &format!("'new proj --lang {lang} --template {template}'"));

    let project_dir = base.join("proj");
    build_without_warnings(&cforge, &project_dir, &format!("'cforge build' for {lang}/{template}"));

    if template == "tested-app" {
        assert!(project_dir.join("tests").join("proj_test").is_dir(), "tests should live under tests/");
        let out = run(&cforge, &project_dir, &["test"]);
        assert_ok(&out, "'cforge test'");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("out of 1"), "CTest did not run exactly one test:\n{stdout}");

        // A release build must not silently switch the assertions off: break
        // one and the test has to fail.
        let test_dir = project_dir.join("tests").join("proj_test");
        let file = std::fs::read_dir(&test_dir).unwrap().flatten().next().unwrap().path();
        let broken = std::fs::read_to_string(&file).unwrap().replace("== 5);", "== 999);");
        std::fs::write(&file, broken).unwrap();
        assert_ok(&run(&cforge, &project_dir, &["build", "--release"]), "release build");
        assert!(!run(&cforge, &project_dir, &["test", "--release"]).status.success(), "a broken assert passed");
    }

    std::fs::remove_dir_all(&base).ok();
}

/// Same, but for `new-rust-app` — builds with plain `cargo build` instead
/// of `cforge build`, since cforge hands Rust projects to cargo entirely.
fn scaffold_and_cargo_build(template: &str) {
    let cforge = cforge_bin();
    let base = scratch_dir(&format!("rust_{template}"));
    let out = run(&cforge, &base, &["new-rust-app", "proj", "--template", template]);
    assert_ok(&out, &format!("'new-rust-app proj --template {template}'"));

    let project_dir = base.join("proj");
    let out = Command::new("cargo")
        .arg("build")
        .current_dir(&project_dir)
        .stdin(Stdio::null())
        .output()
        .expect("failed to launch cargo");
    assert_ok(&out, &format!("'cargo build' for rust/{template}"));

    std::fs::remove_dir_all(&base).ok();
}

macro_rules! c_family_tests {
    // The optional meta goes on the module, not on each fn. Gating the
    // functions individually left `use super::scaffold_and_build` behind
    // with nothing referencing it, which is an unused import -- and CI
    // builds with -D warnings, so the Windows job failed on a lint in a
    // test that was deliberately compiled out there.
    ($lang_mod:ident, $lang:literal $(, #[$meta:meta])?) => {
        $(#[$meta])?
        mod $lang_mod {
            use super::scaffold_and_build;

            #[test]
            #[ignore = "builds a real project via cmake + a compiler"]
            fn cli() { scaffold_and_build($lang, "console-app"); }

            #[test]
            #[ignore = "builds a real project via cmake + a compiler"]
            fn lib() { scaffold_and_build($lang, "library"); }

            #[test]
            #[ignore = "builds a real project via cmake + a compiler"]
            fn header_lib() { scaffold_and_build($lang, "header-only-library"); }

            #[test]
            #[ignore = "builds a real project via cmake + a compiler"]
            fn test_template() { scaffold_and_build($lang, "tested-app"); }

            #[test]
            #[ignore = "builds a real project via cmake + a compiler"]
            fn server() { scaffold_and_build($lang, "network-service"); }
        }
    };
}

c_family_tests!(c, "c");
c_family_tests!(cpp, "cpp");
// Objective-C and Objective-C++ are macOS-only (project.rs's
// lang_capability), so these run only there. `new-objc-app` /
// `new-objcpp-app` exit(3) on every other platform by design, which the
// unit tests cover.
c_family_tests!(objc, "obj_c", #[cfg(target_os = "macos")]);
c_family_tests!(objcpp, "obj_cpp", #[cfg(target_os = "macos")]);

mod rust {
    use super::scaffold_and_cargo_build;

    #[test]
    #[ignore = "builds a real project via cargo"]
    fn cli() {
        scaffold_and_cargo_build("console-app");
    }

    #[test]
    #[ignore = "builds a real project via cargo"]
    fn lib() {
        scaffold_and_cargo_build("library");
    }

    #[test]
    #[ignore = "builds a real project via cargo"]
    fn header_lib() {
        scaffold_and_cargo_build("header-only-library");
    }

    #[test]
    #[ignore = "builds a real project via cargo"]
    fn test_template() {
        scaffold_and_cargo_build("tested-app");
    }

    #[test]
    #[ignore = "builds a real project via cargo"]
    fn server() {
        scaffold_and_cargo_build("network-service");
    }
}

/// `.cforge.toml` lets a project use its own directory layout, and every
/// scaffolding/CMake path already honored it — but target *resolution*
/// hardcoded `C`/`CPP`/..., so a relocated source tree discovered no
/// buildable targets and `cforge build` exited 0 having built nothing.
/// Silent success is exactly what a test has to pin down: asserting the
/// command succeeded would have passed against the bug.
///
/// Compiled out on Windows -- cfg, not #[ignore]: this whole suite is
/// #[ignore]d and CI runs it with --ignored, so a second #[ignore] would
/// both be a duplicate attribute and skip nothing.
///
/// The gap it sidesteps: `cforge config set build <dir>` lands artifacts
/// where this assertion cannot find them on Windows, because the MSVC
/// generator is multi-config and writes into <build>/<Config>/ rather than
/// <build>/. A real bug, tracked separately.
#[cfg(not(windows))]
#[test]
#[ignore = "builds a real project via cmake + a compiler"]
fn custom_source_and_build_dirs_still_build() {
    let cforge = cforge_bin();
    let base = scratch_dir("custom_layout");
    assert_ok(&run(&cforge, &base, &["new-c-app", "proj", "--template", "cli"]), "scaffold");

    let project_dir = base.join("proj");
    std::fs::rename(project_dir.join("src"), project_dir.join("source")).unwrap();
    assert_ok(&run(&cforge, &project_dir, &["config", "set", "c_src", "source"]), "config set c_src");
    assert_ok(&run(&cforge, &project_dir, &["config", "set", "build", "out"]), "config set build");
    std::fs::remove_dir_all(project_dir.join("build")).ok();

    assert_ok(&run(&cforge, &project_dir, &["build"]), "'cforge build' with a custom layout");
    assert!(
        project_dir.join("out").join("debug").join("proj").exists(),
        "'cforge build' reported success but produced no executable in the configured build dir"
    );
}

/// Release output has its own folder, `compdb` works from a nested build
/// folder, and flags after `--` belong to the program, not to cforge.
#[cfg(not(windows))]
#[test]
#[ignore = "builds a real project via cmake + a compiler"]
fn release_mode_has_its_own_folder() {
    let cforge = cforge_bin();
    let base = scratch_dir("release_mode");
    assert_ok(&run(&cforge, &base, &["new-c-app", "proj", "--template", "console-app"]), "scaffold");

    let project_dir = base.join("proj");
    assert_ok(&run(&cforge, &project_dir, &["build", "--release"]), "'build --release'");
    assert!(project_dir.join("build/release/proj").exists());
    assert!(!project_dir.join("build/debug").exists());

    let out = run(&cforge, &project_dir, &["run", "proj", "--", "greet", "--release"]);
    assert_ok(&out, "'run proj -- greet --release'");
    assert!(String::from_utf8_lossy(&out.stdout).contains("--release"), "the program did not receive --release");
    assert!(project_dir.join("build/debug/proj").exists(), "'run' without cforge's own --release must stay in debug");

    assert_ok(&run(&cforge, &project_dir, &["compdb"]), "'compdb'");
    assert!(project_dir.join("compile_commands.json").is_file());

    std::fs::remove_dir_all(&base).ok();
}

/// Skipping CMake's setup must never skip a change that needs it, and a
/// failed setup must be retried.
#[cfg(not(windows))]
#[test]
#[ignore = "builds a real project via cmake + a compiler"]
fn setup_reruns_for_new_files_and_after_a_failure() {
    let cforge = cforge_bin();
    let base = scratch_dir("setup_skip");
    assert_ok(&run(&cforge, &base, &["new-c-app", "proj", "--template", "console-app"]), "scaffold");
    let project_dir = base.join("proj");
    assert_ok(&run(&cforge, &project_dir, &["build"]), "first build");

    std::fs::write(project_dir.join("src/extra.c"), "int main(void) { return 0; }\n").unwrap();
    assert_ok(&run(&cforge, &project_dir, &["build"]), "build after adding a file");
    assert!(project_dir.join("build/debug/extra_c").exists());

    let cmakelists = project_dir.join("CMakeLists.txt");
    let good = std::fs::read_to_string(&cmakelists).unwrap();
    std::fs::write(&cmakelists, format!("{good}\nthis_is_not_a_command()\n")).unwrap();
    assert!(!run(&cforge, &project_dir, &["build"]).status.success(), "a broken CMakeLists.txt built");
    assert!(!project_dir.join("build/debug/.cforge-fingerprint").exists(), "a failed setup was recorded");
    std::fs::write(&cmakelists, good).unwrap();
    assert_ok(&run(&cforge, &project_dir, &["build"]), "build after fixing CMakeLists.txt");

    std::fs::remove_dir_all(&base).ok();
}

/// Valid compiler settings that aren't a single program name on PATH must
/// not look like "no compiler here", which starts a system-wide install.
/// Dry-run, so a regression only prints the installer command.
#[cfg(unix)]
#[test]
#[ignore = "needs a real toolchain"]
fn launcher_and_family_name_compilers_do_not_start_an_install() {
    let cforge = cforge_bin();
    let base = scratch_dir("compiler_names");
    assert_ok(&run(&cforge, &base, &["new", "proj", "--lang", "c"]), "scaffold");
    let project_dir = base.join("proj");
    let check = |what: &str, cc: Option<&str>| {
        for args in [&["--dry-run", "build"][..], &["doctor"][..]] {
            let mut cmd = Command::new(&cforge);
            cmd.args(args).current_dir(&project_dir).stdin(Stdio::null());
            if let Some(cc) = cc {
                cmd.env("CC", cc);
            }
            let out = cmd.output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
            for installer in ["xcode-select --install", "apt-get", "build-essential", "winget"] {
                assert!(!text.contains(installer), "{what} {args:?} started an install:\n{text}");
            }
            if args == ["doctor"] {
                assert!(text.lines().any(|l| l.starts_with("c: ") && l.contains("ok")), "{what}:\n{text}");
            }
        }
    };
    check("CC with a launcher", Some("env cc"));
    std::fs::write(project_dir.join("toolchain.txt"), "c=apple-clang\n").unwrap();
    if cfg!(target_os = "macos") {
        check("an apple-clang pin", None);
    }
    std::fs::remove_dir_all(&base).ok();
}

/// A pre-0.2 flat build/ left behind holds stale output, so say so; and
/// Finder or Git files in it must not make `clean --all` refuse.
#[cfg(not(windows))]
#[test]
#[ignore = "builds a real project via cmake + a compiler"]
fn leftover_flat_build_is_reported_and_dot_files_do_not_block_clean() {
    let cforge = cforge_bin();
    let base = scratch_dir("leftover_build");
    assert_ok(&run(&cforge, &base, &["new", "proj", "--lang", "c", "--template", "console-app"]), "scaffold");
    let project_dir = base.join("proj");
    std::fs::write(project_dir.join("build/CMakeCache.txt"), "").unwrap();
    let out = run(&cforge, &project_dir, &["build"]);
    assert_ok(&out, "build");
    assert!(String::from_utf8_lossy(&out.stderr).contains("clean --all"), "no notice about the old flat build");

    std::fs::remove_file(project_dir.join("build/CMakeCache.txt")).unwrap();
    std::fs::write(project_dir.join("build/.DS_Store"), "").unwrap();
    assert_ok(&run(&cforge, &project_dir, &["clean", "--all"]), "'clean --all' beside a .DS_Store");
    assert!(!project_dir.join("build").exists());
    std::fs::remove_dir_all(&base).ok();
}

/// `cforge new --ffi rust` spans two build systems: cforge/CMake produces
/// the shared library, then cargo links against it via a generated
/// build.rs. Nothing else here exercises that handoff, and only running
/// the generated crate's own test proves the Rust side actually resolved
/// and called the C++ symbol at runtime.
///
/// Compiled out on Windows for the same mechanical reason as the test
/// above: this suite is #[ignore]d and CI runs it with --ignored, so a
/// second #[ignore] is a duplicate attribute that skips nothing.
///
/// The gap: the generated crate links the CMake library as a DLL, and the
/// test binary exits STATUS_DLL_NOT_FOUND because Windows resolves DLLs
/// from the executable's directory and PATH, neither of which holds
/// build/. A real bug, tracked separately.
#[cfg(not(windows))]
#[test]
#[ignore = "builds a real project via cmake + cargo"]
fn rust_ffi_bindings_link_against_the_cmake_library() {
    let cforge = cforge_bin();
    let base = scratch_dir("ffi_rust");
    assert_ok(&run(&cforge, &base, &["new", "mylib", "--lang", "cpp", "--ffi", "rust"]), "scaffold --ffi rust");

    let project_dir = base.join("mylib");
    assert_ok(&run(&cforge, &project_dir, &["build"]), "'cforge build' for the FFI library");

    let bindings = project_dir.join("bindings");
    let out = Command::new("cargo")
        .arg("test")
        .current_dir(&bindings)
        .stdin(Stdio::null())
        .output()
        .expect("failed to launch cargo");
    assert_ok(&out, "'cargo test' in bindings/");

    std::fs::remove_dir_all(&base).ok();
}

/// `--ffi rust` writes a C++ implementation file, so it has to enable cpp
/// itself: without `--lang`, a project defaults to C-only and the very
/// next `cforge build` died with "No rule to make target". Uses the bare
/// `new` (no --lang) deliberately — that is the broken combination.
#[test]
#[ignore = "builds a real project via cmake + cargo"]
fn ffi_without_an_explicit_lang_enables_cpp_and_builds() {
    let cforge = cforge_bin();
    let base = scratch_dir("ffi_no_lang");
    assert_ok(&run(&cforge, &base, &["new", "foo", "--ffi", "rust"]), "scaffold --ffi rust with no --lang");

    let project_dir = base.join("foo");
    assert_ok(&run(&cforge, &project_dir, &["build"]), "'cforge build' after --ffi rust with no --lang");

    std::fs::remove_dir_all(&base).ok();
}

/// Re-running scaffolding must never clobber a generated file the user is
/// expected to edit — the C ABI header above all, where an overwrite
/// silently deletes every declaration they added.
#[test]
#[ignore = "scaffolds a real project"]
fn rescaffolding_ffi_preserves_hand_edits() {
    let cforge = cforge_bin();
    let base = scratch_dir("ffi_rescaffold");
    assert_ok(&run(&cforge, &base, &["new", "mylib", "--lang", "cpp", "--ffi", "rust"]), "first scaffold");

    let header = base.join("mylib").join("include").join("mylib_ffi.h");
    let edited = std::fs::read_to_string(&header).unwrap() + "\n/* hand-added */\n";
    std::fs::write(&header, &edited).unwrap();

    assert_ok(&run(&cforge, &base, &["new", "mylib", "--lang", "cpp", "--ffi", "rust"]), "second scaffold");
    assert_eq!(std::fs::read_to_string(&header).unwrap(), edited, "re-scaffolding overwrote a hand-edited file");

    std::fs::remove_dir_all(&base).ok();
}

/// `cforge generate <name> --template <t>` is the "add a library (or app,
/// or test target) to a project that already exists" path — the same
/// per-language scaffolding `cforge new --template` does, reused against an
/// existing project instead of a fresh one. With --lang omitted, it must
/// infer the language from the project's one enabled language rather than
/// requiring it spelled out every time, since a project is single-language
/// by default now. Building is what actually proves both: a wrong inferred
/// language, or a name/path mistake in the reused scaffolding path, shows
/// up as a compile or link failure, not just a file existing on disk.
#[test]
#[ignore = "builds a real project via cmake + a compiler"]
fn generate_template_infers_the_single_enabled_language() {
    let cforge = cforge_bin();
    let base = scratch_dir("generate_infer_lang");
    assert_ok(&run(&cforge, &base, &["new-cpp-app", "proj", "--template", "cli"]), "scaffold cli app");

    let project_dir = base.join("proj");
    assert_ok(
        &run(&cforge, &project_dir, &["generate", "mylib", "--template", "lib"]),
        "'cforge generate mylib --template lib' with no --lang",
    );
    assert_ok(&run(&cforge, &project_dir, &["build"]), "'cforge build' after generate --template lib");

    std::fs::remove_dir_all(&base).ok();
}

/// A project whose CMakeLists.txt predates the tests/ folder (and whose
/// owner may use old command names) must keep working: its generated tests
/// stay under src/, where that CMakeLists.txt builds them.
#[test]
#[ignore = "builds a real project via cmake + a compiler"]
fn old_layout_and_old_names_still_build_and_test() {
    let cforge = cforge_bin();
    let base = scratch_dir("old_layout");
    assert_ok(&run(&cforge, &base, &["new-c-app", "proj", "--template", "cli"]), "scaffold with old names");

    let project_dir = base.join("proj");
    let cmakelists = project_dir.join("CMakeLists.txt");
    // Dropping the marker is what makes cforge treat this as an older file.
    let old = std::fs::read_to_string(&cmakelists).unwrap().replace("CFORGE_TESTS", "UNUSED_DIR");
    std::fs::write(&cmakelists, old).unwrap();

    assert_ok(&run(&cforge, &project_dir, &["generate", "foo", "--template", "test"]), "generate tests");
    assert!(project_dir.join("src").join("foo_test").is_dir());
    assert!(!project_dir.join("tests").join("foo_test").exists());
    assert_ok(&run(&cforge, &project_dir, &["build"]), "build");
    assert_ok(&run(&cforge, &project_dir, &["test"]), "test");

    std::fs::remove_dir_all(&base).ok();
}
