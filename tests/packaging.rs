//! Package, install and doctor through the compiled `cforge` binary.
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[allow(dead_code)]
#[path = "../src/sha256.rs"]
mod sha256;
#[allow(dead_code)]
#[path = "../src/deps/testserver.rs"]
mod testserver;
use testserver::{tar_gz, Reply, Server};

fn scratch_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cforge_packaging_{label}_{}", std::process::id()));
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
        .env("CFORGE_ALLOW_LOOPBACK_HTTP", "1")
        .output()
        .expect("failed to launch")
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn ok(out: &Output, what: &str) -> String {
    assert!(out.status.success(), "{what} failed:\nstdout:\n{}\nstderr:\n{}", text(&out.stdout), text(&out.stderr));
    text(&out.stdout)
}

fn new_project(label: &str, lang: &str, template: Option<&str>) -> (PathBuf, PathBuf) {
    let base = scratch_dir(label);
    let mut args = vec!["new", "app", "--lang", lang];
    if let Some(t) = template {
        args.extend(["--template", t]);
    }
    ok(&run(&base, &args), "new");
    (base.clone(), base.join("app"))
}

fn extract(archive: &Path) -> Vec<String> {
    let gz = flate2::read::GzDecoder::new(std::fs::File::open(archive).unwrap());
    tar::Archive::new(gz)
        .entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
        .collect()
}

