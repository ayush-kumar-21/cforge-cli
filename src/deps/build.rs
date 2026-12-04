//! Building a dependency's sources into a cached static library.
use crate::deps::{resolve_one, Cache};
use crate::engine::plan::{self, Extras};
use crate::flags::Profile;
use crate::lockfile::Lock;
use crate::manifest::{self, Dependency, Kind, Lang, Manifest, Source};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// What a project needs from one built (or found) dependency. Paths are absolute.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Built {
    pub name: String,
    pub include_dirs: Vec<PathBuf>,
    pub archives: Vec<PathBuf>,
    pub libs: Vec<String>,
    /// `-L` folders for `libs` that are not in the compiler's default search path.
    pub lib_dirs: Vec<PathBuf>,
    pub system_flags: Vec<String>,
}

const MAX_DEPTH: usize = 16;

/// A dependency ready to build: its manifest (real or made up), the plan
/// extras for compiling it, the libraries it needs itself, and its headers.
pub struct Prepared {
    pub manifest: Manifest,
    pub extras: Extras,
    pub own_deps: Vec<Dependency>,
    pub include_dirs: Vec<PathBuf>,
}

fn star_match(pattern: &[u8], name: &[u8]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some((b'*', rest)) => (0..=name.len()).any(|i| star_match(rest, &name[i..])),
        Some((c, rest)) => name.first() == Some(c) && star_match(rest, &name[1..]),
    }
}

/// Files under `dir` (relative paths) that match `pattern`: literal folders,
/// `*` inside a name. No `**`, no `..`: manifest validation already refused those.
fn expand(dir: &Path, pattern: &str) -> Result<Vec<PathBuf>, String> {
    if pattern.contains("**") {
        return Err(format!("{pattern:?}: ** is not supported; list folders explicitly"));
    }
    let comps: Vec<&str> = pattern.split('/').filter(|c| !c.is_empty() && *c != ".").collect();
    let mut found = vec![PathBuf::new()];
    for (i, c) in comps.iter().enumerate() {
        let last = i + 1 == comps.len();
        let mut next = Vec::new();
        for base in &found {
            if c.contains('*') {
                let Ok(rd) = std::fs::read_dir(dir.join(base)) else { continue };
                let mut names: Vec<_> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
                names.sort();
                for n in names {
                    if star_match(c.as_bytes(), n.as_bytes()) {
                        next.push(base.join(&n));
                    }
                }
            } else {
                next.push(base.join(c));
            }
        }
        found = if last { next } else { next.into_iter().filter(|p| dir.join(p).is_dir()).collect() };
    }
    Ok(found.into_iter().filter(|p| dir.join(p).is_file()).collect())
}

