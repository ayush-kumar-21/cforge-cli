//! `cforge watch [build|check|test|bench|lint]`: runs the command again each
//! time a source file, header or `cforge.toml` changes.
use crate::manifest;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const COMMANDS: &[&str] = &["build", "check", "test", "bench", "lint"];
type Snapshot = BTreeMap<PathBuf, (u64, Option<SystemTime>)>;

/// Size and modification time of every file in `folders` plus `cforge.toml`.
/// The lock file is left out because a build may write it, and the build
/// folder is never in `folders`.
fn snapshot(root: &Path, folders: &[PathBuf]) -> Snapshot {
    let mut files = vec![root.join("cforge.toml")];
    let enter = |p: &Path| !std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
    for f in folders {
        crate::build::walk_files(&root.join(f), &enter, &mut Default::default(), &mut files);
    }
    files
        .into_iter()
        .filter_map(|p| {
            let m = std::fs::metadata(&p).ok()?;
            Some((p, (m.len(), m.modified().ok())))
        })
        .collect()
}

/// The command line for one run: what the person typed, minus `watch`, and
/// `build` when no command was named.
fn child_args(typed: &[String]) -> Result<Vec<String>, String> {
    let mut args = typed.to_vec();
    let at = args.iter().position(|a| a == "watch").ok_or("watch: not called as 'cforge watch'")?;
    args.remove(at);
    let named = args.iter().find(|a| !a.starts_with('-')).cloned();
    match named {
        None => args.insert(at.min(args.len()), "build".into()),
        Some(c) if COMMANDS.contains(&c.as_str()) => {}
        Some(c) => {
            return Err(format!(
                "watch runs one of {}, not '{c}' (a program that keeps running cannot be restarted)",
                COMMANDS.join(", ")
            ))
        }
    }
    Ok(args)
}

pub fn cmd(typed: &[String]) -> Result<(), String> {
    let root = std::env::current_dir().map_err(|e| e.to_string())?;
    let args = child_args(typed)?;
    let m = manifest::load(&root)?;
    let folders: Vec<PathBuf> =
        [m.paths.src, m.paths.include, m.paths.tests, "benches".into()].into_iter().map(PathBuf::from).collect();
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    crate::platform::status(&format!(
        "Watching for changes; running 'cforge {}' each time. Ctrl+C stops.",
        args.join(" ")
    ));
    loop {
        let before = snapshot(&root, &folders);
        // A failed run is not the end: the next edit may fix it.
        let _ = std::process::Command::new(&exe).args(&args).current_dir(&root).status();
        // Edits made while it ran count as changes too.
        let mut seen = before;
        loop {
            std::thread::sleep(Duration::from_millis(400));
            let now = snapshot(&root, &folders);
            if now != seen {
                std::thread::sleep(Duration::from_millis(150)); // let a save finish
                break;
            }
            seen = now;
        }
        println!();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn the_child_runs_the_named_command_with_the_other_flags_and_build_by_default() {
        assert_eq!(child_args(&s(&["watch"])).unwrap(), ["build"]);
        assert_eq!(child_args(&s(&["--release", "watch", "test"])).unwrap(), ["--release", "test"]);
        assert_eq!(child_args(&s(&["watch", "check", "--quiet"])).unwrap(), ["check", "--quiet"]);
        assert_eq!(child_args(&s(&["--release", "watch"])).unwrap(), ["--release", "build"]);
        assert!(child_args(&s(&["watch", "run", "app"])).unwrap_err().contains("keeps running"));
    }

    #[test]
    fn the_snapshot_changes_when_a_source_or_the_manifest_changes_and_not_for_other_files() {
        let d = std::env::temp_dir().join(format!("cforge_watch_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::create_dir_all(d.join("build")).unwrap();
        std::fs::write(d.join("cforge.toml"), "a").unwrap();
        std::fs::write(d.join("src/main.c"), "int main(void){return 0;}").unwrap();
        let folders = [PathBuf::from("src")];
        let first = snapshot(&d, &folders);
        std::fs::write(d.join("build/out.o"), "x").unwrap();
        std::fs::write(d.join("cforge.lock"), "x").unwrap();
        assert_eq!(snapshot(&d, &folders), first, "build output and the lock file are ignored");
        std::fs::write(d.join("src/main.c"), "int main(void){return 1;} // changed").unwrap();
        assert_ne!(snapshot(&d, &folders), first);
        let second = snapshot(&d, &folders);
        std::fs::write(d.join("cforge.toml"), "bb").unwrap();
        assert_ne!(snapshot(&d, &folders), second);
        let _ = std::fs::remove_dir_all(&d);
    }
}
