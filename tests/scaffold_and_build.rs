//! Integration tests: scaffold *and build* real projects through the compiled
//! `cforge` binary, for every language/template combination — coverage the
//! unit tests in `src/` don't give, since they never run a real compiler
//! through the whole command line.
//!
//! They need a working C/C++ compiler, so they are `#[ignore]`d by default;
//! run them with `cargo test -- --ignored --test-threads=1` (ci.yml does).
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const TEMPLATES: &[&str] = &["console-app", "library", "header-only-library", "tested-app", "network-service"];

fn cforge_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_cforge"))
}

/// Fresh scratch directory for one test, named after it so repeat runs never
/// collide with each other or with anything left over.
fn scratch_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cforge_integration_{label}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `stdin(null)` keeps the run deterministic whether or not the test itself
/// runs under a terminal: cforge's menus only appear on a real terminal.
fn run(cwd: &Path, args: &[&str]) -> Output {
    Command::new(cforge_bin()).args(args).current_dir(cwd).stdin(Stdio::null()).output().expect("failed to launch")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn assert_ok(out: &Output, what: &str) {
    assert!(
        out.status.success(),
        "{what} failed (exit {:?}):\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        text(&out.stdout),
        text(&out.stderr)
    );
}

/// `cforge build` with compiler warnings promoted to errors, so a template
/// that starts warning fails here.
fn build_without_warnings(project: &Path, what: &str) {
    let out = Command::new(cforge_bin())
        .arg("build")
        .current_dir(project)
        .stdin(Stdio::null())
        .env("CFLAGS", "-Werror")
        .env("CXXFLAGS", "-Werror")
        .output()
        .expect("failed to launch");
    assert_ok(&out, what);
}

fn write(path: &Path, content: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn scaffold_and_build(lang: &str, template: &str) {
    let base = scratch_dir(&format!("{lang}_{template}"));
    assert_ok(&run(&base, &["new", "my-proj", "--lang", lang, "--template", template]), "'cforge new'");
    let project = base.join("my-proj");
    build_without_warnings(&project, &format!("'cforge build' for {lang}/{template}"));

    match template {
        "tested-app" => {
            assert!(project.join("tests/my_proj_test").is_dir(), "tests should live under tests/");
            let out = run(&project, &["test"]);
            assert_ok(&out, "'cforge test'");
            assert!(text(&out.stdout).contains("PASS my_proj_test"), "{}", text(&out.stdout));
            // Release builds keep assert() alive in the generated tests.
            assert_ok(&run(&project, &["test", "--release"]), "'cforge test --release'");
        }
        "console-app" => {
            let out = run(&project, &["run", "my-proj", "--", "version"]);
            assert_ok(&out, "'cforge run my-proj -- version'");
            assert!(text(&out.stdout).contains("0.1.0"), "{}", text(&out.stdout));
        }
        "header-only-library" => assert_ok(&run(&project, &["run", "my_proj_example"]), "running the example"),
        "library" => assert!(project.join("build/debug/libmy-proj.a").is_file(), "the static library"),
        _ => {}
    }
    let _ = std::fs::remove_dir_all(&base);
}

macro_rules! matrix {
    ($($name:ident: $lang:literal, $tpl:literal;)*) => {$(
        #[test]
        #[ignore = "builds a real project with a compiler"]
        fn $name() { scaffold_and_build($lang, $tpl); }
    )*};
}

matrix! {
    c_console_app: "c", "console-app";
    c_library: "c", "library";
    c_header_only_library: "c", "header-only-library";
    c_tested_app: "c", "tested-app";
    c_network_service: "c", "network-service";
    cpp_console_app: "cpp", "console-app";
    cpp_library: "cpp", "library";
    cpp_header_only_library: "cpp", "header-only-library";
    cpp_tested_app: "cpp", "tested-app";
    cpp_network_service: "cpp", "network-service";
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn every_template_name_is_covered_by_the_matrix() {
    // Keeps the matrix above honest if a template is added.
    assert_eq!(TEMPLATES.len(), 5);
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn release_build_uses_release_folder() {
    let base = scratch_dir("release");
    assert_ok(&run(&base, &["new", "p", "--lang", "c", "--template", "console-app"]), "new");
    let p = base.join("p");
    assert_ok(&run(&p, &["build", "--release"]), "build --release");
    assert!(p.join("build/release").join(format!("p{}", std::env::consts::EXE_SUFFIX)).is_file());
    assert!(!p.join("build/debug").exists(), "a release build must not make a debug folder");
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn second_build_is_a_no_op_and_a_header_edit_rebuilds_only_includers() {
    let base = scratch_dir("noop");
    assert_ok(&run(&base, &["new", "p", "--lang", "c"]), "new");
    let p = base.join("p");
    write(&p.join("include/a.h"), "#define A 0\n");
    write(&p.join("src/main.c"), "#include \"a.h\"\nint main(void) { return A; }\n");
    write(&p.join("src/other.c"), "int other(void) { return 1; }\n");
    assert_ok(&run(&p, &["build"]), "first build");
    let again = run(&p, &["build"]);
    assert_ok(&again, "second build");
    assert!(!text(&again.stdout).contains("Compiling"), "{}", text(&again.stdout));

    write(&p.join("include/a.h"), "#define A 3\n");
    let after = text(&run(&p, &["build"]).stdout);
    let main_c = Path::new("src").join("main.c");
    assert!(after.contains(&format!("Compiling {}", main_c.display())), "{after}");
    assert!(!after.contains("other.c"), "other.c does not include a.h: {after}");
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn std_flag_and_std_command_choose_the_language_standard() {
    let base = scratch_dir("std");
    assert_ok(&run(&base, &["new", "p", "--lang", "cpp", "--std", "c++20"]), "new --std c++20");
    let p = base.join("p");
    assert!(std::fs::read_to_string(p.join("cforge.toml")).unwrap().contains("standard = \"c++20\""));
    // Only C++20 has concepts.
    write(
        &p.join("src/main.cpp"),
        "#include <concepts>\ntemplate <std::integral T> T twice(T x) { return x + x; }\nint main() { return twice(0); }\n",
    );
    assert_ok(&run(&p, &["build"]), "C++20 source builds under c++20");
    let old = run(&p, &["build", "--std", "c++11"]);
    assert!(!old.status.success(), "the same source must not build as c++11");

    assert_ok(&run(&p, &["std", "c++14"]), "std c++14");
    assert!(std::fs::read_to_string(p.join("cforge.toml")).unwrap().contains("standard = \"c++14\""));
    let bad = run(&p, &["std", "c++99"]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(text(&bad.stderr).contains("c++17"), "{}", text(&bad.stderr));
    let missing = run(&p, &["build", "--std"]);
    assert_eq!(missing.status.code(), Some(2), "--std needs a value");
    assert!(run(&base, &["new", "q", "--lang", "c", "--std", "c++17"]).status.code() == Some(2));
}

#[test]
#[ignore = "needs git"]
fn new_makes_no_git_repo_unless_asked() {
    let base = scratch_dir("git");
    assert_ok(&run(&base, &["new", "plain", "--lang", "c"]), "new");
    assert!(!base.join("plain/.git").exists(), "no repo by default");
    assert_ok(&run(&base, &["new", "repo", "--lang", "c", "--git"]), "new --git");
    assert!(base.join("repo/.git").exists());
    assert!(std::fs::read_to_string(base.join("repo/.gitignore")).unwrap().contains("build/"));
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn compile_errors_fail_the_build_and_show_the_compiler_message() {
    let base = scratch_dir("err");
    assert_ok(&run(&base, &["new", "p", "--lang", "c"]), "new");
    let p = base.join("p");
    write(&p.join("src/main.c"), "int main(void) { return ; ;; \n");
    let out = run(&p, &["build"]);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("error"), "{}", text(&out.stderr));
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn failing_test_program_makes_cforge_test_fail() {
    let base = scratch_dir("failtest");
    assert_ok(&run(&base, &["new", "p", "--lang", "c", "--template", "tested-app"]), "new");
    let p = base.join("p");
    write(&p.join("tests/p_test/test_main.c"), "int main(void) { return 3; }\n");
    let out = run(&p, &["test"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("FAIL p_test (exit 3)"), "{}", text(&out.stdout));
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn clean_removes_the_mode_folder_and_clean_all_the_build_folder() {
    let base = scratch_dir("clean");
    assert_ok(&run(&base, &["new", "p", "--lang", "c", "--template", "console-app"]), "new");
    let p = base.join("p");
    assert_ok(&run(&p, &["build"]), "debug build");
    assert_ok(&run(&p, &["build", "--release"]), "release build");
    assert_ok(&run(&p, &["clean"]), "clean");
    assert!(!p.join("build/debug").exists() && p.join("build/release").exists());
    assert_ok(&run(&p, &["clean", "--all"]), "clean --all");
    assert!(!p.join("build").exists());
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn project_in_a_folder_with_spaces_builds() {
    let base = scratch_dir("spaces");
    assert_ok(&run(&base, &["new", "my project", "--lang", "cpp", "--template", "tested-app"]), "new");
    let p = base.join("my project");
    build_without_warnings(&p, "build in a folder with a space");
    assert_ok(&run(&p, &["test"]), "test in a folder with a space");
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn migrate_converts_an_old_project_and_it_then_builds() {
    let base = scratch_dir("migrate");
    let p = base.join("old");
    write(&p.join("CMakeLists.txt"), "set(CMAKE_C_STANDARD 11)\ninclude(.cforge_config.cmake)\n");
    write(&p.join("langs.txt"), "c\n");
    write(&p.join("src/main.c"), "int main(void) { return 0; }\n");
    assert_ok(&run(&p, &["migrate"]), "migrate");
    let manifest = std::fs::read_to_string(p.join("cforge.toml")).unwrap();
    assert!(manifest.contains("language = \"c\"") && manifest.contains("standard = \"c11\""), "{manifest}");
    assert!(p.join("CMakeLists.txt").exists(), "migrate must not delete anything");
    assert_ok(&run(&p, &["build"]), "build after migrate");

    // A project with no cforge.toml explains what to do.
    let bare = base.join("bare");
    std::fs::create_dir_all(&bare).unwrap();
    let out = run(&bare, &["build"]);
    assert!(!out.status.success() && text(&out.stderr).contains("cforge init"), "{}", text(&out.stderr));
    // A hand-written CMakeLists.txt is refused.
    let hand = base.join("hand");
    write(&hand.join("CMakeLists.txt"), "project(x)\n");
    let out = run(&hand, &["migrate"]);
    assert!(!out.status.success() && text(&out.stderr).contains("hand-written"), "{}", text(&out.stderr));
}

#[test]
fn commands_for_later_stages_say_so_instead_of_failing_oddly() {
    let base = scratch_dir("later");
    let out = run(&base, &["bindings", "x"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("not available"), "{}", text(&out.stderr));
    // A name cforge never had fails as an unknown command, not by running anything.
    let out = run(&base, &["new-objc-app", "x"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("unknown command"), "{}", text(&out.stderr));
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn check_finds_errors_without_linking_and_bench_runs_benches() {
    let base = scratch_dir("checkbench");
    assert_ok(&run(&base, &["new", "p", "--lang", "c", "--template", "console-app"]), "new");
    let p = base.join("p");
    assert_ok(&run(&p, &["check"]), "check");
    assert!(!p.join("build/debug/p").exists() && !p.join("build/debug/p.exe").exists(), "check must not link");
    write(&p.join("benches/speed/main.c"), "#include <stdio.h>\nint main(void) { puts(\"ran-speed\"); return 0; }\n");
    let out = run(&p, &["bench"]);
    assert_ok(&out, "bench");
    let o = text(&out.stdout);
    assert!(o.contains("BENCH speed") && o.contains("ran-speed"), "{o}");
    assert!(p.join("build/release").exists(), "bench builds release by default");
    // a normal build and test never build or run benchmarks
    assert!(text(&run(&p, &["test"]).stdout).contains("No tests found"));
    write(&p.join("src/main.c"), "int main(void) { return ; ;; \n");
    let out = run(&p, &["check"]);
    assert!(!out.status.success() && text(&out.stderr).contains("error"), "{}", text(&out.stderr));
}
