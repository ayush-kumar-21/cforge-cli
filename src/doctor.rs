//! `cforge doctor`: is there a compiler, does it support the project's standard, and
//! is everything else a build needs (archiver, cache, lock, libraries) in place?
use crate::color::{green, red, yellow};
use crate::deps::Cache;
use crate::manifest::{self, Lang};
use crate::platform::{c_compiler, compiler_version, cxx_compiler, has_compiler, os, probe_std, run_capture, Os};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    Problem,
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub level: Level,
    pub name: String,
    pub detail: String,
}

/// What the machine offers; tests replace it.
pub struct Env {
    pub has_ar: bool,
    pub has_git: bool,
    pub path_dirs: Vec<PathBuf>,
}

impl Env {
    pub fn real() -> Env {
        Env {
            has_ar: crate::platform::command_exists("ar"),
            has_git: crate::platform::command_exists("git"),
            path_dirs: std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default(),
        }
    }
}

/// The same folder however it is spelled: through a link, with `..`, or (on
/// Windows) in another letter case.
fn same_dir(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    if let (Ok(x), Ok(y)) = (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        return x == y;
    }
    cfg!(windows) && a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

fn finding(level: Level, name: &str, detail: impl Into<String>) -> Finding {
    Finding { level, name: name.into(), detail: detail.into() }
}

fn dir_size(dir: &Path, depth: usize) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() && depth < 12 => dir_size(&e.path(), depth + 1),
            Ok(m) if m.is_file() => m.len(),
            _ => 0,
        })
        .sum()
}

/// Everything except the compiler probes: archiver, cache, lock, libraries, PATH.
pub fn checks(root: &Path, cache: &Cache, prefix: &Path, env: &Env) -> Vec<Finding> {
    let mut out = Vec::new();
    if env.has_ar {
        out.push(finding(Level::Ok, "ar", "found"));
    } else {
        out.push(finding(Level::Problem, "ar", "missing: static libraries and libraries from source need it (install binutils or the Xcode command line tools)"));
    }
    let probe = cache.root.join(".doctor-probe");
    let writable = std::fs::create_dir_all(&cache.root).and_then(|()| std::fs::write(&probe, "x")).is_ok();
    let _ = std::fs::remove_file(&probe);
    if writable {
        let mib = dir_size(&cache.root, 0) / (1024 * 1024);
        out.push(finding(Level::Ok, "cache", format!("{} ({mib} MiB)", cache.root.display())));
    } else {
        out.push(finding(
            Level::Problem,
            "cache",
            format!("{} is not writable; set CFORGE_CACHE to a folder you own", cache.root.display()),
        ));
    }
    if root.join("cforge.toml").exists() {
        if let Err(e) = manifest::load(root) {
            out.push(finding(Level::Problem, "cforge.toml", e));
        }
    }
    if let Ok(m) = manifest::load(root) {
        let deps: Vec<_> =
            m.dependencies().unwrap_or_default().into_iter().chain(m.dev_dependencies().unwrap_or_default()).collect();
        let lock = crate::lockfile::load(root).unwrap_or_else(|_| crate::lockfile::Lock::empty());
        if !deps.is_empty() {
            if lock.covers(&deps) {
                out.push(finding(Level::Ok, "lock", "cforge.lock covers cforge.toml"));
            } else {
                out.push(finding(Level::Warn, "lock", "cforge.lock is out of date; run `cforge lock`"));
            }
        }
        for d in &deps {
            if d.source == crate::manifest::Source::System {
                match crate::deps::system::find(&d.name, &crate::deps::system::SearchPaths::standard()) {
                    Ok(_) => out.push(finding(Level::Ok, &d.name, "system library found")),
                    Err(e) => out.push(finding(Level::Problem, &d.name, e)),
                }
            } else if let Some(l) = lock.get(&d.name) {
                if !cache.sources().join(&l.hash).join(".complete").is_file() {
                    out.push(finding(Level::Warn, &d.name, "not in the cache; run `cforge sync`"));
                }
            }
        }
    }
    if !env.has_git {
        out.push(finding(Level::Warn, "git", "not found (only `cforge new --git` needs it)"));
    }
    let bin = prefix.join("bin");
    if prefix.join("share/cforge/receipts").is_dir() && !env.path_dirs.iter().any(|d| same_dir(d, &bin)) {
        out.push(finding(
            Level::Warn,
            "PATH",
            format!("{} is not on PATH, so installed programs will not be found", bin.display()),
        ));
    }
    out
}

/// A missing compiler stops this project's build only for its own language.
fn needs_compiler(project: Option<Lang>, lang: Lang) -> bool {
    project.is_none_or(|l| l == lang)
}

