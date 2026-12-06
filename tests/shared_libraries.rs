//! Shared libraries through the compiled `cforge` binary, with the system compiler.
//! Ignored by default (needs a compiler): `cargo test --test shared_libraries -- --ignored`.
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn scratch(label: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cforge_shared_{label}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn run(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cforge"))
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .expect("failed to launch")
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

#[test]
fn lib_type_only_applies_to_a_library_template_and_knows_two_values() {
    let base = scratch("libtype");
    for args in [
        &["new", "a", "--lang", "c", "--lib-type", "dynamic"][..],
        &["new", "a", "--lang", "c", "--template", "console-app", "--lib-type", "shared"][..],
    ] {
        let out = run(&base, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", text(&out));
    }
}

#[test]
#[ignore = "builds with the system compiler"]
fn a_shared_library_builds_exports_its_functions_and_installs_to_lib() {
    let base = scratch("real");
    let new = run(&base, &["new", "mathlib", "--lang", "c", "--template", "library", "--lib-type", "shared"]);
    assert!(new.status.success(), "{}", text(&new));
    let lib = base.join("mathlib");
    assert!(std::fs::read_to_string(lib.join("cforge.toml")).unwrap().contains("kind = \"shared\""));
    let build = run(&lib, &["build"]);
    assert!(build.status.success(), "{}", text(&build));
    let file = if cfg!(windows) {
        "mathlib.dll"
    } else if cfg!(target_os = "macos") {
        "libmathlib.dylib"
    } else {
        "libmathlib.so"
    };
    let built = lib.join("build/debug").join(file);
    assert!(built.is_file(), "{built:?}");
    assert!(!lib.join("build/debug/libmathlib.a").exists(), "a shared library has no archive");

    // A real program, built outside cforge, loads it and calls into it.
    if !cfg!(windows) {
        std::fs::write(
            base.join("use.c"),
            "int mathlib_add(int, int);\nint main(void) { return mathlib_add(2, 3) == 5 ? 0 : 1; }\n",
        )
        .unwrap();
        let dir = built.parent().unwrap();
        let cc = Command::new("cc")
            .current_dir(&base)
            .args(["use.c", "-o", "use", "-L"])
            .arg(dir)
            .arg("-lmathlib")
            .arg(format!("-Wl,-rpath,{}", dir.display()))
            .status()
            .unwrap();
        assert!(cc.success(), "linking against the shared library failed");
        assert!(Command::new(base.join("use")).status().unwrap().success(), "calling into the library failed");
    }
}
