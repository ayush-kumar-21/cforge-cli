//! Runs a plan: every step as soon as what it needs is built, in parallel.
use super::plan::{self, Plan, Step, StepKind};
use super::state::State;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};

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
    let mut command = Command::new(&step.argv[0]);
    command.args(&step.argv[1..]).current_dir(root);
    if crate::zig::is_zig(&step.argv[0]) {
        command.env("ZIG_GLOBAL_CACHE_DIR", crate::zig::cache_dir());
    }
    let out = match command.output() {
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
        if step.kind == StepKind::Link && crate::zig::is_zig(&step.argv[0]) {
            if let Some(hint) = crate::zig::link_hint(&String::from_utf8_lossy(&out.stderr)) {
                eprintln!("hint: {hint}");
            }
        }
    }
    out.status.success()
}

/// What the workers share: steps ready to run, how many of each step's
/// inputs are still being made, and whether the build has failed.
struct Queue {
    /// Highest first: links and archives (they end a chain), then bigger sources.
    ready: BinaryHeap<(u8, u64, Reverse<usize>)>,
    waiting: Vec<usize>,
    running: usize,
    failed: bool,
}

/// Runs the plan as a graph: a step starts as soon as the steps that make its
/// inputs are done, so a program links while other files still compile, and
/// the check for whether a step is up to date runs on the workers too.
pub fn run(root: &Path, plan: &Plan, state_file: &Path, jobs: usize, quiet: bool) -> Result<Summary, String> {
    let state = State::load(state_file, root);
    let print = Mutex::new(());
    let steps = &plan.steps;
    let makers: HashMap<&Path, usize> = steps.iter().enumerate().map(|(i, s)| (s.output.as_path(), i)).collect();
    let mut waiting = vec![0usize; steps.len()];
    let mut users: Vec<Vec<usize>> = vec![Vec::new(); steps.len()];
    for (i, step) in steps.iter().enumerate() {
        let makes: HashSet<usize> =
            step.inputs.iter().filter_map(|p| makers.get(p.as_path()).copied()).filter(|&j| j != i).collect();
        waiting[i] = makes.len();
        for j in makes {
            users[j].push(i);
        }
    }
    let priority = |i: usize| {
        let step = &steps[i];
        let size = step.inputs.first().and_then(|p| std::fs::metadata(root.join(p)).ok()).map_or(0, |m| m.len());
        (u8::from(step.kind != StepKind::Compile), size, Reverse(i))
    };
    let ready = (0..steps.len()).filter(|&i| waiting[i] == 0).map(priority).collect();
    let queue = Mutex::new(Queue { ready, waiting, running: 0, failed: false });
    let wake = Condvar::new();
    let (ran, skipped) = (AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|scope| {
        for _ in 0..jobs.max(1).min(steps.len()) {
            scope.spawn(|| loop {
                let idx = {
                    let mut q = queue.lock().unwrap();
                    loop {
                        if q.failed {
                            return;
                        }
                        if let Some((_, _, Reverse(i))) = q.ready.pop() {
                            q.running += 1;
                            break i;
                        }
                        if q.running == 0 {
                            return; // nothing left that could become ready
                        }
                        q = wake.wait(q).unwrap();
                    }
                };
                let step = &steps[idx];
                let ok = if state.is_fresh(step) {
                    skipped.fetch_add(1, Ordering::SeqCst);
                    true
                } else if run_step(root, step, quiet, &print) {
                    state.record(step);
                    ran.fetch_add(1, Ordering::SeqCst);
                    true
                } else {
                    state.forget(step);
                    false
                };
                let mut q = queue.lock().unwrap();
                q.running -= 1;
                if ok {
                    for &u in &users[idx] {
                        q.waiting[u] -= 1;
                        if q.waiting[u] == 0 {
                            q.ready.push(priority(u));
                        }
                    }
                } else {
                    q.failed = true;
                }
                wake.notify_all();
            });
        }
    });
    let failed = queue.lock().unwrap().failed;
    // Saved even after a failure, so finished steps are not redone.
    state.save(state_file)?;
    if failed {
        return Err("build failed".to_string());
    }
    Ok(Summary { ran: ran.load(Ordering::SeqCst), skipped: skipped.load(Ordering::SeqCst) })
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
    let policy = crate::deps::Policy::from_flags();
    let mut cache = crate::deps::Cache::standard().with_vendor(root);
    cache.offline = policy == crate::deps::Policy::Frozen;
    build_in(root, opts, jobs, &cache, policy)
}

