//! Library commands through the compiled `cforge` binary. The tests here need
//! neither a compiler nor a network.
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn scratch_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cforge_libraries_{label}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cforge"))
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .env("CFORGE_CACHE", cwd.join("cache"))
        .output()
        .expect("failed to launch")
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn project(label: &str) -> PathBuf {
    let dir = scratch_dir(label);
    let out = run(&dir, &["init", "--lang", "c"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    dir
}

#[test]
fn a_bare_add_is_a_usage_error_showing_the_three_forms() {
    let d = project("bare");
    for args in [
        &["add", "z"][..],
        &["add", "z", "--url", "https://x.org/a.tgz"],
        &["add", "z", "--git", "https://github.com/o/z"],
    ] {
        let out = run(&d, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let e = text(&out.stderr);
        assert!(e.contains("--git <url>") && e.contains("--sha256") && e.contains("--system"), "{e}");
    }
}

#[test]
fn add_refuses_http_to_a_remote_host_and_a_name_like_the_project() {
    let d = project("refuse");
    let out = run(&d, &["add", "z", "--url", "http://example.com/z.tgz", "--sha256", &"0".repeat(64)]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("https"), "{}", text(&out.stderr));
    let name = d.file_name().unwrap().to_string_lossy().into_owned();
    let _ = name;
    let toml = std::fs::read_to_string(d.join("cforge.toml")).unwrap();
    let project_name = toml.lines().find_map(|l| l.strip_prefix("name = ")).unwrap().trim_matches('"').to_string();
    let out = run(&d, &["add", &project_name, "--system"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("same name as the project"), "{}", text(&out.stderr));
    assert!(
        !std::fs::read_to_string(d.join("cforge.toml")).unwrap().contains("[dependencies."),
        "the manifest is unchanged"
    );
}

#[test]
fn a_system_dependency_can_be_added_removed_and_listed() {
    let d = project("system");
    assert!(run(&d, &["add", "m", "--system"]).status.success());
    assert!(std::fs::read_to_string(d.join("cforge.lock")).unwrap().contains("name = \"m\""));
    let tree = text(&run(&d, &["tree"]).stdout);
    assert!(tree.contains("m  system"), "{tree}");
    assert!(run(&d, &["remove", "m"]).status.success());
    assert!(!std::fs::read_to_string(d.join("cforge.lock")).unwrap().contains("name = \"m\""));
    let out = run(&d, &["remove", "m"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("no dependency named"), "{}", text(&out.stderr));
}

#[test]
fn the_same_name_from_two_sources_is_an_error_naming_both() {
    let d = project("twice");
    let toml = std::fs::read_to_string(d.join("cforge.toml"))
        .unwrap()
        .replace("[dependencies]", "[dependencies]\nz = { system = true }")
        .replace("[dev-dependencies]", "[dev-dependencies]\nz = { git = \"https://github.com/o/z\", tag = \"1\" }");
    std::fs::write(d.join("cforge.toml"), toml).unwrap();
    let out = run(&d, &["lock"]);
    assert_eq!(out.status.code(), Some(1));
    let e = text(&out.stderr);
    assert!(e.contains("\"z\"") && e.contains("[dependencies]") && e.contains("[dev-dependencies]"), "{e}");
}

#[test]
fn list_search_and_deps_point_to_tree_and_add() {
    let d = project("gone");
    for cmd in ["list", "search", "deps"] {
        let e = text(&run(&d, &[cmd]).stderr);
        assert!(e.contains("cforge tree") && e.contains("cforge add"), "{cmd}: {e}");
    }
}
