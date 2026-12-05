//! `build`, `run`, `test` and `clean`, on top of the engine in `engine/`.
use crate::engine::{self, plan};
use crate::flags::{self, Profile};
use crate::manifest::{self, Manifest};
use crate::platform;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn fail(msg: &str) -> ! {
    eprintln!("{} {msg}", crate::color::red_err("error:"));
    std::process::exit(1);
}

fn project_root() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn load_manifest(root: &Path) -> Manifest {
    manifest::load(root).unwrap_or_else(|e| {
        let hint = if root.join("CMakeLists.txt").exists() && !root.join("cforge.toml").exists() {
            "\n  This looks like a project from an older cforge: run 'cforge migrate'."
        } else if !root.join("cforge.toml").exists() {
            "\n  Run 'cforge init' to start a project here, or 'cforge new <name>'."
        } else {
            ""
        };
        fail(&format!("{e}{hint}"))
    })
}

fn options(tests: bool) -> plan::Options {
    let f = flags::get();
    plan::Options { mode: f.mode(), standard: f.std, tests, benches: false, compile_only: false }
}

/// Plans and builds the project in the current folder. Under `--dry-run`
/// it prints the commands instead and stops.
fn build_project(tests: bool) -> (PathBuf, plan::Plan) {
    build_with(options(tests), "Built")
}

/// `build_project` for explicit options; `verb` starts the summary line.
fn build_with(opts: plan::Options, verb: &str) -> (PathBuf, plan::Plan) {
    let root = project_root();
    let m = load_manifest(&root); // a clear message before the engine's own
    if flags::get().dry_run {
        let plan = plan::plan(&m, &root, &opts).unwrap_or_else(|e| fail(&e));
        for step in &plan.steps {
            println!("+ {}", step.argv.join(" "));
        }
        std::process::exit(0);
    }
    crate::toolchain::ensure_compiler_selected();
    match engine::exec::build(&root, &opts, None) {
        Ok((plan, summary)) => {
            platform::status(&format!("{verb}: {} step(s) run, {} up to date.", summary.ran, summary.skipped));
            (root, plan)
        }
        Err(e) => fail(&e),
    }
}

fn names(plan: &plan::Plan, keep: impl Fn(&plan::Target) -> bool) -> String {
    let v: Vec<&str> = plan.targets.iter().filter(|t| keep(t)).map(|t| t.name.as_str()).collect();
    if v.is_empty() {
        "none".to_string()
    } else {
        v.join(", ")
    }
}

/// Builds every program, library and test. Naming targets checks they exist.
pub fn build_cmd(targets: &[String]) {
    let (_, plan) = build_project(true);
    for t in targets {
        if !plan.targets.iter().any(|p| p.name == *t) {
            fail(&format!("no target named '{t}'. Available: {}", names(&plan, |_| true)));
        }
    }
}

pub fn run_cmd(target: &str, args: &[String]) {
    let (mut root, mut plan) = build_project(false);
    if !plan.targets.iter().any(|t| t.name == target) {
        // Tests are built only when asked for: `run <name>_test`.
        (root, plan) = build_project(true);
    }
    let Some(t) = plan.targets.iter().find(|t| t.name == target) else {
        fail(&format!("no program named '{target}'. Available: {}", names(&plan, |t| t.is_bin)));
    };
    if !t.is_bin {
        fail(&format!("'{target}' is a library, not a program."));
    }
    match Command::new(root.join(&t.output)).args(args).status() {
        Ok(s) => std::process::exit(s.code().unwrap_or(1)),
        Err(e) => fail(&format!("could not run {}: {e}", t.output.display())),
    }
}

/// `cforge check`: compiles every source (tests and benchmarks too) without
/// archiving or linking, so errors show up faster than with `build`.
// ponytail: libraries are still built in full (cached); only the project itself skips linking
pub fn check_cmd() {
    build_with(plan::Options { benches: true, compile_only: true, ..options(true) }, "Checked");
}

/// `cforge bench [filter]`: builds the programs in benches/ (release unless
/// `--profile` says otherwise) and runs each one from the project root.
pub fn bench_cmd(filter: Option<&str>) {
    let f = flags::get();
    let opts = plan::Options { mode: f.profile.unwrap_or(Profile::Release), benches: true, ..options(false) };
    let (root, plan) = build_with(opts, "Built");
    let benches: Vec<&plan::Target> =
        plan.targets.iter().filter(|t| t.is_bench && filter.is_none_or(|f| t.name.contains(f))).collect();
    if benches.is_empty() {
        platform::status("No benchmarks found. Put each benchmark program in its own folder under benches/.");
        return;
    }
    let mut failed = 0;
    for t in benches {
        println!("BENCH {}", t.name);
        match Command::new(root.join(&t.output)).current_dir(&root).status() {
            Ok(s) if s.success() => {}
            Ok(s) => {
                failed += 1;
                println!("FAIL {} (exit {})", t.name, s.code().map_or("signal".to_string(), |c| c.to_string()));
            }
            Err(e) => {
                failed += 1;
                println!("FAIL {} ({e})", t.name);
            }
        }
    }
    if failed > 0 {
        std::process::exit(1);
    }
}

