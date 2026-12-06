//! A speed guard: once a project is built, building it again with nothing
//! changed must cost a small fraction of the first build, and an edit to one
//! file must not rebuild the rest. Timings are printed (`--nocapture`) so CI
//! shows them on every platform. Ignored by default (it runs a real
//! compiler): `cargo test --test speed -- --ignored --nocapture`.
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const FILES: usize = 120;

fn cforge(cwd: &Path, args: &[&str]) -> Duration {
    let start = Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_cforge"))
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .expect("failed to launch");
    let took = start.elapsed();
    assert!(
        out.status.success(),
        "cforge {args:?} failed:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    took
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn a_build_with_nothing_changed_is_far_cheaper_than_the_first_build() {
    let base = std::env::temp_dir().join(format!("cforge_speed_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    cforge(&base, &["new", "speed", "--lang", "c"]);
    let p = base.join("speed");
    let src = p.join("src").join("speed");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(p.join("include")).unwrap();
    let helpers: String = (0..100).map(|i| format!("static inline int h{i}(int x) {{ return x + {i}; }}\n")).collect();
    std::fs::write(p.join("include").join("common.h"), format!("#pragma once\n#include <stdio.h>\n{helpers}")).unwrap();
    for i in 0..FILES {
        let body: String =
            (0..30).map(|j| format!("int f{i}_{j}(int x) {{ return h{}(x) * {j}; }}\n", j % 100)).collect();
        std::fs::write(src.join(format!("f{i}.c")), format!("#include \"common.h\"\n{body}")).unwrap();
    }
    std::fs::write(src.join("main.c"), "#include \"common.h\"\nint main(void) { return 0; }\n").unwrap();

    let clean = cforge(&p, &["build"]);
    let mut again: Vec<Duration> = (0..5).map(|_| cforge(&p, &["build"])).collect();
    again.sort();
    let noop = again[2];

    std::fs::write(src.join("f7.c"), "#include \"common.h\"\nint f7_only(void) { return 7; }\n").unwrap();
    let one = cforge(&p, &["build"]);

    println!("speed: {FILES} files: clean {clean:?}, nothing changed {noop:?} (median of 5), one file edited {one:?}");
    assert!(noop * 3 < clean, "a build with nothing changed took {noop:?}, the first took {clean:?}");
    assert!(one * 2 < clean, "editing one file took {one:?}, the first build {clean:?}: too much was rebuilt");
}