/// Like `build`, with an explicit library cache and lock policy: locks and
/// builds the libraries, then builds the project against them.
pub fn build_in(
    root: &Path,
    opts: &plan::Options,
    jobs: Option<usize>,
    cache: &crate::deps::Cache,
    policy: crate::deps::Policy,
) -> Result<(Plan, Summary), String> {
    let m = crate::manifest::load(root)?;
    let built = crate::deps::prepare_build(cache, &m, root, opts.mode, opts.tests, policy)?;
    build_manifest(root, &m, opts, jobs, &plan::Extras { deps: built, ..Default::default() })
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
    let everything = plan::Options {
        mode: opts.mode,
        standard: opts.standard.clone(),
        tests: true,
        benches: true,
        compile_only: false,
    };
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
        plan::Options { mode: Profile::Debug, standard: None, tests: false, benches: false, compile_only: false }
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
        let Some(root) = project(
            "err",
            &[
                ("src/a_good.c", "int main(void) { return 0; } /* the larger file builds first */\n"),
                ("src/b_bad.c", "int broken(void) { return ; ;;\n"),
            ],
        ) else {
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

    // ---- projects with libraries (need a compiler; skipped without one) ----

    mod with_libraries {
        use super::*;
        use crate::deps::testserver::{tar_gz, Reply, Server};
        use crate::deps::Cache;
        use crate::manifest::{Dependency, Source};

        fn have_tools() -> bool {
            crate::platform::command_exists("cc") && crate::platform::command_exists("ar")
        }

        fn publish(server: &Server, name: &str, value: u32) -> Dependency {
            let toml = format!("[project]\nname = \"{name}\"\nlanguage = \"c\"\nkind = \"lib\"\n");
            let src = format!("int {name}_val(void) {{ return {value}; }}\n");
            let hdr = format!("int {name}_val(void);\n");
            let bytes = tar_gz(&[
                ("cforge.toml", toml.as_bytes()),
                ("src/x.c", src.as_bytes()),
                ("include/x.h", hdr.as_bytes()),
            ]);
            let path = format!("/{name}-{value}.tgz");
            server.route(&path, Reply::Body(bytes.clone()));
            Dependency {
                name: name.into(),
                source: Source::Url { url: server.url(&path), sha256: crate::sha256::hex(&bytes) },
                build: None,
            }
        }

        fn project(label: &str, deps: &[Dependency], dev: &[Dependency], files: &[(&str, &str)]) -> PathBuf {
            let root = std::env::temp_dir().join(format!("cforge exec lib {label} {}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            for (f, body) in files {
                let p = root.join(f);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, body).unwrap();
            }
            let mut m = Manifest::new("demo", Lang::C, Kind::Bin, None);
            m.toolchain.c = Some("cc".into());
            for d in deps {
                m.add_dependency(false, d);
            }
            for d in dev {
                m.add_dependency(true, d);
            }
            m.save(&root).unwrap();
            root
        }

        fn exit_code(root: &Path) -> Option<i32> {
            let exe = root.join("build/debug").join(format!("demo{}", std::env::consts::EXE_SUFFIX));
            Command::new(exe).status().unwrap().code()
        }

        #[test]
        fn a_project_compiles_against_and_links_its_library() {
            if !have_tools() {
                return;
            }
            let server = Server::start();
            let cache = Cache::at(&std::env::temp_dir().join(format!("cforge_cache_a_{}", std::process::id())));
            let _ = std::fs::remove_dir_all(&cache.root);
            let lib = publish(&server, "alib", 7);
            let root =
                project("a", &[lib], &[], &[("src/main.c", "#include <x.h>\nint main(void) { return alib_val(); }\n")]);
            build_in(&root, &opts(), Some(2), &cache, crate::deps::Policy::Update).unwrap();
            assert_eq!(exit_code(&root), Some(7));
            assert!(
                root.join("cforge.lock").is_file()
                    && std::fs::read_to_string(root.join("cforge.lock")).unwrap().contains("alib")
            );
            let (_, again) = build_in(&root, &opts(), Some(2), &cache, crate::deps::Policy::Update).unwrap();
            assert_eq!(again.ran, 0, "a second build does nothing");
        }

        #[test]
        fn a_new_library_version_relinks_the_project() {
            if !have_tools() {
                return;
            }
            let server = Server::start();
            let cache = Cache::at(&std::env::temp_dir().join(format!("cforge_cache_b_{}", std::process::id())));
            let _ = std::fs::remove_dir_all(&cache.root);
            let v1 = publish(&server, "alib", 7);
            let root =
                project("b", &[v1], &[], &[("src/main.c", "#include <x.h>\nint main(void) { return alib_val(); }\n")]);
            build_in(&root, &opts(), Some(2), &cache, crate::deps::Policy::Update).unwrap();
            let v2 = publish(&server, "alib", 8);
            let mut m = crate::manifest::load(&root).unwrap();
            m.add_dependency(false, &v2);
            m.save(&root).unwrap();
            let (_, s) = build_in(&root, &opts(), Some(2), &cache, crate::deps::Policy::Update).unwrap();
            assert_eq!(exit_code(&root), Some(8));
            assert_eq!(s.ran, 2, "main.c is rebuilt (the header folder moved) and relinked");
        }

        #[test]
        fn dev_dependencies_are_only_fetched_and_linked_for_tests() {
            if !have_tools() {
                return;
            }
            let server = Server::start();
            let cache = Cache::at(&std::env::temp_dir().join(format!("cforge_cache_c_{}", std::process::id())));
            let _ = std::fs::remove_dir_all(&cache.root);
            let dev = publish(&server, "dlib", 5);
            let root = project(
                "c",
                &[],
                &[dev],
                &[
                    ("src/main.c", "int main(void) { return 0; }\n"),
                    ("tests/t/main.c", "#include <x.h>\nint main(void) { return dlib_val() == 5 ? 0 : 1; }\n"),
                ],
            );
            build_in(&root, &opts(), Some(2), &cache, crate::deps::Policy::Update).unwrap();
            assert_eq!(server.hits(), 0, "a plain build never touches a dev-dependency");
            let with_tests = plan::Options { tests: true, ..opts() };
            build_in(&root, &with_tests, Some(2), &cache, crate::deps::Policy::Update).unwrap();
            assert!(server.hits() > 0);
            let t = root.join("build/debug/tests").join(format!("t{}", std::env::consts::EXE_SUFFIX));
            assert_eq!(Command::new(t).status().unwrap().code(), Some(0));
        }

        #[test]
        fn locked_fails_when_the_lock_is_out_of_date_and_never_writes_it() {
            if !have_tools() {
                return;
            }
            use crate::deps::Policy;
            let server = Server::start();
            let cache = Cache::at(&std::env::temp_dir().join(format!("cforge_cache_d_{}", std::process::id())));
            let _ = std::fs::remove_dir_all(&cache.root);
            let lib = publish(&server, "alib", 7);
            let root = project("d", &[lib], &[], &[("src/main.c", "int main(void) { return 0; }\n")]);
            let e = build_in(&root, &opts(), Some(2), &cache, Policy::Locked).map(|_| ()).unwrap_err();
            assert!(e.contains("out of date"), "{e}");
            assert!(!root.join("cforge.lock").exists(), "--locked never writes the lock");
            assert_eq!(server.hits(), 0);
            build_in(&root, &opts(), Some(2), &cache, Policy::Update).unwrap();
            build_in(&root, &opts(), Some(2), &cache, Policy::Locked).unwrap();
        }

        #[test]
        fn frozen_never_uses_the_network() {
            if !have_tools() {
                return;
            }
            use crate::deps::Policy;
            let server = Server::start();
            let mut cache = Cache::at(&std::env::temp_dir().join(format!("cforge_cache_e_{}", std::process::id())));
            let _ = std::fs::remove_dir_all(&cache.root);
            let lib = publish(&server, "alib", 7);
            let root = project("e", &[lib], &[], &[("src/main.c", "int main(void) { return 0; }\n")]);
            build_in(&root, &opts(), Some(2), &cache, Policy::Update).unwrap();
            let hits = server.hits();
            cache.offline = true;
            build_in(&root, &opts(), Some(2), &cache, Policy::Frozen).unwrap(); // a full cache needs no network
                                                                                // an empty cache with a good lock cannot be filled
            let empty = Cache::at(&std::env::temp_dir().join(format!("cforge_cache_f_{}", std::process::id())));
            let _ = std::fs::remove_dir_all(&empty.root);
            let empty = Cache { offline: true, ..empty };
            let e = build_in(&root, &opts(), Some(2), &empty, Policy::Frozen).map(|_| ()).unwrap_err();
            assert!(e.contains("--frozen"), "{e}");
            assert_eq!(server.hits(), hits, "no request after the first build");
        }
    }
}
