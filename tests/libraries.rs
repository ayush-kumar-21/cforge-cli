//! Library commands through the compiled `cforge` binary. The tests here need
//! neither a compiler nor a network.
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
        .env("CFORGE_ALLOW_LOOPBACK_HTTP", "1")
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
fn locked_and_frozen_forbid_commands_that_change_dependencies() {
    let d = project("lockedcmds");
    for flag in ["--locked", "--frozen"] {
        for cmd in [&["add", "m", "--system"][..], &["lock"], &["update"], &["remove", "m"]] {
            let mut args = cmd.to_vec();
            args.push(flag);
            let out = run(&d, &args);
            assert_eq!(out.status.code(), Some(1), "{args:?}");
            assert!(text(&out.stderr).contains(flag), "{args:?}: {}", text(&out.stderr));
        }
    }
    assert!(
        !d.join("cforge.lock").is_file()
            || !std::fs::read_to_string(d.join("cforge.lock")).unwrap().contains("name = \"m\"")
    );
    std::fs::write(
        d.join("cforge.toml"),
        std::fs::read_to_string(d.join("cforge.toml"))
            .unwrap()
            .replace("[dependencies]", "[dependencies]\nm = { system = true }"),
    )
    .unwrap();
    let out = run(&d, &["sync", "--locked"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("out of date"), "{}", text(&out.stderr));
    assert!(
        !std::fs::read_to_string(d.join("cforge.lock")).unwrap().contains("name = \"m\""),
        "--locked never writes the lock"
    );
}

#[test]
fn list_search_and_deps_point_to_tree_and_add() {
    let d = project("gone");
    for cmd in ["list", "search", "deps"] {
        let e = text(&run(&d, &[cmd]).stderr);
        assert!(e.contains("cforge tree") && e.contains("cforge add"), "{cmd}: {e}");
    }
}

// ---- end to end: a real compiler and a local server (`--ignored`) ----

fn cforge_in(dir: &Path, cache: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cforge"))
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .env("CFORGE_CACHE", cache)
        .env("CFORGE_ALLOW_LOOPBACK_HTTP", "1")
        .output()
        .expect("failed to launch")
}

fn ok(out: &Output, what: &str) -> String {
    assert!(out.status.success(), "{what} failed:\nstdout:\n{}\nstderr:\n{}", text(&out.stdout), text(&out.stderr));
    text(&out.stdout)
}

struct World {
    base: PathBuf,
    cache: PathBuf,
    server: Server,
}

fn world(label: &str) -> World {
    let base = scratch_dir(label);
    World { cache: base.join("shared-cache"), base, server: Server::start() }
}

impl World {
    /// Serves `files` as `/<name>.tgz` and returns (url, sha256).
    fn publish(&self, name: &str, files: &[(&str, &str)]) -> (String, String) {
        let bytes = tar_gz(&files.iter().map(|(n, c)| (*n, c.as_bytes())).collect::<Vec<_>>());
        self.server.route(&format!("/{name}.tgz"), Reply::Body(bytes.clone()));
        (self.server.url(&format!("/{name}.tgz")), sha256::hex(&bytes))
    }

    /// A new project `<label>` in this world with `main` as its program.
    fn project(&self, label: &str, lang: &str, main: &str) -> PathBuf {
        let out = cforge_in(&self.base, &self.cache, &["new", label, "--lang", lang]);
        ok(&out, "new");
        let dir = self.base.join(label);
        let file = if lang == "c" { "src/main.c" } else { "src/main.cpp" };
        std::fs::write(dir.join(file), main).unwrap();
        dir
    }

    fn cforge(&self, dir: &Path, args: &[&str]) -> Output {
        cforge_in(dir, &self.cache, args)
    }
}

fn add_url(w: &World, dir: &Path, name: &str, url: &str, sha: &str) {
    ok(&w.cforge(dir, &["add", name, "--url", url, "--sha256", sha]), "add");
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn c_project_uses_a_tarball_library_with_a_build_table() {
    let w = world("tarball");
    let (url, sha) = w.publish("zed", &[("zed.c", "int zed(void) { return 42; }\n"), ("zed.h", "int zed(void);\n")]);
    let dir = w.project(
        "app",
        "c",
        "#include <stdio.h>\n#include <zed.h>\nint main(void) { printf(\"zed=%d\\n\", zed()); return 0; }\n",
    );
    let toml = std::fs::read_to_string(dir.join("cforge.toml")).unwrap().replace(
        "[dependencies]",
        &format!("[dependencies.zed]\nurl = \"{url}\"\nsha256 = \"{sha}\"\n[dependencies.zed.build]\nsources = [\"*.c\"]\ninclude = [\".\"]\n"),
    );
    std::fs::write(dir.join("cforge.toml"), toml).unwrap();
    let out = ok(&w.cforge(&dir, &["run", "app"]), "run");
    assert!(out.contains("zed=42"), "{out}");
    assert!(std::fs::read_to_string(dir.join("cforge.lock")).unwrap().contains(&sha));
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn a_library_that_ships_as_shared_is_used_as_a_static_one() {
    let w = world("sharedasdep");
    let manifest = "[project]\nname = \"sh\"\nlanguage = \"c\"\nkind = \"shared\"\n";
    let (url, sha) = w.publish(
        "sh",
        &[("cforge.toml", manifest), ("src/sh.c", "int sh(void) { return 9; }\n"), ("include/sh.h", "int sh(void);\n")],
    );
    let dir = w.project(
        "app",
        "c",
        "#include <stdio.h>\n#include <sh.h>\nint main(void) { printf(\"sh=%d\\n\", sh()); return 0; }\n",
    );
    add_url(&w, &dir, "sh", &url, &sha);
    let out = ok(&w.cforge(&dir, &["run", "app"]), "run");
    assert!(out.contains("sh=9"), "{out}");
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn cpp_project_uses_a_header_only_library() {
    let w = world("headeronly");
    let (url, sha) = w.publish("tiny", &[("include/tiny.hpp", "inline int tiny() { return 7; }\n")]);
    let dir = w.project(
        "app",
        "cpp",
        "#include <iostream>\n#include <tiny.hpp>\nint main() { std::cout << \"tiny=\" << tiny() << \"\\n\"; }\n",
    );
    add_url(&w, &dir, "tiny", &url, &sha);
    let out = ok(&w.cforge(&dir, &["run", "app"]), "run");
    assert!(out.contains("tiny=7"), "{out}");
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn library_with_its_own_cforge_toml_and_a_transitive_dependency() {
    let w = world("transitive");
    let manifest =
        |name: &str, extra: &str| format!("[project]\nname = \"{name}\"\nlanguage = \"c\"\nkind = \"lib\"\n{extra}");
    let (low_url, low_sha) = w.publish(
        "low",
        &[
            ("cforge.toml", &manifest("low", "")),
            ("src/low.c", "int low(void) { return 1; }\n"),
            ("include/low.h", "int low(void);\n"),
        ],
    );
    let mid_extra = format!("[dependencies]\nlow = {{ url = \"{low_url}\", sha256 = \"{low_sha}\" }}\n");
    let (mid_url, mid_sha) = w.publish(
        "mid",
        &[
            ("cforge.toml", &manifest("mid", &mid_extra)),
            ("src/mid.c", "#include <low.h>\nint mid(void) { return low() + 10; }\n"),
            ("include/mid.h", "int mid(void);\n"),
        ],
    );
    let dir = w.project(
        "app",
        "c",
        "#include <stdio.h>\n#include <mid.h>\nint main(void) { printf(\"mid=%d\\n\", mid()); return 0; }\n",
    );
    // A library's own libraries must come from the project's own manifest host too:
    // the project names `low` itself, with the same source mid uses.
    add_url(&w, &dir, "low", &low_url, &low_sha);
    add_url(&w, &dir, "mid", &mid_url, &mid_sha);
    let out = ok(&w.cforge(&dir, &["run", "app"]), "run");
    assert!(out.contains("mid=11"), "{out}");
    let tree = ok(&w.cforge(&dir, &["tree"]), "tree");
    assert!(tree.contains("\n  mid  ") && tree.contains("\n    low  "), "{tree}");
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn a_library_cannot_pull_in_a_local_server_of_its_own() {
    let w = world("ssrf");
    let manifest =
        |name: &str, extra: &str| format!("[project]\nname = \"{name}\"\nlanguage = \"c\"\nkind = \"lib\"\n{extra}");
    let (low_url, low_sha) =
        w.publish("low", &[("cforge.toml", &manifest("low", "")), ("src/low.c", "int low(void) { return 1; }\n")]);
    let extra = format!("[dependencies]\nlow = {{ url = \"{low_url}\", sha256 = \"{low_sha}\" }}\n");
    let (mid_url, mid_sha) =
        w.publish("mid", &[("cforge.toml", &manifest("mid", &extra)), ("src/mid.c", "int mid(void) { return 2; }\n")]);
    let dir = w.project("app", "c", "int main(void) { return 0; }\n");
    add_url(&w, &dir, "mid", &mid_url, &mid_sha);
    let out = w.cforge(&dir, &["build"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("internal address"), "{}", text(&out.stderr));
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn tampered_server_content_is_refused_after_locking() {
    let w = world("tamper");
    let (url, sha) = w.publish("zed", &[("zed.c", "int zed(void) { return 1; }\n"), ("zed.h", "int zed(void);\n")]);
    let dir = w.project("app", "c", "#include <zed.h>\nint main(void) { return zed() - 1; }\n");
    add_url(&w, &dir, "zed", &url, &sha);
    let _ = std::fs::remove_dir_all(&w.cache);
    w.server.route(
        "/zed.tgz",
        Reply::Body(tar_gz(&[("zed.c", b"int zed(void) { return 99; }\n"), ("zed.h", b"int zed(void);\n")])),
    );
    let out = w.cforge(&dir, &["build"]);
    assert_eq!(out.status.code(), Some(1));
    let e = text(&out.stderr);
    assert!(e.contains("zed") && (e.contains("does not match") || e.contains("sha256")), "{e}");
    assert!(
        !w.cache.join("sources").exists() || std::fs::read_dir(w.cache.join("sources")).unwrap().count() == 0,
        "nothing tampered was kept"
    );
}

/// A tar whose only entry is named `name`, written byte by byte (the tar
/// builder refuses such names).
fn raw_tar_gz(name: &str, body: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut header = [0u8; 512];
    header[..name.len()].copy_from_slice(name.as_bytes());
    header[100..107].copy_from_slice(b"0000644");
    header[108..115].copy_from_slice(b"0000000");
    header[116..123].copy_from_slice(b"0000000");
    header[124..135].copy_from_slice(format!("{:011o}", body.len()).as_bytes());
    header[136..147].copy_from_slice(b"00000000000");
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[148..156].copy_from_slice(b"        ");
    let sum: u32 = header.iter().map(|b| u32::from(*b)).sum();
    header[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    let mut tar = header.to_vec();
    tar.extend_from_slice(body);
    tar.resize(tar.len().div_ceil(512) * 512 + 1024, 0);
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&tar).unwrap();
    gz.finish().unwrap()
}

#[test]
#[ignore = "uses a real project and a local server"]
fn hostile_archive_is_refused_and_nothing_is_written_outside_the_cache() {
    let w = world("hostile");
    let bytes = raw_tar_gz("../../escaped.txt", b"pwned");
    w.server.route("/evil.tgz", Reply::Body(bytes.clone()));
    let dir = w.project("app", "c", "int main(void) { return 0; }\n");
    let out = w.cforge(&dir, &["add", "evil", "--url", &w.server.url("/evil.tgz"), "--sha256", &sha256::hex(&bytes)]);
    assert_eq!(out.status.code(), Some(1));
    for p in [
        w.base.join("escaped.txt"),
        w.base.parent().unwrap().join("escaped.txt"),
        dir.join("escaped.txt"),
        w.cache.join("escaped.txt"),
    ] {
        assert!(!p.exists(), "{} was written", p.display());
    }
    assert!(!std::fs::read_to_string(dir.join("cforge.toml")).unwrap().contains("evil"), "the manifest is unchanged");
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn second_project_reuses_the_built_library() {
    let w = world("reuse");
    let (url, sha) = w.publish("zed", &[("zed.c", "int zed(void) { return 5; }\n"), ("zed.h", "int zed(void);\n")]);
    let main = "#include <stdio.h>\n#include <zed.h>\nint main(void) { printf(\"%d\\n\", zed()); return 0; }\n";
    let spec = |d: &Path| {
        let toml = std::fs::read_to_string(d.join("cforge.toml")).unwrap().replace(
            "[dependencies]",
            &format!("[dependencies.zed]\nurl = \"{url}\"\nsha256 = \"{sha}\"\n[dependencies.zed.build]\nsources = [\"*.c\"]\ninclude = [\".\"]\n"),
        );
        std::fs::write(d.join("cforge.toml"), toml).unwrap();
    };
    let first = w.project("one", "c", main);
    spec(&first);
    let out = ok(&w.cforge(&first, &["build"]), "first build");
    assert!(out.contains("Building dependency zed") && !out.contains("(cached)"), "{out}");
    let second = w.project("two", "c", main);
    spec(&second);
    let hits = w.server.hits();
    let out = ok(&w.cforge(&second, &["build"]), "second build");
    assert!(out.contains("Building dependency zed (cached)"), "{out}");
    assert_eq!(w.server.hits(), hits, "the second project downloads nothing");
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn sync_then_build_is_offline_and_runs_no_dependency_steps() {
    let mut w = world("sync");
    let (url, sha) = w.publish("zed", &[("zed.c", "int zed(void) { return 5; }\n"), ("zed.h", "int zed(void);\n")]);
    let dir = w.project("app", "c", "#include <zed.h>\nint main(void) { return zed() - 5; }\n");
    let toml = std::fs::read_to_string(dir.join("cforge.toml")).unwrap().replace(
        "[dependencies]",
        &format!("[dependencies.zed]\nurl = \"{url}\"\nsha256 = \"{sha}\"\n[dependencies.zed.build]\nsources = [\"*.c\"]\ninclude = [\".\"]\n"),
    );
    std::fs::write(dir.join("cforge.toml"), toml).unwrap();
    ok(&w.cforge(&dir, &["lock"]), "lock");
    ok(&w.cforge(&dir, &["sync"]), "sync");
    let dead = std::mem::replace(&mut w.server, Server::start());
    dead.stop();
    let out = ok(&w.cforge(&dir, &["--frozen", "build"]), "frozen build with the server stopped");
    assert!(out.contains("Building dependency zed (cached)"), "{out}");
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn system_library_dependency_links_libm() {
    let w = world("libm");
    let dir = w.project("app", "c", "#include <math.h>\n#include <stdio.h>\nint main(int argc, char **argv) { (void)argv; printf(\"root=%.0f\\n\", sqrt(16.0 + argc - 1)); return 0; }\n");
    ok(&w.cforge(&dir, &["add", "m", "--system"]), "add");
    let out = ok(&w.cforge(&dir, &["run", "app"]), "run");
    assert!(out.contains("root=4"), "{out}");
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn windows_zip_archive_works() {
    use std::io::Write;
    let w = world("zip");
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = zip::write::SimpleFileOptions::default();
        for (n, c) in [("lib/zed.c", "int zed(void) { return 3; }\n"), ("lib/zed.h", "int zed(void);\n")] {
            z.start_file(n, o).unwrap();
            z.write_all(c.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }
    let bytes = buf.into_inner();
    w.server.route("/zed.zip", Reply::Body(bytes.clone()));
    let dir = w.project(
        "app",
        "c",
        "#include <stdio.h>\n#include <zed.h>\nint main(void) { printf(\"zip=%d\\n\", zed()); return 0; }\n",
    );
    let toml = std::fs::read_to_string(dir.join("cforge.toml")).unwrap().replace(
        "[dependencies]",
        &format!("[dependencies.zed]\nurl = \"{}\"\nsha256 = \"{}\"\n[dependencies.zed.build]\nsources = [\"*.c\"]\ninclude = [\".\"]\n", w.server.url("/zed.zip"), sha256::hex(&bytes)),
    );
    std::fs::write(dir.join("cforge.toml"), toml).unwrap();
    let out = ok(&w.cforge(&dir, &["run", "app"]), "run");
    assert!(out.contains("zip=3"), "{out}");
}
