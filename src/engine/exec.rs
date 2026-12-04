//! Runs a plan: compile steps in parallel, then archives, then links.
use super::plan::{self, Plan, Step, StepKind};
use super::state::State;
use std::collections::HashSet;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

#[derive(Debug)]
pub struct Summary {
    pub ran: usize,
    pub skipped: usize,
}

/// Runs one step with the project root as working directory. Compiler
/// output is captured and printed in one piece so parallel steps never
/// interleave their messages. Returns false after printing the error.
fn run_step(root: &Path, step: &Step, quiet: bool, print: &Mutex<()>) -> bool {
    let shown = step.inputs.first().unwrap_or(&step.output).display();
    if !quiet {
        let _g = print.lock().unwrap();
        match step.kind {
            StepKind::Compile => println!("   Compiling {shown}"),
            StepKind::Archive => println!("   Archiving {}", step.output.display()),
            StepKind::Link => println!("     Linking {}", step.output.display()),
        }
    }
    if let Some(dir) = step.output.parent() {
        if let Err(e) = std::fs::create_dir_all(root.join(dir)) {
            eprintln!("error: could not create {}: {e}", dir.display());
            return false;
        }
    }
    if step.kind == StepKind::Archive {
        // `ar rcs` keeps old members, so start from nothing.
        let _ = std::fs::remove_file(root.join(&step.output));
    }
    let out = match Command::new(&step.argv[0]).args(&step.argv[1..]).current_dir(root).output() {
        Ok(o) => o,
        Err(e) => {
            let _g = print.lock().unwrap();
            eprintln!("error: could not run '{}': {e}", step.argv[0]);
            return false;
        }
    };
    let _g = print.lock().unwrap();
    if !out.stderr.is_empty() || !out.stdout.is_empty() {
        eprint!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }
    if !out.status.success() {
        eprintln!("error: failed to build {}", step.output.display());
    }
    out.status.success()
}

pub fn run(root: &Path, plan: &Plan, state_file: &Path, jobs: usize, quiet: bool) -> Result<Summary, String> {
    let state = Mutex::new(State::load(state_file, root));
    let print = Mutex::new(());
    let failed = AtomicBool::new(false);
    let (mut ran, mut skipped) = (0, 0);
    for kind in [StepKind::Compile, StepKind::Archive, StepKind::Link] {
        let mut todo: Vec<&Step> = Vec::new();
        for step in plan.steps.iter().filter(|s| s.kind == kind) {
            if state.lock().unwrap().is_fresh(step) {
                skipped += 1;
            } else {
                todo.push(step);
            }
        }
        let next = AtomicUsize::new(0);
        let done = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..jobs.max(1).min(todo.len()) {
                scope.spawn(|| loop {
                    if failed.load(Ordering::SeqCst) {
                        break;
                    }
                    let Some(step) = todo.get(next.fetch_add(1, Ordering::SeqCst)) else { break };
                    if run_step(root, step, quiet, &print) {
                        state.lock().unwrap().record(step);
                        done.fetch_add(1, Ordering::SeqCst);
                    } else {
                        state.lock().unwrap().forget(step);
                        failed.store(true, Ordering::SeqCst);
                    }
                });
            }
        });
        ran += done.load(Ordering::SeqCst);
        if failed.load(Ordering::SeqCst) {
            break;
        }
    }
    // Saved even after a failure, so finished steps are not redone.
    state.lock().unwrap().save(state_file)?;
    if failed.load(Ordering::SeqCst) {
        return Err("build failed".to_string());
    }
    Ok(Summary { ran, skipped })
}

