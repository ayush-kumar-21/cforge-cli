//! End-to-end checks for `publish`, `doc` and `watch`, which the unit tests
//! only cover in pieces. None of them needs the network, `gh` or `doxygen`.
//! Ignored by default like the other suites (they run a real compiler);
//! run with `cargo test -- --ignored --test-threads=1`.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_cforge"))
}

fn project(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cforge_commands_{label}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = Command::new(bin())
        .args(["new", "demo", "--lang", "c", "--template", "console-app"])
        .current_dir(&dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success(), "new failed: {}", String::from_utf8_lossy(&out.stderr));
    dir.join("demo")
}

fn run(cwd: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(bin()).args(args).current_dir(cwd).stdin(Stdio::null()).output().unwrap();
    let all = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.success(), all)
}

#[test]
#[ignore = "scaffolds a project"]
fn publish_dry_run_prints_a_draft_release_command_and_creates_nothing() {
    let p = project("publish");
    let (ok, out) = run(&p, &["publish", "--dry-run"]);
    assert!(ok, "{out}");
    assert!(out.contains("gh release create v0.1.0"), "{out}");
    assert!(out.contains("--draft"), "{out}");
    let (_, out) = run(&p, &["publish", "--dry-run", "--public"]);
    assert!(!out.contains("--draft"), "{out}");
    assert!(!p.join("build").join("package").exists(), "a dry run must not package anything");
}

#[test]
#[ignore = "scaffolds a project"]
fn publish_refuses_a_hostile_tag_and_an_unknown_option() {
    let p = project("publish_bad");
    for args in [&["publish", "--tag", "--evil"][..], &["publish", "--tag", "a b"], &["publish", "--nope"]] {
        let (ok, out) = run(&p, args);
        assert!(!ok, "{args:?} should fail: {out}");
    }
}

#[test]
#[ignore = "scaffolds a project"]
fn doc_without_doxygen_fails_with_install_advice() {
    let p = project("doc");
    let out = Command::new(bin())
        .arg("doc")
        .current_dir(&p)
        .env("PATH", "")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("doxygen was not found"));
}

#[test]
#[ignore = "builds a real project with a compiler"]
fn watch_builds_then_rebuilds_after_a_source_edit() {
    let p = project("watch");
    let log = p.join("watch.log");
    let mut child = Command::new(bin())
        .args(["watch", "check"])
        .current_dir(&p)
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(&log).unwrap())
        .stderr(std::fs::File::options().append(true).open(&log).unwrap())
        .spawn()
        .unwrap();
    let runs = |log: &Path| std::fs::read_to_string(log).unwrap_or_default().matches("Checked").count();
    let wait_for = |want: usize| {
        let end = Instant::now() + Duration::from_secs(60);
        while Instant::now() < end {
            if runs(&log) >= want {
                return true;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        false
    };
    let first = wait_for(1);
    if first {
        // Let the watcher take its snapshot, then edit a source file.
        std::thread::sleep(Duration::from_millis(1200));
        let main = p.join("src").join("demo").join("main.c");
        let text = std::fs::read_to_string(&main).unwrap();
        std::fs::write(&main, format!("{text}\n/* edit */\n")).unwrap();
    }
    let second = first && wait_for(2);
    let _ = child.kill();
    let _ = child.wait();
    assert!(first, "watch never ran the first check:\n{}", std::fs::read_to_string(&log).unwrap_or_default());
    assert!(second, "watch did not rerun after a source edit:\n{}", std::fs::read_to_string(&log).unwrap_or_default());
}