/// How to build the dependency `d` whose sources are in `dir`.
pub fn prepare(d: &Dependency, dir: &Path) -> Result<Prepared, String> {
    let name = &d.name;
    if dir.join("cforge.toml").is_file() {
        let mut m = manifest::load(dir).map_err(|e| format!("dependency {name:?}: {e}"))?;
        // The consumer's compiler is used, never one a dependency picks.
        m.toolchain = manifest::Toolchain::default();
        let own_deps = m.dependencies().map_err(|e| format!("dependency {name:?}: {e}"))?;
        let inc = dir.join(&m.paths.include);
        let include_dirs = if inc.is_dir() { vec![inc] } else { Vec::new() };
        return Ok(Prepared {
            manifest: m,
            extras: Extras { library_only: true, ..Extras::default() },
            own_deps,
            include_dirs,
        });
    }
    let spec = d.build.clone().unwrap_or_default();
    let mut files: Vec<PathBuf> = Vec::new();
    for g in &spec.sources {
        let hit: Vec<PathBuf> = expand(dir, g)
            .map_err(|e| format!("dependency {name:?}: {e}"))?
            .into_iter()
            .filter(|p| plan::source_lang(p).is_some())
            .collect();
        if hit.is_empty() {
            return Err(format!("dependency {name:?}: build.sources pattern {g:?} matches no source files"));
        }
        files.extend(hit);
    }
    files.sort();
    files.dedup();
    let include_dirs: Vec<PathBuf> = if spec.include.is_empty() {
        [dir.join("include")].into_iter().filter(|p| p.is_dir()).collect()
    } else {
        spec.include.iter().map(|i| dir.join(i)).collect()
    };
    if files.is_empty() {
        // No sources to compile: a header-only library, if it has headers to offer.
        if d.build.is_none() && include_dirs.is_empty() {
            return Err(format!(
                "dependency {name:?} has no cforge.toml and no headers folder; add a [dependencies.{name}.build] table with sources = [\"*.c\"] (and include = [...])"
            ));
        }
        let mut m = Manifest::new(name, Lang::C, Kind::HeaderOnly, None);
        m.paths.src = ".".into();
        return Ok(Prepared {
            manifest: m,
            extras: Extras { library_only: true, ..Extras::default() },
            own_deps: Vec::new(),
            include_dirs,
        });
    }
    let langs: Vec<Lang> = files.iter().filter_map(|f| plan::source_lang(f)).collect();
    let lang = langs[0];
    if langs.iter().any(|l| *l != lang) {
        return Err(format!("dependency {name:?} mixes C and C++ sources; a library has one language"));
    }
    let mut m = Manifest::new(name, lang, Kind::Lib, spec.std.as_deref());
    manifest::validate_standard(lang, &m.project.standard).map_err(|e| format!("dependency {name:?}: {e}"))?;
    m.paths.src = ".".into();
    let own_includes: Vec<PathBuf> = spec.include.iter().map(PathBuf::from).collect();
    let extras = Extras { sources: Some(files), own_includes, library_only: true, ..Extras::default() };
    Ok(Prepared { manifest: m, extras, own_deps: Vec::new(), include_dirs })
}

/// A short name for one build of one dependency: same source, compiler, mode,
/// standard and flags give the same folder, so projects share the result.
pub fn build_key(hash: &str, compiler_id: &str, mode: Profile, std: &str, cflags: &str) -> String {
    crate::sha256::hex(format!("{hash}\0{compiler_id}\0{}\0{std}\0{cflags}", mode.dir_name()).as_bytes())[..16]
        .to_string()
}

/// One builder at a time per folder: two cforge processes sharing a cache must
/// not write the same objects. A lock file older than ten minutes is stale.
struct BuildLock(PathBuf);

impl BuildLock {
    fn acquire(path: PathBuf) -> Result<BuildLock, String> {
        for _ in 0..1200 {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut f) => {
                    use std::io::Write;
                    let _ = write!(f, "{}", std::process::id());
                    return Ok(BuildLock(path));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let old = std::fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age > std::time::Duration::from_secs(600));
                    if old {
                        let _ = std::fs::remove_file(&path);
                    } else {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                }
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        Err(format!("timed out waiting for another cforge to finish building ({})", path.display()))
    }
}

impl Drop for BuildLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

struct Walk<'a> {
    cache: &'a Cache,
    root_name: &'a str,
    mode: Profile,
    lock: &'a mut Lock,
    sources: HashMap<String, Source>,
    built: HashMap<String, Built>,
    stack: Vec<String>,
    post: Vec<String>,
}

fn describe(s: &Source) -> String {
    match s {
        Source::Git { url, tag, rev } => format!("{url} @ {}", tag.as_deref().or(rev.as_deref()).unwrap_or("")),
        Source::Url { url, .. } => crate::deps::fetch::display_url(url),
        Source::System => "a system library".to_string(),
    }
}