pub fn test_cmd(filter: Option<&str>) {
    let (root, plan) = build_project(true);
    let tests: Vec<&plan::Target> =
        plan.targets.iter().filter(|t| t.is_test && filter.is_none_or(|f| t.name.contains(f))).collect();
    if tests.is_empty() {
        platform::status("No tests found. Put each test program in its own folder under tests/.");
        return;
    }
    let mut failed = 0;
    for t in tests {
        match Command::new(root.join(&t.output)).current_dir(&root).status() {
            Ok(s) if s.success() => println!("PASS {}", t.name),
            Ok(s) => {
                failed += 1;
                println!("FAIL {} (exit {})", t.name, s.code().map_or("signal".to_string(), |c| c.to_string()));
            }
            Err(e) => {
                failed += 1;
                println!("FAIL {} ({e})", t.name);
            }
        }
    }
    if failed > 0 {
        std::process::exit(1);
    }
}

/// Every file under `dir`, descending into the folders `enter` accepts.
/// `visited` holds resolved folder paths so symlink loops end: symlinked
/// source folders are still followed, but each real folder only once.
pub fn walk_files(dir: &Path, enter: &dyn Fn(&Path) -> bool, visited: &mut HashSet<PathBuf>, out: &mut Vec<PathBuf>) {
    if !fs::canonicalize(dir).is_ok_and(|real| visited.insert(real)) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    // Sorted so that which of two links to one folder wins never varies.
    paths.sort();
    for path in paths {
        if path.is_dir() {
            if enter(&path) {
                walk_files(&path, enter, visited, out);
            }
        } else {
            out.push(path);
        }
    }
}

/// A folder cforge made: it holds the engine's state file, or nothing but
/// per-mode folders.
fn looks_like_build_dir(dir: &Path) -> bool {
    dir.join(".cforge-state").is_file()
        || fs::read_dir(dir).is_ok_and(|entries| {
            // Finder and Git drop these into folders; they say nothing.
            entries.flatten().filter(|e| e.file_name() != ".DS_Store" && e.file_name() != ".gitignore").all(|e| {
                use Profile::{Debug, RelWithDebInfo, Release};
                [Debug, Release, RelWithDebInfo].iter().any(|m| e.file_name() == m.dir_name())
            })
        })
}

/// Whether `build` (from the manifest) may be deleted recursively: a
/// dedicated folder inside the project that looks like build output and
/// holds none of the `keep` folders.
fn safe_to_remove(project: &Path, build: &str, keep: &[&str]) -> bool {
    let (Ok(project), Ok(target)) = (fs::canonicalize(project), fs::canonicalize(project.join(build))) else {
        return false;
    };
    !build.is_empty()
        && target != project
        && target.starts_with(&project)
        && looks_like_build_dir(&target)
        && !keep.iter().any(|dir| fs::canonicalize(project.join(dir)).is_ok_and(|d| d.starts_with(&target)))
}

/// Deletes one mode's folder; true if there was one.
/// Refuses (false) when the folder resolves outside the project (`build` is a
/// link elsewhere), is itself a link, or was not made by cforge.
pub fn remove_mode(root: &Path, build: &str, mode: Profile) -> bool {
    let dir = root.join(build).join(mode.dir_name());
    let inside = fs::canonicalize(&dir).ok().zip(fs::canonicalize(root).ok()).is_some_and(|(d, r)| d.starts_with(r));
    // Only a real folder cforge made (it holds the engine's state file): with
    // build = "src" in the manifest, a source folder named debug must survive.
    let ours = fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) && dir.join(".cforge-state").is_file();
    inside && ours && fs::remove_dir_all(dir).is_ok()
}

