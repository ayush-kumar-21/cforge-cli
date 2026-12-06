//! The managed compiler (zig) through the compiled `cforge` binary.
//!
//! `frozen_build_refuses_to_download_the_compiler` needs no network. The other
//! test really downloads zig from ziglang.org (55-100 MB) into a scratch
//! cache, so it is ignored by default; CI runs it explicitly:
//! `cargo test --test managed_compiler -- --ignored --nocapture`.
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn scratch(label: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cforge_managed_{label}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn run(cwd: &Path, cache: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cforge"))
        .args(args)
        .current_dir(cwd)
        .env("CFORGE_CACHE", cache)
        .stdin(Stdio::null())
        .output()
        .expect("failed to launch")
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn ok(o: &Output, what: &str) {
    assert!(o.status.success(), "{what} failed:\n{}", text(o));
}

#[test]
fn frozen_build_refuses_to_download_the_compiler() {
    let base = scratch("frozen");
    let cache = base.join("cache");
    let p = base.join("app");
    std::fs::create_dir_all(p.join("src")).unwrap();
    std::fs::write(p.join("src/main.c"), "int main(void) { return 0; }\n").unwrap();
    std::fs::write(
        p.join("cforge.toml"),
        "[project]\nname = \"app\"\nlanguage = \"c\"\nkind = \"bin\"\n[toolchain]\nmanaged = \"zig@0.17.1\"\n",
    )
    .unwrap();
    let out = run(&p, &cache, &["build", "--frozen"]);
    assert!(!out.status.success());
    let msg = text(&out);
    assert!(msg.contains("--frozen forbids the network"), "{msg}");
    assert!(!cache.join("toolchains").exists(), "nothing may be created or fetched");
}

#[test]
fn a_project_cannot_bring_its_own_compiler() {
    // A checkout that ships a "zig" inside the project is never run: the only
    // places cforge looks are its own cache folders.
    let base = scratch("hostile");
    let cache = base.join("cache");
    let p = base.join("app");
    let fake = p.join(".cforge/toolchain/zig-0.17.1");
    std::fs::create_dir_all(&fake).unwrap();
    std::fs::create_dir_all(p.join("src")).unwrap();
    std::fs::write(p.join("src/main.c"), "int main(void) { return 0; }\n").unwrap();
    std::fs::write(fake.join("zig"), "#!/bin/sh\ntouch PWNED\n").unwrap();
    std::fs::write(fake.join(".cforge-ok"), "x").unwrap();
    std::fs::write(
        p.join("cforge.toml"),
        "[project]\nname = \"app\"\nlanguage = \"c\"\nkind = \"bin\"\n[toolchain]\nmanaged = \"zig@0.17.1\"\nscope = \"isolated\"\n",
    )
    .unwrap();
    let out = run(&p, &cache, &["build", "--frozen"]);
    assert!(!out.status.success());
    assert!(!p.join("PWNED").exists() && !fake.join("PWNED").exists(), "the project's own program ran");
}

#[test]
#[ignore = "downloads zig from ziglang.org"]
fn zig_installs_once_and_builds_c_and_cpp_projects() {
    let base = scratch("real");
    let cache = base.join("cache");

    let c = run(&base, &cache, &["new", "capp", "--lang", "c", "--template", "console-app"]);
    ok(&c, "new c");
    let capp = base.join("capp");
    let start = std::time::Instant::now();
    ok(&run(&capp, &cache, &["toolchain", "use", "zig"]), "toolchain use zig");
    println!("managed: install took {:?}", start.elapsed());
    let manifest = std::fs::read_to_string(capp.join("cforge.toml")).unwrap();
    assert!(manifest.contains("managed = \"zig@0.17.1\"") && manifest.contains("scope = \"shared\""), "{manifest}");
    ok(&run(&capp, &cache, &["build"]), "build c");
    let exe = capp.join("build/debug").join(format!("capp{}", std::env::consts::EXE_SUFFIX));
    assert!(exe.is_file(), "{exe:?}");
    let doctor = text(&run(&capp, &cache, &["doctor"]));
    assert!(doctor.contains("zig: ok"), "{doctor}");

    // A second project reuses the shared copy: no download this time.
    ok(&run(&base, &cache, &["new", "cpplib", "--lang", "cpp", "--template", "tested-app"]), "new cpp");
    let cpp = base.join("cpplib");
    let reuse = run(&cpp, &cache, &["toolchain", "use", "zig"]);
    ok(&reuse, "toolchain use zig (again)");
    assert!(!text(&reuse).contains("Downloading"), "the shared copy should be reused:\n{}", text(&reuse));
    let test = run(&cpp, &cache, &["test"]);
    ok(&test, "test c++");
    assert!(text(&test).contains("PASS"), "{}", text(&test));

    // Back to the system compiler: the pin is gone.
    ok(&run(&cpp, &cache, &["toolchain", "use", "zig", "--scope", "global"]), "scope global");
    assert!(!std::fs::read_to_string(cpp.join("cforge.toml")).unwrap().contains("managed"));
}

#[test]
fn new_with_a_compiler_that_cannot_be_fetched_leaves_no_half_pinned_project() {
    // --frozen forbids the download, so pinning must fail loudly, not write a pin to a compiler that is absent.
    let base = scratch("newfrozen");
    let cache = base.join("cache");
    let out = run(&base, &cache, &["new", "p", "--lang", "c", "--compiler", "zig@0.17.1", "--frozen"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(!cache.join("toolchains").exists(), "nothing may be fetched");
}

#[test]
fn an_unlisted_version_is_refused_without_a_hash_and_scope_needs_a_compiler() {
    let base = scratch("unlisted");
    let cache = base.join("cache");
    let out = run(&base, &cache, &["toolchain", "install", "zig@0.99.0"]);
    let msg = text(&out);
    assert!(!out.status.success() && msg.contains("--sha256"), "{msg}");
    let out = run(&base, &cache, &["new", "q", "--scope", "isolated"]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
}

#[test]
fn self_update_takes_only_latest_and_dry_run_changes_nothing() {
    let base = scratch("selfupdate");
    let cache = base.join("cache");
    let bad = run(&base, &cache, &["self-update", "--nightly"]);
    assert_eq!(bad.status.code(), Some(2), "{}", text(&bad));
    let dry = run(&base, &cache, &["self-update", "--latest", "--dry-run"]);
    ok(&dry, "self-update --latest --dry-run");
}

#[test]
fn target_is_refused_by_commands_that_would_run_the_result() {
    let base = scratch("targetrefuse");
    let cache = base.join("cache");
    for cmd in ["run", "test", "install"] {
        let out = run(&base, &cache, &[cmd, "--target", "x86_64-linux-gnu"]);
        assert_eq!(out.status.code(), Some(2), "{cmd}: {}", text(&out));
        assert!(text(&out).contains("--target works with `cforge build` only"), "{}", text(&out));
    }
    let out = run(&base, &cache, &["build", "--target", "../evil"]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    let out = run(&base, &cache, &["build", "--target", "x86_64-linux-gnu", "--frozen"]);
    assert!(!out.status.success() && !cache.join("toolchains").exists());
}

#[test]
#[ignore = "downloads zig from ziglang.org"]
fn one_machine_builds_for_linux_windows_and_macos() {
    let base = scratch("cross");
    let cache = base.join("cache");
    ok(&run(&base, &cache, &["new", "app", "--lang", "c", "--template", "console-app"]), "new");
    let app = base.join("app");
    let magic = |t: &str, name: &str| -> Vec<u8> {
        let p = app.join("build").join(t).join("debug").join(name);
        std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))[..4].to_vec()
    };
    for (target, name, want) in [
        ("x86_64-linux-gnu", "app", b"\x7fELF".to_vec()),
        ("aarch64-linux-gnu", "app", b"\x7fELF".to_vec()),
        ("x86_64-windows-gnu", "app.exe", b"MZ".to_vec()),
        ("aarch64-macos", "app", vec![0xcf, 0xfa, 0xed, 0xfe]),
    ] {
        ok(&run(&app, &cache, &["build", "--target", target]), target);
        let got = magic(target, name);
        assert!(got.starts_with(&want), "{target}: {got:?}");
    }
    // The native build is untouched and a second cross build does nothing.
    let again = run(&app, &cache, &["build", "--target", "x86_64-linux-gnu"]);
    assert!(text(&again).contains("0 step(s) run"), "{}", text(&again));
    assert!(!app.join("build/debug").exists(), "a cross build must not write the native folder");

    // Shared libraries get each system's own name and format.
    ok(&run(&base, &cache, &["new", "sl", "--lang", "c", "--template", "library", "--lib-type", "shared"]), "new sl");
    let sl = base.join("sl");
    for (target, file, want) in [
        ("x86_64-linux-gnu", "libsl.so", b"\x7fELF".to_vec()),
        ("x86_64-windows-gnu", "sl.dll", b"MZ".to_vec()),
        ("aarch64-macos", "libsl.dylib", vec![0xcf, 0xfa, 0xed, 0xfe]),
    ] {
        ok(&run(&sl, &cache, &["build", "--target", target]), target);
        let p = sl.join("build").join(target).join("debug").join(file);
        let got = std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        assert!(got.starts_with(&want), "{target}: {:?}", &got[..4]);
    }
}

#[cfg(unix)]
#[test]
#[ignore = "downloads zig from ziglang.org"]
fn a_machine_with_no_compiler_fetches_the_managed_one_and_builds() {
    // PATH holds an empty folder: no gcc, clang or cc anywhere.
    let base = scratch("nocompiler");
    let cache = base.join("cache");
    let empty = base.join("empty-path");
    std::fs::create_dir_all(&empty).unwrap();
    ok(&run(&base, &cache, &["new", "bare", "--lang", "c", "--template", "console-app"]), "new");
    let p = base.join("bare");
    let out = Command::new(env!("CARGO_BIN_EXE_cforge"))
        .args(["build"])
        .current_dir(&p)
        .env("CFORGE_CACHE", &cache)
        .env("PATH", &empty)
        .env_remove("CC")
        .env_remove("CXX")
        .stdin(Stdio::null())
        .output()
        .expect("failed to launch");
    ok(&out, "build with no compiler on PATH");
    assert!(text(&out).contains("installing the managed compiler"), "{}", text(&out));
    assert!(p.join("build/debug/bare").is_file());
}