impl Walk<'_> {
    fn visit(&mut self, d: &Dependency) -> Result<(), String> {
        if d.name == self.root_name {
            return Err(format!("dependency {:?} has the same name as the project", d.name));
        }
        if self.stack.contains(&d.name) {
            let mut loop_ = self.stack.clone();
            loop_.push(d.name.clone());
            return Err(format!("dependency cycle: {}", loop_.join(" -> ")));
        }
        if let Some(prev) = self.sources.get(&d.name) {
            if *prev != d.source {
                return Err(format!(
                    "dependency {:?} is required from two different sources: {} and {}",
                    d.name,
                    describe(prev),
                    describe(&d.source)
                ));
            }
            return Ok(());
        }
        if self.stack.len() >= MAX_DEPTH {
            return Err(format!("dependencies are nested more than {MAX_DEPTH} deep: {}", self.stack.join(" -> ")));
        }
        self.sources.insert(d.name.clone(), d.source.clone());
        self.stack.push(d.name.clone());
        let built = self.build_one(d);
        self.stack.pop();
        self.built.insert(d.name.clone(), built?);
        self.post.push(d.name.clone());
        Ok(())
    }

    fn build_one(&mut self, d: &Dependency) -> Result<Built, String> {
        if d.source == Source::System {
            resolve_one(self.cache, d, self.lock, false, self.stack.len() == 1 || self.cache.trust_all_hosts)?; // records it in the lock
            return crate::deps::system::find(&d.name, &crate::deps::system::SearchPaths::standard());
        }
        let fetched =
            resolve_one(self.cache, d, self.lock, false, self.stack.len() == 1 || self.cache.trust_all_hosts)?;
        let mut p = prepare(d, &fetched.dir)?;
        for t in &p.own_deps {
            self.visit(t)?;
        }
        p.extras.deps = p.own_deps.iter().filter_map(|t| self.built.get(&t.name).cloned()).collect();
        let m = &mut p.manifest;
        let compiler =
            if m.project.language == Lang::C { crate::platform::c_compiler() } else { crate::platform::cxx_compiler() };
        let cflags =
            std::env::var(if m.project.language == Lang::C { "CFLAGS" } else { "CXXFLAGS" }).unwrap_or_default();
        let ident = crate::engine::state::tool_identity(crate::platform::command_parts(&compiler).0);
        let key = build_key(&fetched.locked.hash, &ident, self.mode, &m.project.standard, &cflags);
        m.paths.build = format!("build-{key}");
        if m.project.kind == Kind::Bin {
            return Err(format!("dependency {:?} is a program (kind = \"bin\"), not a library", d.name));
        }
        if m.project.kind != Kind::HeaderOnly {
            let _guard = BuildLock::acquire(fetched.dir.join(format!("{}.lock", m.paths.build)))?;
            let opts = plan::Options { mode: self.mode, standard: None, tests: false };
            let (_, done) = crate::engine::exec::build_manifest(&fetched.dir, m, &opts, None, &p.extras)
                .map_err(|e| format!("building dependency {:?}: {e}", d.name))?;
            let note = if done.ran == 0 { " (cached)" } else { "" };
            crate::platform::status(&format!("Building dependency {}{note}", d.name));
        }
        let archives = if m.project.kind == Kind::Lib {
            vec![fetched.dir.join(&m.paths.build).join(self.mode.dir_name()).join(format!("lib{}.a", m.project.name))]
        } else {
            Vec::new()
        };
        let libs =
            m.link.libs.iter().chain(if cfg!(windows) { m.link.windows.iter() } else { [].iter() }).cloned().collect();
        Ok(Built {
            name: d.name.clone(),
            include_dirs: p.include_dirs,
            archives,
            libs,
            lib_dirs: Vec::new(),
            system_flags: Vec::new(),
        })
    }
}