pub fn clean_cmd(all: bool) {
    let root = project_root();
    let m = load_manifest(&root);
    let build = &m.paths.build;
    let mode = flags::get().mode();
    let dry = flags::get().dry_run;
    if !all {
        let dir = Path::new(build).join(mode.dir_name());
        if !root.join(&dir).is_dir() {
            platform::status(&format!("Nothing to clean in {}/.", dir.display()));
        } else if dry {
            println!("+ rm -rf {}", dir.display());
        } else if remove_mode(&root, build, mode) {
            platform::status(&format!("Cleaned {}/.", dir.display()));
        } else {
            fail(&format!("could not remove {}", dir.display()));
        }
        return;
    }
    if !root.join(build).exists() {
        platform::status(&format!("Nothing to clean in {build}/."));
        return;
    }
    let keep = [m.paths.src.as_str(), m.paths.include.as_str(), m.paths.tests.as_str()];
    if !safe_to_remove(&root, build, &keep) {
        eprintln!(
            "Error: refusing to delete build directory '{build}': it must be a build folder inside the project, holding no sources."
        );
        eprintln!("  Check [paths] build in cforge.toml. If that folder really is disposable, delete it by hand.");
        std::process::exit(1);
    }
    if dry {
        println!("+ rm -rf {build}");
        return;
    }
    fs::remove_dir_all(root.join(build)).unwrap_or_else(|e| fail(&format!("could not remove {build}: {e}")));
    platform::status(&format!("Removed {build}/ (every mode)."));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(label: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cforge_build_{label}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn clean_mode_removes_only_that_mode() {
        let root = scratch("mode");
        for m in ["debug", "release"] {
            fs::create_dir_all(root.join("build").join(m)).unwrap();
            fs::write(root.join("build").join(m).join("x"), "").unwrap();
            fs::write(root.join("build").join(m).join(".cforge-state"), "").unwrap();
        }
        assert!(remove_mode(&root, "build", Profile::Debug));
        assert!(!root.join("build/debug").exists());
        assert!(root.join("build/release/x").exists());
        assert!(!remove_mode(&root, "build", Profile::Debug), "nothing left to remove");
    }

    #[test]
    fn clean_only_deletes_folders_cforge_made() {
        // A manifest with build = "src" must not let `clean` delete src/debug.
        let root = scratch("notmine");
        fs::create_dir_all(root.join("src/debug")).unwrap();
        fs::write(root.join("src/debug/mine.c"), "int x;").unwrap();
        assert!(!remove_mode(&root, "src", Profile::Debug));
        assert!(root.join("src/debug/mine.c").exists());
    }

    #[cfg(unix)]
    #[test]
    fn clean_will_not_delete_a_mode_folder_that_is_a_link() {
        let root = scratch("modelink");
        let elsewhere = root.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(elsewhere.join(".cforge-state"), "").unwrap();
        fs::create_dir_all(root.join("build")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("build/debug")).unwrap();
        assert!(!remove_mode(&root, "build", Profile::Debug));
        assert!(elsewhere.join(".cforge-state").exists());
    }

    #[cfg(unix)]
    #[test]
    fn clean_will_not_delete_through_a_build_link_that_leaves_the_project() {
        let base = scratch("cleanlink");
        let project = base.join("project");
        let outside = base.join("outside");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(outside.join("debug")).unwrap();
        fs::write(outside.join("debug/precious"), "keep").unwrap();
        std::os::unix::fs::symlink(&outside, project.join("build")).unwrap();
        assert!(!remove_mode(&project, "build", Profile::Debug));
        assert!(outside.join("debug/precious").exists(), "deleted a folder outside the project");
    }

    /// `paths.build` comes from the project's cforge.toml and `clean --all`
    /// deletes it recursively.
    #[test]
    fn clean_all_only_deletes_a_dedicated_folder_inside_the_project() {
        let base = scratch("cleanall");
        let project = base.join("project");
        for dir in ["project/src", "project/include", "project/build", "project/out/debug", "outside"] {
            fs::create_dir_all(base.join(dir)).unwrap();
        }
        let keep = ["src", "include"];
        for good in ["build", "out/debug"] {
            assert!(safe_to_remove(&project, good, &keep), "{good} was refused");
        }
        let outside = base.join("outside").display().to_string();
        for bad in ["", ".", "..", "../outside", "src", "include", "build/..", outside.as_str()] {
            assert!(!safe_to_remove(&project, bad, &keep), "'{bad}' would have been deleted");
        }
        // Not named like sources, but not a build folder either.
        for other in ["docs", ".git"] {
            fs::create_dir_all(project.join(other)).unwrap();
            fs::write(project.join(other).join("keep.txt"), "").unwrap();
            assert!(!safe_to_remove(&project, other, &keep), "'{other}' would have been deleted");
        }
        // A folder holding the engine's state file is a build folder.
        fs::write(project.join("out/debug/.cforge-state"), "").unwrap();
        assert!(safe_to_remove(&project, "out/debug", &keep));
        fs::write(project.join("build/app"), "").unwrap();
        assert!(!safe_to_remove(&project, "build", &keep), "build/ holds a stray file and no state");
        fs::write(project.join("build/.cforge-state"), "").unwrap();
        assert!(safe_to_remove(&project, "build", &keep));
        fs::remove_dir_all(&base).unwrap();
    }

    /// Two links back to the parent would otherwise be walked about 2^32
    /// times before the OS gave up on the path.
    #[cfg(unix)]
    #[test]
    fn symlink_loops_are_walked_once() {
        let base = scratch("symloop");
        fs::create_dir_all(base.join("src")).unwrap();
        fs::write(base.join("src/main.c"), "").unwrap();
        std::os::unix::fs::symlink(".", base.join("src/a")).unwrap();
        std::os::unix::fs::symlink(".", base.join("src/b")).unwrap();

        let (done, wait) = std::sync::mpsc::channel();
        let root = base.clone();
        std::thread::spawn(move || {
            let mut files = Vec::new();
            walk_files(&root.join("src"), &|_| true, &mut Default::default(), &mut files);
            done.send(files.len()).ok();
        });
        assert_eq!(wait.recv_timeout(std::time::Duration::from_secs(5)), Ok(1));
        fs::remove_dir_all(&base).unwrap();
    }
}