/// Prints the verdict; `true` when it is a problem.
fn check(name: &str, compiler: &str, pinned: Option<(&str, &str)>) -> bool {
    if !has_compiler(compiler) {
        println!("{name}: {} (run: cforge toolchain install {name})", red("missing"));
        return true;
    }
    let version = compiler_version(compiler).unwrap_or_default();
    let first = version.lines().next().unwrap_or("");
    match pinned {
        Some((std, lang)) if !probe_std(compiler, &format!("-std={std}"), lang) => println!(
            "{name}: {} ({compiler} is present, but the project's standard {std} isn't supported — run 'cforge std <lower>' or upgrade the compiler)",
            red("version mismatch")
        ),
        _ => {
            println!("{name}: {} ({compiler}: {first})", green("ok"));
            return false;
        }
    }
    true
}

pub fn run() {
    let project = manifest::load(Path::new(".")).ok().map(|m| (m.project.language, m.project.standard));
    let pin = |lang: Lang, probe_lang: &'static str| match &project {
        Some((l, s)) if *l == lang => Some((s.clone(), probe_lang)),
        _ => None,
    };
    let c_pin = pin(Lang::C, "c");
    let cxx_pin = pin(Lang::Cpp, "c++");
    let lang = project.as_ref().map(|(l, _)| *l);
    let mut problems = 0;
    let managed = manifest::load(Path::new(".")).ok().and_then(|m| crate::zig::command_for(&m));
    if let Some(w) = manifest::load(Path::new(".")).ok().and_then(|m| crate::zig::system_library_warning(&m)) {
        println!("zig: {} ({w})", yellow("warning"));
    }
    if let Some(found) = &managed {
        // The project builds with zig, so the system compilers do not matter.
        match found {
            Ok(cmd) => {
                let probe = project.as_ref().map(|(_, s)| s.as_str());
                let lang = project.as_ref().map(|(l, _)| *l).unwrap_or(Lang::C);
                let pinned = probe.map(|s| (s, if lang == Lang::C { "c" } else { "c++" }));
                if check("zig", cmd, pinned) {
                    problems += 1;
                }
            }
            Err(e) => {
                println!("zig: {} ({e})", red("missing"));
                problems += 1;
            }
        }
    } else if check("c", &c_compiler(), c_pin.as_ref().map(|(s, l)| (s.as_str(), *l))) && needs_compiler(lang, Lang::C)
    {
        problems += 1;
    }
    if managed.is_none()
        && check("cpp", &cxx_compiler(), cxx_pin.as_ref().map(|(s, l)| (s.as_str(), *l)))
        && needs_compiler(lang, Lang::Cpp)
    {
        problems += 1;
    }
    if os() == Os::Macos {
        if let Some(v) = run_capture("xcrun", &["--sdk", "macosx", "--show-sdk-version"]) {
            println!("sdk: MacOSX{v}.sdk");
        }
    }
    let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    // zig brings its own archiver.
    let env = Env { has_ar: managed.is_some() || Env::real().has_ar, ..Env::real() };
    for f in checks(&root, &Cache::standard(), &crate::install::default_prefix(), &env) {
        let (tag, color): (&str, fn(&str) -> String) = match f.level {
            Level::Ok => ("ok", green),
            Level::Warn => ("warning", yellow),
            Level::Problem => ("problem", red),
        };
        if f.level == Level::Problem {
            problems += 1;
        }
        println!("{}: {} ({})", f.name, color(tag), f.detail);
    }
    if project.is_none() {
        println!("{}", yellow("no cforge.toml here: run 'cforge init' to start a project"));
    }
    if problems > 0 {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{Dependency, Kind, Manifest, Source};

    fn project(label: &str) -> (PathBuf, Cache, PathBuf) {
        let root = std::env::temp_dir().join(format!("cforge_doctor_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Manifest::new("demo", Lang::C, Kind::Bin, None).save(&root).unwrap();
        (root.clone(), Cache::at(&root.join("cache")), root.join("prefix"))
    }

    fn env() -> Env {
        Env { has_ar: true, has_git: true, path_dirs: vec![] }
    }

    fn worst(f: &[Finding]) -> Option<&Finding> {
        f.iter().find(|f| f.level == Level::Problem)
    }

    fn with_dep(root: &Path, d: &Dependency) {
        let mut m = manifest::load(root).unwrap();
        m.add_dependency(false, d);
        m.save(root).unwrap();
    }

    #[test]
    fn a_clean_project_has_no_problems_or_warnings() {
        let (root, cache, prefix) = project("clean");
        let f = checks(&root, &cache, &prefix, &env());
        assert!(f.iter().all(|f| f.level == Level::Ok), "{f:?}");
    }

    #[test]
    fn a_broken_manifest_is_a_problem_not_a_missing_one() {
        let (root, cache, prefix) = project("broken");
        std::fs::write(root.join("cforge.toml"), "[project]\nname = \"a/b\"\nlanguage = \"c\"\nkind = \"bin\"\n")
            .unwrap();
        let f = checks(&root, &cache, &prefix, &env());
        let p = worst(&f).unwrap();
        assert!(p.name == "cforge.toml" && p.detail.contains("name"), "{p:?}");
    }

    #[test]
    fn only_the_projects_own_language_needs_its_compiler() {
        assert!(needs_compiler(Some(Lang::C), Lang::C) && !needs_compiler(Some(Lang::C), Lang::Cpp));
        assert!(needs_compiler(None, Lang::C) && needs_compiler(None, Lang::Cpp));
    }

    #[test]
    fn a_missing_ar_is_a_problem() {
        let (root, cache, prefix) = project("ar");
        let f = checks(&root, &cache, &prefix, &Env { has_ar: false, ..env() });
        assert_eq!(worst(&f).unwrap().name, "ar");
    }

    #[test]
    fn an_out_of_date_lock_is_a_warning_naming_cforge_lock() {
        let (root, cache, prefix) = project("lock");
        with_dep(
            &root,
            &Dependency {
                name: "z".into(),
                source: Source::Url { url: "https://example.org/z.tgz".into(), sha256: "a".repeat(64) },
                build: None,
            },
        );
        let f = checks(&root, &cache, &prefix, &env());
        let w = f.iter().find(|f| f.name == "lock").unwrap();
        assert!(w.level == Level::Warn && w.detail.contains("cforge lock"), "{w:?}");
    }

    #[test]
    fn an_uncached_dependency_is_a_warning_naming_cforge_sync() {
        let (root, cache, prefix) = project("uncached");
        let d = Dependency {
            name: "z".into(),
            source: Source::Url { url: "https://example.org/z.tgz".into(), sha256: "a".repeat(64) },
            build: None,
        };
        with_dep(&root, &d);
        let mut lock = crate::lockfile::Lock::empty();
        lock.upsert(crate::lockfile::Locked {
            name: "z".into(),
            source: "https://example.org/z.tgz".into(),
            resolved: "https://example.org/z.tgz".into(),
            hash: "a".repeat(64),
        });
        lock.save(&root).unwrap();
        let f = checks(&root, &cache, &prefix, &env());
        let w = f.iter().find(|f| f.name == "z").unwrap();
        assert!(w.level == Level::Warn && w.detail.contains("cforge sync"), "{w:?}");
        assert!(f.iter().find(|f| f.name == "lock").unwrap().level == Level::Ok);
    }

    #[test]
    fn a_missing_system_library_is_a_problem_with_a_hint() {
        let (root, cache, prefix) = project("system");
        with_dep(&root, &Dependency { name: "nosuchlib".into(), source: Source::System, build: None });
        let f = checks(&root, &cache, &prefix, &env());
        let p = worst(&f).unwrap();
        assert!(p.name == "nosuchlib" && p.detail.contains("not found"), "{p:?}");
    }

    #[test]
    fn an_unwritable_cache_is_a_problem() {
        let (root, _, prefix) = project("cache");
        let blocker = root.join("file");
        std::fs::write(&blocker, "x").unwrap();
        let cache = Cache::at(&blocker.join("cache"));
        let f = checks(&root, &cache, &prefix, &env());
        assert_eq!(worst(&f).unwrap().name, "cache");
    }

    #[test]
    fn the_prefix_bin_missing_from_path_is_a_warning_only_after_something_was_installed() {
        let (root, cache, prefix) = project("path");
        assert!(checks(&root, &cache, &prefix, &env()).iter().all(|f| f.name != "PATH"));
        std::fs::create_dir_all(prefix.join("share/cforge/receipts")).unwrap();
        assert!(checks(&root, &cache, &prefix, &env()).iter().any(|f| f.name == "PATH" && f.level == Level::Warn));
        let on_path = Env { path_dirs: vec![prefix.join("bin")], ..env() };
        assert!(checks(&root, &cache, &prefix, &on_path).iter().all(|f| f.name != "PATH"));
    }

    #[test]
    fn a_path_entry_spelled_differently_still_counts_as_the_prefix_bin() {
        let (root, cache, prefix) = project("pathspell");
        std::fs::create_dir_all(prefix.join("share/cforge/receipts")).unwrap();
        std::fs::create_dir_all(prefix.join("bin")).unwrap();
        // The same folder through a `..` and a trailing slash.
        let odd = prefix.join("share").join("..").join("bin").join("");
        let env = Env { path_dirs: vec![odd], ..env() };
        assert!(checks(&root, &cache, &prefix, &env).iter().all(|f| f.name != "PATH"));
    }
}