/// Builds every dependency of the project (dev-dependencies too when `tests`),
/// each library after the libraries it needs, and returns them in link order:
/// a library comes before the libraries it uses. `lock` gains entries for
/// libraries of libraries; the caller saves it.
pub fn build_all(
    cache: &Cache,
    m: &Manifest,
    mode: Profile,
    tests: bool,
    lock: &mut Lock,
) -> Result<Vec<Built>, String> {
    let mut deps = m.dependencies()?;
    if tests {
        deps.extend(m.dev_dependencies()?);
    }
    let mut walk = Walk {
        cache,
        root_name: &m.project.name,
        mode,
        lock,
        sources: HashMap::new(),
        built: HashMap::new(),
        stack: Vec::new(),
        post: Vec::new(),
    };
    for d in &deps {
        walk.visit(d)?;
    }
    let Walk { post, mut built, .. } = walk;
    Ok(post.iter().rev().filter_map(|n| built.remove(n)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deps::testserver::{tar_gz, Reply, Server};
    use crate::manifest::BuildSpec;

    fn temp(label: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cforge_depbuild_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn tree(label: &str, files: &[(&str, &str)]) -> PathBuf {
        let d = temp(label);
        for (f, body) in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        d
    }

    fn dep(name: &str, spec: Option<BuildSpec>) -> Dependency {
        Dependency {
            name: name.into(),
            source: Source::Url { url: format!("https://x.test/{name}.tgz"), sha256: "0".repeat(64) },
            build: spec,
        }
    }

    fn spec(sources: &[&str], include: &[&str]) -> Option<BuildSpec> {
        Some(BuildSpec {
            sources: sources.iter().map(|s| s.to_string()).collect(),
            include: include.iter().map(|s| s.to_string()).collect(),
            std: None,
        })
    }

    #[test]
    fn a_library_with_its_own_manifest_is_built_from_it_and_its_toolchain_pin_is_ignored() {
        let dir = tree(
            "own",
            &[
                ("cforge.toml", "[project]\nname = \"alib\"\nlanguage = \"c\"\nstandard = \"c99\"\nkind = \"lib\"\n[toolchain]\nc = \"/definitely/not/a/compiler\"\n"),
                ("src/a.c", "int a(void){return 1;}\n"),
                ("include/a.h", "int a(void);\n"),
            ],
        );
        let p = prepare(&dep("alib", None), &dir).unwrap();
        assert_eq!(p.manifest.project.standard, "c99", "a dependency keeps its own standard");
        assert!(p.manifest.toolchain.c.is_none(), "its compiler pin is dropped");
        assert_eq!(p.include_dirs, vec![dir.join("include")]);
        assert!(p.extras.library_only);
    }

    #[test]
    fn a_build_table_expands_globs_and_makes_a_manifest() {
        let dir = tree("glob", &[("zl.c", "int z;\n"), ("src/y.c", "int y;\n"), ("src/y.h", "\n"), ("zl.h", "\n")]);
        let p = prepare(&dep("zl", spec(&["*.c", "src/*.c"], &["."])), &dir).unwrap();
        assert_eq!(p.extras.sources.unwrap(), vec![PathBuf::from("src/y.c"), PathBuf::from("zl.c")]);
        assert_eq!(p.manifest.project.kind, Kind::Lib);
        assert_eq!(p.manifest.project.language, Lang::C);
        assert_eq!(p.include_dirs, vec![dir.join(".")]);
        assert_eq!(p.extras.own_includes, vec![PathBuf::from(".")]);
    }

    #[test]
    fn a_library_with_only_headers_is_header_only() {
        let dir = tree("hdr", &[("include/h.h", "#define H 1\n")]);
        let p = prepare(&dep("hdr", None), &dir).unwrap();
        assert_eq!(p.manifest.project.kind, Kind::HeaderOnly);
        assert_eq!(p.include_dirs, vec![dir.join("include")]);
    }

    #[test]
    fn no_manifest_and_no_build_table_says_what_to_add() {
        let dir = tree("nothing", &[("README", "x")]);
        let e = prepare(&dep("lonely", None), &dir).map(|_| ()).unwrap_err();
        assert!(e.contains("lonely") && e.contains("[dependencies.lonely.build]"), "{e}");
    }

    #[test]
    fn a_glob_matching_nothing_names_the_dependency_and_the_pattern() {
        let dir = tree("nomatch", &[("a.c", "\n")]);
        let e = prepare(&dep("zl", spec(&["lib/*.c"], &[])), &dir).map(|_| ()).unwrap_err();
        assert!(e.contains("zl") && e.contains("lib/*.c"), "{e}");
    }

    #[test]
    fn mixed_c_and_cpp_sources_are_an_error() {
        let dir = tree("mixed", &[("a.c", "\n"), ("b.cpp", "\n")]);
        let e = prepare(&dep("mix", spec(&["*.c", "*.cpp"], &[])), &dir).map(|_| ()).unwrap_err();
        assert!(e.contains("mix") && e.contains("one language"), "{e}");
    }

    #[test]
    fn the_build_key_changes_with_flags_mode_compiler_standard_and_source() {
        let base = build_key("h", "cc:1", Profile::Debug, "c17", "");
        assert_eq!(base, build_key("h", "cc:1", Profile::Debug, "c17", ""));
        for other in [
            build_key("h2", "cc:1", Profile::Debug, "c17", ""),
            build_key("h", "cc:2", Profile::Debug, "c17", ""),
            build_key("h", "cc:1", Profile::Release, "c17", ""),
            build_key("h", "cc:1", Profile::Debug, "c11", ""),
            build_key("h", "cc:1", Profile::Debug, "c17", "-DX"),
        ] {
            assert_ne!(base, other);
        }
    }

    #[test]
    fn a_second_builder_waits_for_the_lock_and_a_stale_lock_is_taken_over() {
        let d = temp("lock");
        let path = d.join("x.lock");
        let first = BuildLock::acquire(path.clone()).unwrap();
        let p2 = path.clone();
        let waiter = std::thread::spawn(move || BuildLock::acquire(p2).map(|_| ()));
        std::thread::sleep(std::time::Duration::from_millis(250));
        assert!(!waiter.is_finished());
        drop(first);
        assert!(waiter.join().unwrap().is_ok());
        // a lock left by a dead process, an hour old
        std::fs::write(&path, "999999").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
        assert!(BuildLock::acquire(path).is_ok());
    }

    // ---- end to end with a real compiler (skipped when there is none) ----

    fn have_cc() -> bool {
        crate::platform::command_exists("cc") && crate::platform::command_exists("ar")
    }

    struct Fx {
        cache: Cache,
        server: Server,
        root: PathBuf,
    }

    fn fixture(label: &str) -> Fx {
        let server = Server::start();
        let root = temp(label);
        Fx { cache: Cache::at(&root.join("cache")), server, root }
    }

    impl Fx {
        fn publish(&self, name: &str, files: &[(&str, &str)]) -> Dependency {
            let bytes = tar_gz(&files.iter().map(|(n, c)| (*n, c.as_bytes())).collect::<Vec<_>>());
            self.server.route(&format!("/{name}.tgz"), Reply::Body(bytes.clone()));
            Dependency {
                name: name.into(),
                source: Source::Url {
                    url: self.server.url(&format!("/{name}.tgz")),
                    sha256: crate::sha256::hex(&bytes),
                },
                build: None,
            }
        }
        fn project(&self, deps: &[Dependency]) -> Manifest {
            let mut m = Manifest::new("demo", Lang::C, Kind::Bin, None);
            for d in deps {
                m.add_dependency(false, d);
            }
            m
        }
    }

    fn cforge_toml(name: &str, kind: &str, extra: &str) -> String {
        format!("[project]\nname = \"{name}\"\nlanguage = \"c\"\nkind = \"{kind}\"\n{extra}")
    }

    #[test]
    fn builds_a_library_with_its_own_manifest_and_a_second_project_reuses_it() {
        if !have_cc() {
            return;
        }
        let fx = fixture("own_build");
        let a = fx.publish(
            "alib",
            &[
                ("cforge.toml", &cforge_toml("alib", "lib", "")),
                ("src/a.c", "int a_val(void){return 7;}\n"),
                ("include/a.h", "int a_val(void);\n"),
            ],
        );
        let mut lock = Lock::empty();
        let built =
            build_all(&fx.cache, &fx.project(std::slice::from_ref(&a)), Profile::Debug, false, &mut lock).unwrap();
        assert_eq!(built.len(), 1);
        assert!(built[0].archives[0].is_file(), "{:?}", built[0].archives);
        assert!(built[0].include_dirs[0].join("a.h").is_file());
        let mtime = std::fs::metadata(&built[0].archives[0]).unwrap().modified().unwrap();
        let mut lock2 = Lock::empty();
        let again = build_all(&fx.cache, &fx.project(&[a]), Profile::Debug, false, &mut lock2).unwrap();
        assert_eq!(again[0].archives, built[0].archives, "same folder in the shared cache");
        assert_eq!(std::fs::metadata(&again[0].archives[0]).unwrap().modified().unwrap(), mtime, "nothing was rebuilt");
    }

    #[test]
    fn builds_a_library_from_a_build_table() {
        if !have_cc() {
            return;
        }
        let fx = fixture("table_build");
        let mut z = fx.publish("zl", &[("zl.c", "int zl(void){return 3;}\n"), ("zl.h", "int zl(void);\n")]);
        z.build = spec(&["*.c"], &["."]);
        let built = build_all(&fx.cache, &fx.project(&[z]), Profile::Release, false, &mut Lock::empty()).unwrap();
        assert!(built[0].archives[0].is_file());
        assert!(built[0].archives[0].to_string_lossy().contains("release"));
    }

    #[test]
    fn a_transitive_dependency_is_built_and_listed_after_its_user() {
        if !have_cc() {
            return;
        }
        let fx = fixture("transitive");
        let low = fx.publish(
            "low",
            &[
                ("cforge.toml", &cforge_toml("low", "lib", "")),
                ("src/l.c", "int low(void){return 1;}\n"),
                ("include/l.h", "int low(void);\n"),
            ],
        );
        let mid_toml = cforge_toml(
            "mid",
            "lib",
            &format!(
                "[dependencies]\nlow = {{ url = \"{}\", sha256 = \"{}\" }}\n",
                match &low.source {
                    Source::Url { url, .. } => url.clone(),
                    _ => unreachable!(),
                },
                match &low.source {
                    Source::Url { sha256, .. } => sha256.clone(),
                    _ => unreachable!(),
                }
            ),
        );
        let mid = fx.publish(
            "mid",
            &[
                ("cforge.toml", &mid_toml),
                ("src/m.c", "#include <l.h>\nint mid(void){return low()+1;}\n"),
                ("include/m.h", "int mid(void);\n"),
            ],
        );
        let mut lock = Lock::empty();
        let built = build_all(&fx.cache, &fx.project(&[mid]), Profile::Debug, false, &mut lock).unwrap();
        let names: Vec<&str> = built.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["mid", "low"], "a library comes before the one it uses");
        assert!(lock.get("low").is_some(), "the lock learns about libraries of libraries");
    }

    #[test]
    fn a_dependency_cannot_send_the_build_to_an_internal_host() {
        let mut fx = fixture("ssrf");
        let low = fx.publish(
            "low",
            &[("cforge.toml", &cforge_toml("low", "lib", "")), ("src/l.c", "int low(void){return 1;}\n")],
        );
        let Source::Url { url, sha256 } = &low.source else { unreachable!() };
        let mid_toml =
            cforge_toml("mid", "lib", &format!("[dependencies]\nlow = {{ url = \"{url}\", sha256 = \"{sha256}\" }}\n"));
        let mid = fx.publish("mid", &[("cforge.toml", &mid_toml), ("src/m.c", "int mid(void){return 2;}\n")]);
        let hits_before = fx.server.hits();
        fx.cache.trust_all_hosts = false; // as in a real run
        let e = build_all(&fx.cache, &fx.project(&[mid]), Profile::Debug, false, &mut Lock::empty())
            .map(|_| ())
            .unwrap_err();
        assert!(e.contains("low") && e.contains("internal address"), "{e}");
        assert_eq!(
            fx.server.hits() - hits_before,
            1,
            "only the project's own dependency was fetched, never the one it named"
        );
    }

    #[test]
    fn a_system_dependency_is_found_and_recorded_in_the_lock() {
        let fx = fixture("system");
        let m_dep = Dependency { name: "m".into(), source: Source::System, build: None };
        let mut lock = Lock::empty();
        let built = build_all(&fx.cache, &fx.project(&[m_dep]), Profile::Debug, false, &mut lock).unwrap();
        assert_eq!(built[0].libs, ["m"]);
        assert!(built[0].archives.is_empty());
        let l = lock.get("m").unwrap();
        assert_eq!((l.source.as_str(), l.resolved.as_str(), l.hash.as_str()), ("system", "system", "system"));
        let missing = Dependency { name: "nosuchlib".into(), source: Source::System, build: None };
        let e = build_all(&fx.cache, &fx.project(&[missing]), Profile::Debug, false, &mut Lock::empty())
            .map(|_| ())
            .unwrap_err();
        assert!(e.contains("nosuchlib") && e.contains("not found"), "{e}");
    }

    #[test]
    fn a_dependency_cycle_is_an_error_naming_the_loop() {
        let fx = fixture("cycle");
        // a needs b, b needs a: each tarball names the other by its final URL
        let (a_url, b_url) = (fx.server.url("/a.tgz"), fx.server.url("/b.tgz"));
        let zero = "0".repeat(64);
        // hashes are unknown until published, so publish b first with a placeholder, then a, then re-publish b
        let a_toml = |b_sha: &str| {
            cforge_toml("a", "lib", &format!("[dependencies]\nb = {{ url = \"{b_url}\", sha256 = \"{b_sha}\" }}\n"))
        };
        let b_for = |a_sha: &str| {
            cforge_toml("b", "lib", &format!("[dependencies]\na = {{ url = \"{a_url}\", sha256 = \"{a_sha}\" }}\n"))
        };
        // break the chicken-and-egg: build b against a guessed hash, then fix both by iterating once
        let b0 = tar_gz(&[("cforge.toml", b_for(&zero).as_bytes()), ("src/b.c", b"int b;\n")]);
        let a0 = tar_gz(&[("cforge.toml", a_toml(&crate::sha256::hex(&b0)).as_bytes()), ("src/a.c", b"int a;\n")]);
        fx.server.route("/a.tgz", Reply::Body(a0.clone()));
        fx.server.route("/b.tgz", Reply::Body(b0.clone()));
        let a = Dependency {
            name: "a".into(),
            source: Source::Url { url: a_url, sha256: crate::sha256::hex(&a0) },
            build: None,
        };
        // b depends on a with the wrong hash, so the walk reaches the cycle check before any hash check on `a`
        let e =
            build_all(&fx.cache, &fx.project(&[a]), Profile::Debug, false, &mut Lock::empty()).map(|_| ()).unwrap_err();
        assert!(e.contains("cycle") && e.contains("a -> b -> a"), "{e}");
    }

    #[test]
    fn the_same_name_from_two_sources_and_a_dependency_named_like_the_project_are_errors() {
        let fx = fixture("conflict");
        let x1 = fx.publish("x", &[("include/x.h", "\n")]);
        let mut x2 = x1.clone();
        x2.source = Source::Url { url: "https://other.test/x.tgz".into(), sha256: "1".repeat(64) };
        let mut walk_lock = Lock::empty();
        let mut m = fx.project(std::slice::from_ref(&x1));
        m.add_dependency(true, &x2);
        // the manifest loader refuses a repeated name; build_all must too when handed one directly
        let e = build_all(&fx.cache, &m, Profile::Debug, true, &mut walk_lock).map(|_| ()).unwrap_err();
        assert!(e.contains("two different sources") && e.contains("\"x\""), "{e}");
        let me = fx.publish("demo", &[("include/d.h", "\n")]);
        let e = build_all(&fx.cache, &fx.project(&[me]), Profile::Debug, false, &mut Lock::empty())
            .map(|_| ())
            .unwrap_err();
        assert!(e.contains("same name as the project"), "{e}");
    }
}