fn package_file(dir: &Path) -> PathBuf {
    std::fs::read_dir(dir.join("build/package"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.to_string_lossy().ends_with(".tar.gz") || p.to_string_lossy().ends_with(".zip"))
        .expect("a package file")
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn package_contains_the_program_and_twice_is_identical() {
    let (_, app) = new_project("pkgbin", "c", Some("console-app"));
    ok(&run(&app, &["package"]), "package");
    let file = package_file(&app);
    if file.to_string_lossy().ends_with(".tar.gz") {
        let names = extract(&file);
        assert!(names.iter().any(|n| n.ends_with("/bin/app")), "{names:?}");
        assert!(!names.iter().any(|n| n.contains("/tests/") || n.ends_with(".o")), "{names:?}");
    }
    let first = std::fs::read(&file).unwrap();
    ok(&run(&app, &["package"]), "package again");
    assert_eq!(first, std::fs::read(&file).unwrap(), "same inputs, same bytes");
    assert!(app
        .join("build/package")
        .read_dir()
        .unwrap()
        .flatten()
        .any(|e| e.path().to_string_lossy().ends_with(".sha256")));
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn package_of_a_library_ships_headers_and_archive() {
    let (_, app) = new_project("pkglib", "c", Some("library"));
    ok(&run(&app, &["package"]), "package");
    let file = package_file(&app);
    if file.to_string_lossy().ends_with(".tar.gz") {
        let names = extract(&file);
        assert!(names.iter().any(|n| n.ends_with("/lib/libapp.a")), "{names:?}");
        assert!(names.iter().any(|n| n.contains("/include/") && n.ends_with(".h")), "{names:?}");
    }
}

#[test]
fn package_of_a_project_with_nothing_to_ship_fails_plainly() {
    let base = scratch_dir("nothing");
    ok(&run(&base, &["init", "--lang", "c"]), "init");
    let toml =
        std::fs::read_to_string(base.join("cforge.toml")).unwrap().replace("kind = \"bin\"", "kind = \"header-only\"");
    std::fs::write(base.join("cforge.toml"), toml).unwrap();
    let _ = std::fs::remove_dir_all(base.join("include"));
    let out = run(&base, &["package"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("nothing to ship"), "{}", text(&out.stderr));
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn install_then_run_from_the_prefix_then_uninstall() {
    let (base, app) = new_project("install", "c", Some("console-app"));
    let prefix = base.join("prefix");
    let p = prefix.to_string_lossy().into_owned();
    ok(&run(&app, &["install", "--prefix", &p]), "install");
    let exe = prefix.join("bin").join(format!("app{}", std::env::consts::EXE_SUFFIX));
    assert!(Command::new(&exe).output().unwrap().status.code().is_some(), "the installed program runs");
    assert!(prefix.join("share/cforge/receipts/app.toml").is_file());
    ok(&run(&app, &["install", "--prefix", &p]), "reinstall over its own files");
    ok(&run(&app, &["uninstall", "app", "--prefix", &p]), "uninstall");
    assert!(!exe.exists() && !prefix.join("share/cforge/receipts/app.toml").exists());
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn install_never_overwrites_or_touches_what_it_did_not_install() {
    let (base, app) = new_project("foreign", "c", Some("console-app"));
    let prefix = base.join("prefix");
    std::fs::create_dir_all(prefix.join("bin")).unwrap();
    let mine = prefix.join("bin").join(format!("app{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&mine, "my own program").unwrap();
    let p = prefix.to_string_lossy().into_owned();
    let out = run(&app, &["install", "--prefix", &p]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("--force"), "{}", text(&out.stderr));
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "my own program");
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn install_from_url_then_uninstall_and_a_second_install_is_cached() {
    let base = scratch_dir("fromurl");
    let server = Server::start();
    let toml = "[project]\nname = \"tool\"\nlanguage = \"c\"\nkind = \"bin\"\n";
    let bytes = tar_gz(&[("cforge.toml", toml.as_bytes()), ("src/main.c", b"int main(void) { return 0; }\n")]);
    server.route("/tool.tgz", Reply::Body(bytes.clone()));
    let (url, sha, prefix) = (server.url("/tool.tgz"), sha256::hex(&bytes), base.join("prefix"));
    let p = prefix.to_string_lossy().into_owned();
    let out = ok(&run(&base, &["install", "--url", &url, "--sha256", &sha, "--prefix", &p]), "install");
    assert!(out.contains(&sha), "the archive hash is printed: {out}");
    let exe = prefix.join("bin").join(format!("tool{}", std::env::consts::EXE_SUFFIX));
    assert!(Command::new(&exe).status().unwrap().success());
    let hits = server.hits();
    ok(&run(&base, &["install", "--url", &url, "--sha256", &sha, "--prefix", &p]), "install again");
    assert_eq!(server.hits(), hits, "the second install downloads nothing");
    ok(&run(&base, &["uninstall", "tool", "--prefix", &p]), "uninstall");
    assert!(!exe.exists());
}

#[test]
fn install_from_source_needs_a_hash_or_a_pinned_tag_and_https() {
    let base = scratch_dir("srcargs");
    for args in [
        &["install", "--url", "https://example.org/a.tgz"][..],
        &["install", "--git", "https://github.com/o/r"],
        &["install", "--url", "http://example.org/a.tgz", "--sha256", &"0".repeat(64)],
    ] {
        let out = run(&base, args);
        assert!(!out.status.success(), "{args:?}");
        assert!(
            text(&out.stderr).contains("--sha256")
                || text(&out.stderr).contains("--tag")
                || text(&out.stderr).contains("https"),
            "{}",
            text(&out.stderr)
        );
    }
}

#[test]
fn doctor_exits_1_on_a_problem_and_names_it() {
    let base = scratch_dir("doctor");
    ok(&run(&base, &["init", "--lang", "c"]), "init");
    let toml = std::fs::read_to_string(base.join("cforge.toml"))
        .unwrap()
        .replace("[dependencies]", "[dependencies]\nnosuchlib = { system = true }");
    std::fs::write(base.join("cforge.toml"), toml).unwrap();
    let out = run(&base, &["doctor"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stdout));
    assert!(text(&out.stdout).contains("nosuchlib") && text(&out.stdout).contains("problem"), "{}", text(&out.stdout));
}

#[test]
fn a_missing_format_or_lint_tool_prints_one_hint_and_exits_1() {
    let base = scratch_dir("notool");
    ok(&run(&base, &["init", "--lang", "c"]), "init");
    for cmd in ["fmt", "lint"] {
        let out = Command::new(env!("CARGO_BIN_EXE_cforge"))
            .arg(cmd)
            .current_dir(&base)
            .stdin(Stdio::null())
            .env("PATH", "")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{cmd}");
        let e = text(&out.stderr);
        assert!(e.contains("was not found") && e.contains("Install it"), "{cmd}: {e}");
    }
}

/// CMake is only named where cforge deals with projects made for it: `migrate`,
/// the hint in `build.rs` that points such a project at `cforge migrate`, and
/// `generate.rs`, which reads the `#cmakedefine` lines of the header templates libraries ship.
#[test]
fn no_cmake_wording_outside_migrate() {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let mut files = Vec::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    let mut hits = Vec::new();
    for f in files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        if name == "migrate.rs" || name == "generate.rs" {
            continue;
        }
        for (i, line) in std::fs::read_to_string(&f).unwrap().lines().enumerate() {
            let allowed = name == "build.rs" && line.contains("CMakeLists.txt").then_some(()).is_some();
            if line.to_lowercase().contains("cmake") && !allowed {
                hits.push(format!("{name}:{}: {}", i + 1, line.trim()));
            }
        }
    }
    assert!(hits.is_empty(), "stray CMake wording:\n{}", hits.join("\n"));
}