/// Deletes object and header-list files no step in the plan produces
/// (left over from sources that were deleted or renamed).
fn remove_stale(obj_dir: &Path, root: &Path, plan: &Plan) {
    let wanted: HashSet<_> = plan
        .steps
        .iter()
        .flat_map(|s| std::iter::once(&s.output).chain(s.depfile.iter()))
        .map(|p| root.join(p))
        .collect();
    let mut found = Vec::new();
    // Never enter a symlinked folder: cleanup must stay inside obj/.
    let enter = |p: &Path| !std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
    crate::build::walk_files(obj_dir, &enter, &mut HashSet::new(), &mut found);
    for f in found {
        let ours = f.extension().is_some_and(|e| e == "o" || e == "d");
        if ours && !wanted.contains(&f) {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// cforge never makes links, so one in the build folder is a trap. Anything
/// that cannot be inspected counts as unsafe too.
fn check_no_links(dir: &Path) -> Result<(), String> {
    let refuse = |p: &Path| format!("{} is a link; refusing to build through it (delete it to continue)", p.display());
    let meta = match std::fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    if meta.file_type().is_symlink() {
        return Err(refuse(dir));
    }
    if !meta.is_dir() {
        return Ok(());
    }
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let e = e.map_err(|e| format!("{}: {e}", dir.display()))?;
        check_no_links(&e.path())?;
    }
    Ok(())
}

/// Loads the project in `root`, plans and runs it.
pub fn build(root: &Path, opts: &plan::Options, jobs: Option<usize>) -> Result<(Plan, Summary), String> {
    let m = crate::manifest::load(root)?;
    crate::lockfile::load(root)?;
    build_manifest(root, &m, opts, jobs, &plan::Extras::default())
}

/// Plans and runs the build of `m` in `root` (the manifest need not be the
/// file on disk: a dependency without one gets a made-up manifest).
pub fn build_manifest(
    root: &Path,
    m: &crate::manifest::Manifest,
    opts: &plan::Options,
    jobs: Option<usize>,
    extras: &plan::Extras,
) -> Result<(Plan, Summary), String> {
    let plan = plan::plan_ext(m, root, opts, extras)?;
    let mode_dir = root.join(&m.paths.build).join(opts.mode.dir_name());
    // cforge writes and deletes in here, so a link must not lead out of the
    // project. Checked before anything is created, and again after.
    let outside = |dir: &Path| {
        std::fs::symlink_metadata(dir).is_ok()
            && !std::fs::canonicalize(dir)
                .ok()
                .zip(std::fs::canonicalize(root).ok())
                .is_some_and(|(d, r)| d.starts_with(r))
    };
    let refuse = |dir: &Path| {
        format!("the build folder {} resolves outside the project; refusing to build into it", dir.display())
    };
    for dir in [root.join(&m.paths.build), mode_dir.clone()] {
        if outside(&dir) {
            return Err(refuse(&dir));
        }
    }
    // Objects, the state file and outputs would be written through a link.
    check_no_links(&root.join(&m.paths.build))?;
    std::fs::create_dir_all(&mode_dir).map_err(|e| format!("{}: {e}", mode_dir.display()))?;
    if outside(&mode_dir) {
        return Err(refuse(&mode_dir));
    }
    // Cleaned against the plan *with* tests, so a build that skips them does
    // not throw their objects away; if that plan cannot be made, clean nothing.
    let everything = plan::Options { mode: opts.mode, standard: opts.standard.clone(), tests: true };
    if let Ok(full) = plan::plan_ext(m, root, &everything, extras) {
        remove_stale(&mode_dir.join("obj"), root, &full);
    }
    let flags = crate::flags::get();
    let jobs = jobs
        .or(flags.jobs.map(|j| j as usize))
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()));
    let summary = run(root, &plan, &mode_dir.join(".cforge-state"), jobs, flags.quiet)?;
    Ok((plan, summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flags::Profile;
    use crate::manifest::{Kind, Lang, Manifest};
    use std::path::PathBuf;

    fn project(label: &str, files: &[(&str, &str)]) -> Option<PathBuf> {
        if !crate::platform::command_exists("cc") {
            return None;
        }
        let root = std::env::temp_dir().join(format!("cforge exec {label} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (f, body) in files {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        let mut m = Manifest::new("demo", Lang::C, Kind::Bin, None);
        m.toolchain.c = Some("cc".into());
        m.save(&root).unwrap();
        Some(root)
    }

    fn opts() -> plan::Options {
        plan::Options { mode: Profile::Debug, standard: None, tests: false }
    }

    const MAIN: &str = "int main(void) { return 0; }\n";

    #[test]
    fn second_build_runs_nothing() {
        let Some(root) = project("noop", &[("src/main.c", MAIN)]) else { return };
        let (_, first) = build(&root, &opts(), Some(2)).unwrap();
        assert_eq!(first.ran, 2); // compile + link
        let (_, second) = build(&root, &opts(), Some(2)).unwrap();
        assert_eq!((second.ran, second.skipped), (0, 2));
    }

    #[test]
    fn touching_one_header_rebuilds_only_includers() {
        let Some(root) = project(
            "hdr",
            &[
                ("src/main.c", "#include \"a.h\"\nint main(void) { return A; }\n"),
                ("src/other.c", "int other(void) { return 1; }\n"),
                ("include/a.h", "#define A 0\n"),
            ],
        ) else {
            return;
        };
        build(&root, &opts(), Some(2)).unwrap();
        std::fs::write(root.join("include/a.h"), "#define A 3\n").unwrap();
        let (_, s) = build(&root, &opts(), Some(2)).unwrap();
        assert_eq!(s.ran, 2, "main.c recompiled and relinked, other.c untouched");
        assert_eq!(s.skipped, 1);
    }

    #[test]
    fn compile_error_fails_and_retry_reruns_only_that_file() {
        let Some(root) = project("err", &[("src/a_good.c", MAIN), ("src/b_bad.c", "int broken(void) { return ; ;;\n")])
        else {
            return;
        };
        assert!(build(&root, &opts(), Some(1)).is_err());
        std::fs::write(root.join("src/b_bad.c"), "int fixed(void) { return 1; }\n").unwrap();
        let (_, s) = build(&root, &opts(), Some(1)).unwrap();
        assert_eq!((s.ran, s.skipped), (2, 1), "only b_bad.c and the link run");
    }

    #[test]
    fn deleted_source_removes_stale_object() {
        let Some(root) = project("del", &[("src/main.c", MAIN), ("src/extra.c", "int extra(void) { return 2; }\n")])
        else {
            return;
        };
        build(&root, &opts(), Some(2)).unwrap();
        let stale = root.join("build/debug/obj/src/extra.c.o");
        assert!(stale.exists());
        std::fs::remove_file(root.join("src/extra.c")).unwrap();
        build(&root, &opts(), Some(2)).unwrap();
        assert!(!stale.exists());
    }

    #[test]
    fn directory_with_spaces_builds() {
        let Some(root) = project("spaces", &[("src/my file.c", MAIN)]) else { return };
        assert!(root.to_string_lossy().contains(' '));
        let (plan, _) = build(&root, &opts(), Some(2)).unwrap();
        assert!(root.join(&plan.targets[0].output).exists());
    }

    #[cfg(unix)]
    #[test]
    fn links_inside_the_mode_folder_are_refused() {
        for link in [".cforge-state", "obj"] {
            let Some(root) = project(&format!("inner{}", link.len()), &[("src/main.c", MAIN)]) else { return };
            let victim = std::env::temp_dir().join(format!("cforge_victim_{}_{}", link.len(), std::process::id()));
            let _ = std::fs::remove_dir_all(&victim);
            std::fs::create_dir_all(&victim).unwrap();
            std::fs::write(victim.join("keep.o"), "mine").unwrap();
            let target = if link == "obj" { victim.clone() } else { victim.join("keep.o") };
            std::fs::create_dir_all(root.join("build/debug")).unwrap();
            std::os::unix::fs::symlink(&target, root.join("build/debug").join(link)).unwrap();
            let e = build(&root, &opts(), Some(1)).unwrap_err();
            assert!(e.contains("link"), "{link}: {e}");
            assert_eq!(std::fs::read_to_string(victim.join("keep.o")).unwrap(), "mine", "{link}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn build_folder_that_is_a_link_inside_the_project_is_refused() {
        let Some(root) = project("inlink", &[("src/main.c", MAIN)]) else { return };
        std::fs::create_dir_all(root.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere"), root.join("build")).unwrap();
        let e = build(&root, &opts(), Some(1)).unwrap_err();
        assert!(e.contains("is a link"), "{e}");
        assert_eq!(std::fs::read_dir(root.join("elsewhere")).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_build_subfolder_stops_the_build() {
        use std::os::unix::fs::PermissionsExt;
        let Some(root) = project("unreadable", &[("src/main.c", MAIN)]) else { return };
        let sub = root.join("build/debug/obj");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::read_dir(&sub).is_ok(); // running as root ignores modes
        let r = build(&root, &opts(), Some(1));
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755)).unwrap();
        if !readable {
            assert!(r.is_err(), "a folder cforge cannot inspect must not be built into");
        }
    }

    #[cfg(unix)]
    #[test]
    fn stale_cleanup_does_not_follow_symlinks_out_of_the_build_dir() {
        let Some(root) = project("symlink", &[("src/main.c", MAIN)]) else { return };
        let outside = std::env::temp_dir().join(format!("cforge_outside_{}", std::process::id()));
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("precious.o"), "keep me").unwrap();
        build(&root, &opts(), Some(1)).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("build/debug/obj/escape")).unwrap();
        assert!(build(&root, &opts(), Some(1)).is_err(), "a link inside build/ must stop the build");
        assert!(outside.join("precious.o").exists(), "cleanup deleted a file outside the project");
    }

    #[cfg(unix)]
    #[test]
    fn build_folder_symlinked_outside_the_project_is_refused() {
        let Some(root) = project("buildlink", &[("src/main.c", MAIN)]) else { return };
        let outside = std::env::temp_dir().join(format!("cforge_buildlink_out_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&outside);
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("build")).unwrap();
        let e = build(&root, &opts(), Some(1)).expect_err("build into a link leaving the project must fail");
        assert!(e.contains("outside the project"), "{e}");
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "something was written outside");
    }

    #[test]
    fn building_without_tests_keeps_the_test_objects() {
        let Some(root) = project("keeptests", &[("src/main.c", MAIN), ("tests/t_test/t.c", MAIN)]) else { return };
        let with_tests = plan::Options { tests: true, ..opts() };
        build(&root, &with_tests, Some(1)).unwrap();
        let obj = root.join("build/debug/obj/tests/t_test/t.c.o");
        assert!(obj.exists());
        build(&root, &opts(), Some(1)).unwrap();
        assert!(obj.exists(), "a build without tests deleted the test objects");
        let (_, s) = build(&root, &with_tests, Some(1)).unwrap();
        assert_eq!(s.ran, 0, "nothing should need rebuilding");
    }
}
