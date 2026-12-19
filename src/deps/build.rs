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
    /// Only dev-dependencies need it: just test programs get it.
    pub dev: bool,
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

/// A `[dependencies.<name>.build]` table to paste, worked out from what the
/// library holds: one `folder/*.ext` pattern per folder with sources in it
/// (cforge patterns have no `**`), and the folder its headers live in. Only
/// plain names are used, so nothing odd in a file name reaches the table.
fn suggest_table(name: &str, dir: &Path, sources: &[PathBuf]) -> String {
    let plain = |s: &str| s.chars().all(|c| c.is_ascii_alphanumeric() || "._-/+".contains(c));
    let mut patterns: Vec<String> = Vec::new();
    for f in sources.iter().filter(|f| plan::source_lang(f).is_some()) {
        let rel = f.strip_prefix(dir).unwrap_or(f).to_string_lossy().replace('\\', "/");
        let (folder, file) = rel.rsplit_once('/').unwrap_or(("", &rel));
        let ext = file.rsplit_once('.').map_or("", |(_, e)| e);
        let pattern = if folder.is_empty() { format!("*.{ext}") } else { format!("{folder}/*.{ext}") };
        if plain(folder) && plain(ext) && !patterns.contains(&pattern) {
            patterns.push(pattern);
        }
    }
    patterns.sort();
    let include = if dir.join("include").is_dir() {
        "include"
    } else if ["src", "source", "lib"].iter().any(|d| dir.join(d).is_dir()) && {
        let mut all = Vec::new();
        crate::build::walk_files(&dir.join("src"), &|_| true, &mut Default::default(), &mut all);
        all.iter().any(|f| f.extension().is_some_and(|e| e == "h" || e == "hpp"))
    } {
        "src"
    } else {
        "."
    };
    let list = patterns.iter().map(|p| format!("{p:?}")).collect::<Vec<_>>().join(", ");
    format!("[dependencies.{name}.build]\nsources = [{list}]\ninclude = [{include:?}]")
}

/// The `-D` values of a recipe for this host: `defines` and `public_defines`
/// (`own` = for compiling the library, which takes both kinds; consumers get
/// only the public ones), plus the Windows-only lists when building on Windows.
fn effective_defines(b: &manifest::BuildSpec, own: bool) -> Vec<String> {
    let mut v = Vec::new();
    if own {
        v.extend(b.defines.iter().cloned());
    }
    v.extend(b.public_defines.iter().cloned());
    if cfg!(windows) {
        if own {
            v.extend(b.defines_windows.iter().cloned());
        }
        v.extend(b.public_defines_windows.iter().cloned());
    }
    v
}

/// The text of `path` as the archive shipped it, saving a copy the first time.
fn pristine(path: &Path) -> std::io::Result<String> {
    let mut orig = path.as_os_str().to_owned();
    orig.push(".cforge-orig");
    let orig = PathBuf::from(orig);
    if !orig.exists() {
        std::fs::copy(path, &orig)?;
    }
    std::fs::read_to_string(&orig)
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
    // Generated headers a library ships in template form. The source folder is shared by
    // hash, so the result is the same every time; an existing target is left alone.
    for (from, to) in &spec.copy {
        let (src, dst) = (dir.join(from), dir.join(to));
        if !dst.exists() {
            if !src.is_file() {
                return Err(format!("dependency {name:?}: build.copy source {from:?} is not a file in the library"));
            }
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("dependency {name:?}: {}: {e}", parent.display()))?;
            }
            std::fs::copy(&src, &dst).map_err(|e| format!("dependency {name:?}: copying {from:?} to {to:?}: {e}"))?;
        }
    }
    // Text replacements for a release that does not compile with current compilers. The
    // untouched file is kept as `<file>.cforge-orig` and the patches are always applied to it,
    // so a changed recipe (the source folder is shared by hash) never patches patched text.
    // Each find must be in the file exactly once. The patches are part of the build key.
    let mut generated = Vec::new();
    let mut patched: Vec<(&str, String)> = Vec::new();
    for (file, find, replace) in &spec.patch {
        let i = match patched.iter().position(|(f, _)| f == file) {
            Some(i) => i,
            None => {
                patched.push((file, pristine(&dir.join(file)).map_err(|e| {
                    format!("dependency {name:?}: build.patch file {file:?} is not a readable text file in the library: {e}")
                })?));
                patched.len() - 1
            }
        };
        let text = &mut patched[i].1;
        match text.matches(find.as_str()).count() {
            1 => *text = text.replacen(find.as_str(), replace, 1),
            0 => {
                return Err(format!(
                    "dependency {name:?}: build.patch text not found in {file:?} (a different release?)"
                ))
            }
            n => {
                return Err(format!(
                    "dependency {name:?}: build.patch text found {n} times in {file:?}, it must be unique"
                ))
            }
        }
        generated.push((format!("{file} (patch)"), format!("{find}\n=>\n{replace}")));
    }
    for (file, text) in patched {
        let path = dir.join(file);
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
            std::fs::write(&path, text).map_err(|e| format!("dependency {name:?}: patching {file:?}: {e}"))?;
        }
    }
    // Headers filled in from the library's own templates with the recipe's values. Always
    // rewritten (only when the text differs, so a rebuild is not forced), since two recipes
    // can use the same source folder; the text is part of the build key.
    let mut vars: HashMap<String, String> = spec.config.iter().cloned().collect();
    if cfg!(windows) {
        vars.extend(spec.config_windows.iter().cloned());
    }
    for (from, to) in &spec.generate {
        let (src, dst) = (dir.join(from), dir.join(to));
        let template = std::fs::read_to_string(&src).map_err(|e| {
            format!(
                "dependency {name:?}: build.generate template {from:?} is not a readable text file in the library: {e}"
            )
        })?;
        let text = crate::deps::generate::render(&template, &vars);
        if std::fs::read_to_string(&dst).ok().as_deref() != Some(text.as_str()) {
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("dependency {name:?}: {}: {e}", parent.display()))?;
            }
            std::fs::write(&dst, &text).map_err(|e| format!("dependency {name:?}: writing {to:?}: {e}"))?;
        }
        generated.push((to.clone(), text));
    }
    let requires: Vec<Dependency> = spec
        .requires
        .iter()
        .map(|(n, req)| Dependency { name: n.clone(), source: Source::Index { req: req.clone() }, build: None })
        .collect();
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
        if d.build.is_none() {
            // Where a library keeps what it compiles; tests, examples and docs do not count.
            let mut all: Vec<PathBuf> = std::fs::read_dir(dir)
                .map(|r| r.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect())
                .unwrap_or_default();
            for sub in ["src", "source", "lib"] {
                crate::build::walk_files(&dir.join(sub), &|_| true, &mut Default::default(), &mut all);
            }
            all.sort();
            if let Some(f) = all.iter().find(|f| plan::source_lang(f).is_some()) {
                let shown = f.strip_prefix(dir).unwrap_or(f).display().to_string().replace('\\', "/");
                return Err(format!(
                    "dependency {name:?} has source files (such as {shown:?}) but no cforge.toml. Add this to your cforge.toml (check it against the library's own build files: it may need fewer files, or a different standard) and run again:\n\n{}",
                    suggest_table(name, dir, &all)
                ));
            }
        }
        if d.build.is_none() && include_dirs.is_empty() {
            return Err(format!(
                "dependency {name:?} has no cforge.toml and no headers folder; add a [dependencies.{name}.build] table with sources = [\"*.c\"] (and include = [...])"
            ));
        }
        let mut m = Manifest::new(name, Lang::C, Kind::HeaderOnly, None);
        m.paths.src = ".".into();
        m.link.libs = spec.link.clone();
        m.link.windows = spec.link_windows.clone();
        return Ok(Prepared {
            manifest: m,
            extras: Extras { library_only: true, generated, ..Extras::default() },
            own_deps: requires,
            include_dirs,
        });
    }
    let defines = effective_defines(&spec, true);
    let langs: Vec<Lang> = files.iter().filter_map(|f| plan::source_lang(f)).collect();
    let lang = langs[0];
    if langs.iter().any(|l| *l != lang) {
        return Err(format!("dependency {name:?} mixes C and C++ sources; a library has one language"));
    }
    let mut m = Manifest::new(name, lang, Kind::Lib, spec.std.as_deref());
    manifest::validate_standard(lang, &m.project.standard).map_err(|e| format!("dependency {name:?}: {e}"))?;
    m.paths.src = ".".into();
    m.link.libs = spec.link.clone();
    m.link.windows = spec.link_windows.clone();
    let own_includes: Vec<PathBuf> = spec.include.iter().map(PathBuf::from).collect();
    let extras =
        Extras { sources: Some(files), own_includes, library_only: true, defines, generated, ..Extras::default() };
    Ok(Prepared { manifest: m, extras, own_deps: requires, include_dirs })
}

/// A short name for one build of one dependency: same source, compiler, mode,
/// standard, flags and build inputs (which files, which headers) give the same folder, so projects share the result.
pub fn build_key(hash: &str, compiler_id: &str, mode: Profile, std: &str, cflags: &str, inputs: &str) -> String {
    crate::sha256::hex(format!("{hash}\0{compiler_id}\0{}\0{std}\0{cflags}\0{inputs}", mode.dir_name()).as_bytes())
        [..16]
        .to_string()
}

/// One builder at a time per folder: two cforge processes sharing a cache must
/// not write the same objects. The operating system's file lock is held while
/// building and released when the process ends, however it ends.
pub struct BuildLock(#[allow(dead_code)] std::fs::File); // held for its lock; released on drop

impl BuildLock {
    pub fn acquire(path: PathBuf) -> Result<BuildLock, String> {
        let f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        f.lock().map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(BuildLock(f))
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
    /// The project's `[toolchain]`, used for every library.
    toolchain: manifest::Toolchain,
    /// Each library's own dependencies, by name.
    needs: HashMap<String, Vec<String>>,
}

fn describe(s: &Source) -> String {
    match s {
        Source::Git { url, tag, rev } => format!("{url} @ {}", tag.as_deref().or(rev.as_deref()).unwrap_or("")),
        Source::Url { url, .. } => crate::deps::fetch::display_url(url),
        Source::Index { req } => format!("the index @ {req}"),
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
            // Two libraries asking the index for the same name agree when the version already chosen suits both.
            let agrees = match (prev, &d.source, self.lock.get(&d.name)) {
                (Source::Index { .. }, Source::Index { req }, Some(l)) => {
                    crate::deps::index::satisfies(req, &l.resolved)
                }
                _ => false,
            };
            if *prev != d.source && !agrees {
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

    /// Whether the library being built was named by the person running cforge.
    fn direct(&self) -> bool {
        (self.stack.len() == 1 && !self.cache.untrusted_root) || self.cache.trust_all_hosts
    }

    /// `roots` and everything they need, each once.
    fn closure(&self, roots: &[String]) -> Vec<Built> {
        let mut seen: Vec<String> = Vec::new();
        let mut todo: Vec<String> = roots.to_vec();
        while let Some(n) = todo.pop() {
            if !seen.contains(&n) {
                todo.extend(self.needs.get(&n).cloned().unwrap_or_default());
                seen.push(n);
            }
        }
        seen.iter().filter_map(|n| self.built.get(n).cloned()).collect()
    }

    fn build_one(&mut self, d: &Dependency) -> Result<Built, String> {
        let d = &crate::deps::index::concretize(self.cache, d, self.lock, false)?;
        if d.source == Source::System {
            resolve_one(self.cache, d, self.lock, false, self.direct())?; // records it in the lock
            return crate::deps::system::find(&d.name, &crate::deps::system::SearchPaths::standard());
        }
        let fetched = resolve_one(self.cache, d, self.lock, false, self.direct())?;
        let mut p = prepare(d, &fetched.dir)?;
        for t in &p.own_deps {
            self.visit(t)?;
        }
        let own: Vec<String> = p.own_deps.iter().map(|t| t.name.clone()).collect();
        p.extras.deps = self.closure(&own);
        self.needs.insert(d.name.clone(), own);
        let m = &mut p.manifest;
        // The project's own compiler pin applies to its libraries too.
        m.toolchain = self.toolchain.clone();
        let compiler = crate::engine::plan::compiler(m, &fetched.dir)
            .map_err(|e| format!("building dependency {:?}: {e}", d.name))?;
        let cflags =
            std::env::var(if m.project.language == Lang::C { "CFLAGS" } else { "CXXFLAGS" }).unwrap_or_default();
        let ident = crate::engine::state::tool_identity(crate::platform::command_parts(&compiler).0);
        let inputs = format!(
            "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
            crate::flags::get().target,
            p.extras.sources,
            p.extras.own_includes,
            p.extras.defines,
            p.extras.generated,
            p.extras.deps.iter().map(|b| (&b.include_dirs, &b.system_flags, &b.archives)).collect::<Vec<_>>()
        );
        let key = build_key(&fetched.locked.hash, &ident, self.mode, &m.project.standard, &cflags, &inputs);
        m.paths.build = format!("build-{key}");
        // cforge links libraries statically: a library that ships as shared is used as a static one.
        if m.project.kind == Kind::Shared {
            m.project.kind = Kind::Lib;
        }
        if m.project.kind == Kind::Bin {
            return Err(format!("dependency {:?} is a program (kind = \"bin\"), not a library", d.name));
        }
        if m.project.kind != Kind::HeaderOnly {
            let _guard = BuildLock::acquire(fetched.dir.join(format!("{}.lock", m.paths.build)))?;
            let opts =
                plan::Options { mode: self.mode, standard: None, tests: false, benches: false, compile_only: false };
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
            // What the library's headers need to agree with how it was built.
            system_flags: d.build.iter().flat_map(|b| effective_defines(b, false)).map(|x| format!("-D{x}")).collect(),
            dev: false,
        })
    }
}

/// What an editor or linter needs to see of the libraries without building
/// them: their include folders (and flags of system libraries), from what the
/// lock says and the cache already holds. Names not in the cache come back
/// separately.
pub fn cached_headers(cache: &Cache, m: &Manifest, lock: &Lock) -> (Vec<Built>, Vec<String>) {
    fn walk(
        cache: &Cache,
        lock: &Lock,
        d: &Dependency,
        dev: bool,
        depth: usize,
        out: &mut Vec<Built>,
        missing: &mut Vec<String>,
    ) {
        if depth > MAX_DEPTH || out.iter().any(|b| b.name == d.name) || missing.contains(&d.name) {
            return;
        }
        if d.source == Source::System {
            match crate::deps::system::find(&d.name, &crate::deps::system::SearchPaths::standard()) {
                Ok(b) => out.push(Built { dev, ..b }),
                Err(_) => missing.push(d.name.clone()),
            }
            return;
        }
        let dir = lock.get(&d.name).map(|l| cache.sources().join(&l.hash)).filter(|p| p.join(".complete").is_file());
        let Some(Ok(p)) = dir.as_ref().map(|dir| prepare(d, dir)) else {
            missing.push(d.name.clone());
            return;
        };
        out.push(Built { name: d.name.clone(), include_dirs: p.include_dirs, dev, ..Built::default() });
        for t in &p.own_deps {
            walk(cache, lock, t, dev, depth + 1, out, missing);
        }
    }
    let (mut out, mut missing) = (Vec::new(), Vec::new());
    for (list, dev) in [(m.dependencies(), false), (m.dev_dependencies(), true)] {
        for d in list.unwrap_or_default() {
            walk(cache, lock, &d, dev, 0, &mut out, &mut missing);
        }
    }
    (out, missing)
}

/// Builds a downloaded program (`m`, whose sources are in `dir`) in release
/// mode against its already built libraries, in a folder keyed by the archive
/// hash, the compiler and the libraries. Returns the plan that was built.
pub fn build_program(
    dir: &Path,
    archive_hash: &str,
    m: &mut Manifest,
    built: Vec<Built>,
) -> Result<plan::Plan, String> {
    let compiler = crate::engine::plan::compiler(m, dir)?;
    let var = if m.project.language == Lang::C { "CFLAGS" } else { "CXXFLAGS" };
    let cflags = std::env::var(var).unwrap_or_default();
    let ident = crate::engine::state::tool_identity(crate::platform::command_parts(&compiler).0);
    let inputs = format!(
        "program|{:?}|{:?}",
        crate::flags::get().target,
        built.iter().map(|b| (&b.include_dirs, &b.system_flags, &b.archives)).collect::<Vec<_>>()
    );
    let key = build_key(archive_hash, &ident, Profile::Release, &m.project.standard, &cflags, &inputs);
    m.paths.build = format!("build-{key}");
    let _guard = BuildLock::acquire(dir.join(format!("{}.lock", m.paths.build)))?;
    let opts =
        plan::Options { mode: Profile::Release, standard: None, tests: false, benches: false, compile_only: false };
    let extras = Extras { deps: built, ..Extras::default() };
    crate::engine::exec::build_manifest(dir, m, &opts, None, &extras).map(|(p, _)| p)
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
        toolchain: m.toolchain.clone(),
        needs: HashMap::new(),
    };
    for d in &deps {
        walk.visit(d)?;
    }
    // Libraries only dev-dependencies reach are for test programs alone.
    let main: Vec<String> = m.dependencies()?.into_iter().map(|d| d.name).collect();
    let reached: Vec<String> = walk.closure(&main).into_iter().map(|b| b.name).collect();
    let Walk { post, mut built, .. } = walk;
    Ok(post
        .iter()
        .rev()
        .filter_map(|n| built.remove(n))
        .map(|mut b| {
            b.dev = !reached.contains(&b.name);
            b
        })
        .collect())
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
            ..Default::default()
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
    fn a_recipe_that_requires_index_libraries_builds_against_them_and_defines_reach_the_library() {
        let dir = tree("req", &[("src/l.c", "int l;\n"), ("src/l.h", "\n")]);
        let mut d = dep("lg", spec(&["src/*.c"], &["src"]));
        let b = d.build.as_mut().unwrap();
        b.requires = vec![("fmt".into(), "^11".into())];
        b.public_defines = vec!["LG_EXTERNAL".into()];
        b.link = vec!["m".into()];
        b.link_windows = vec!["ws2_32".into()];
        let p = prepare(&d, &dir).unwrap();
        assert_eq!(
            (p.manifest.link.libs.clone(), p.manifest.link.windows.clone()),
            (vec!["m".to_string()], vec!["ws2_32".to_string()])
        );
        assert_eq!(p.own_deps.len(), 1);
        assert_eq!(p.own_deps[0].name, "fmt");
        assert_eq!(p.own_deps[0].source, Source::Index { req: "^11".into() });
        assert_eq!(p.extras.defines, ["LG_EXTERNAL"], "the library is built with its public defines too");
    }

    #[test]
    fn build_generate_fills_a_template_from_config_and_the_text_is_in_the_build_inputs() {
        let dir = tree("gen", &[("c.h.in", "#undef HAVE_Z\n#undef NOPE\n#define V \"@V@\"\n"), ("x.c", "int x;\n")]);
        let mut d = dep("gn", spec(&["*.c"], &["."]));
        {
            let b = d.build.as_mut().unwrap();
            b.generate = vec![("c.h.in".into(), "sub/c.h".into())];
            b.config = vec![("HAVE_Z".into(), "1".into()), ("V".into(), "2.0".into())];
        }
        let p = prepare(&d, &dir).unwrap();
        let want = "#define HAVE_Z 1\n#undef NOPE\n#define V \"2.0\"\n";
        assert_eq!(std::fs::read_to_string(dir.join("sub/c.h")).unwrap(), want);
        assert_eq!(p.extras.generated, [("sub/c.h".to_string(), want.to_string())]);
        // a changed recipe rewrites the file; a missing template is an error
        d.build.as_mut().unwrap().config = vec![("V".into(), "3".into())];
        prepare(&d, &dir).unwrap();
        assert!(std::fs::read_to_string(dir.join("sub/c.h")).unwrap().contains("#undef HAVE_Z"));
        d.build.as_mut().unwrap().generate = vec![("nope.in".into(), "y.h".into())];
        assert!(prepare(&d, &dir).err().is_some_and(|e| e.contains("template")));
    }

    #[test]
    fn build_patch_replaces_once_is_repeatable_and_errors_when_the_text_is_missing_or_ambiguous() {
        let dir =
            tree("patch", &[("a.h", "int f();\n#include <s>\nint g();\n"), ("x.c", "int x;\n"), ("dup.h", "q q\n")]);
        let mut d = dep("pt", spec(&["*.c"], &["."]));
        let set = |d: &mut Dependency, f: &str, a: &str, r: &str| {
            d.build.as_mut().unwrap().patch = vec![(f.into(), a.into(), r.into())];
        };
        // the replacement contains the original text, as when adding a line after it
        set(&mut d, "a.h", "#include <s>", "#include <s>\n#include <c>");
        let p = prepare(&d, &dir).unwrap();
        let want = "int f();\n#include <s>\n#include <c>\nint g();\n";
        assert_eq!(std::fs::read_to_string(dir.join("a.h")).unwrap(), want);
        assert_eq!(p.extras.generated.len(), 1, "the patch is part of the build key");
        prepare(&d, &dir).unwrap(); // a second prepare (same shared folder) does not patch twice
        assert_eq!(std::fs::read_to_string(dir.join("a.h")).unwrap(), want);
        // a changed patch is applied to the shipped text, not to the already patched one
        set(&mut d, "a.h", "#include <s>", "#include <s>\n#include <d>");
        prepare(&d, &dir).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.h")).unwrap(), want.replace("<c>", "<d>"));
        set(&mut d, "a.h", "not there", "y");
        assert!(prepare(&d, &dir).err().is_some_and(|e| e.contains("not found")));
        set(&mut d, "dup.h", "q", "r");
        assert!(prepare(&d, &dir).err().is_some_and(|e| e.contains("2 times")));
        set(&mut d, "nope.h", "q", "r");
        assert!(prepare(&d, &dir).err().is_some_and(|e| e.contains("not a readable")));
    }

    #[test]
    fn windows_only_defines_apply_only_on_windows_and_consumers_get_only_public_ones() {
        let b = manifest::BuildSpec {
            defines: vec!["D".into()],
            public_defines: vec!["P".into()],
            defines_windows: vec!["DW".into()],
            public_defines_windows: vec!["PW".into()],
            ..Default::default()
        };
        let (own, user) = (effective_defines(&b, true), effective_defines(&b, false));
        if cfg!(windows) {
            assert_eq!((own.join(" "), user.join(" ")), ("D P DW PW".to_string(), "P PW".to_string()));
        } else {
            assert_eq!((own.join(" "), user.join(" ")), ("D P".to_string(), "P".to_string()));
        }
    }

    #[test]
    fn build_copy_puts_a_shipped_template_in_place_and_a_missing_source_is_an_error() {
        let dir = tree("copy", &[("cfg/x.h.prebuilt", "#define X 1\n"), ("x.c", "int x;\n")]);
        let mut d = dep("cp", spec(&["*.c"], &["."]));
        d.build.as_mut().unwrap().copy = vec![("cfg/x.h.prebuilt".into(), "x.h".into())];
        prepare(&d, &dir).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("x.h")).unwrap(), "#define X 1\n");
        d.build.as_mut().unwrap().copy = vec![("nope.in".into(), "y.h".into())];
        assert!(prepare(&d, &dir).err().is_some_and(|e| e.contains("not a file")));
    }

    #[test]
    fn a_library_with_only_headers_is_header_only() {
        let dir = tree("hdr", &[("include/h.h", "#define H 1\n")]);
        let p = prepare(&dep("hdr", None), &dir).unwrap();
        assert_eq!(p.manifest.project.kind, Kind::HeaderOnly);
        assert_eq!(p.include_dirs, vec![dir.join("include")]);
    }

    #[test]
    fn headers_plus_sources_without_a_build_table_is_not_silently_header_only() {
        let dir = tree("fmtlike", &[("include/f.h", "int f(void);\n"), ("src/f.cc", "int f(void){return 1;}\n")]);
        let e = prepare(&dep("fmt", None), &dir).map(|_| ()).unwrap_err();
        assert!(e.contains("fmt") && e.contains("[dependencies.fmt.build]") && e.contains("src/f.cc"), "{e}");
        #[cfg(unix)] // Windows cannot create a file name with a control character
        {
            let odd = tree("oddname", &[("include/f.h", "\n"), ("src/a\u{1b}[31mb.c", "int x;\n")]);
            let e = prepare(&dep("odd", None), &odd).map(|_| ()).unwrap_err();
            assert!(!e.contains('\u{1b}'), "no raw escape characters: {e:?}");
        }
        let ok = prepare(&dep("fmt", spec(&["src/*.cc"], &["include"])), &dir);
        assert!(ok.is_ok(), "a build table makes it buildable");
    }

    #[test]
    fn the_error_for_a_library_without_a_manifest_includes_a_table_to_paste() {
        let dir = tree(
            "suggest",
            &[
                ("include/z.h", "int z(void);\n"),
                ("src/z.c", "int z(void){return 1;}\n"),
                ("src/util/u.c", "int u(void){return 2;}\n"),
                ("src/odd name.c", "int o(void){return 3;}\n"),
            ],
        );
        let e = prepare(&dep("zed", None), &dir).map(|_| ()).unwrap_err();
        assert!(e.contains("[dependencies.zed.build]"), "{e}");
        assert!(e.contains("sources = [\"src/*.c\", \"src/util/*.c\"]"), "{e}");
        assert!(e.contains("include = [\"include\"]"), "{e}");
        // The table it prints is accepted as written.
        assert!(prepare(&dep("zed", spec(&["src/*.c", "src/util/*.c"], &["include"])), &dir).is_ok());
    }

    #[test]
    fn a_leftover_lock_file_does_not_block_and_a_held_one_does() {
        let dir = temp("flock");
        let path = dir.join("x.lock");
        std::fs::write(&path, "99999").unwrap(); // left by a killed run
        let first = BuildLock::acquire(path.clone()).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let p2 = path.clone();
        let t = std::thread::spawn(move || {
            let _second = BuildLock::acquire(p2).unwrap();
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "waits while held");
        drop(first);
        rx.recv_timeout(std::time::Duration::from_secs(5)).expect("proceeds once released");
        t.join().unwrap();
    }

    #[test]
    fn the_build_key_depends_on_which_files_are_built() {
        let a = build_key("h", "cc:1", Profile::Debug, "c17", "", "sources=*.c");
        assert_ne!(a, build_key("h", "cc:1", Profile::Debug, "c17", "", "sources=src/*.c"));
    }

    #[test]
    fn a_library_is_built_with_the_projects_compiler_pin() {
        if !have_cc() {
            return;
        }
        let fx = fixture("pin");
        let d = fx.publish("zl", &[("zl.c", "int zl(void){return 1;}\n")]);
        let d = Dependency { build: Some(BuildSpec { sources: vec!["*.c".into()], ..Default::default() }), ..d };
        let mut m = fx.project(&[d]);
        m.toolchain.c = Some("no-such-compiler-xyz".into());
        let e = build_all(&fx.cache, &m, Profile::Debug, false, &mut Lock::empty()).map(|_| ()).unwrap_err();
        assert!(e.contains("no-such-compiler-xyz") || e.contains("zl"), "{e}");
    }

    #[test]
    fn headers_of_libraries_deeper_than_one_level_reach_the_library_that_needs_them() {
        if !have_cc() {
            return;
        }
        let fx = fixture("deep");
        let lib = |name: &str, extra: &str, body: &str, header: &str| {
            fx.publish(
                name,
                &[
                    ("cforge.toml", &cforge_toml(name, "lib", extra)),
                    ("src/x.c", body),
                    (&format!("include/{name}.h"), header),
                ],
            )
        };
        let pin = |d: &Dependency| match &d.source {
            Source::Url { url, sha256 } => format!("{} = {{ url = \"{url}\", sha256 = \"{sha256}\" }}\n", d.name),
            _ => unreachable!(),
        };
        let lowest = fx.publish(
            "lowest",
            &[
                ("cforge.toml", &cforge_toml("lowest", "lib", "")),
                ("src/l.c", "int lowest(void){return 1;}\n"),
                ("include/lowest.h", "int lowest(void);\n"),
            ],
        );
        let low = lib(
            "low",
            &format!("[dependencies]\n{}", pin(&lowest)),
            "#include <lowest.h>\nint low(void){return lowest();}\n",
            "#include <lowest.h>\nint low(void);\n",
        );
        let mid = lib(
            "mid",
            &format!("[dependencies]\n{}", pin(&low)),
            "#include <low.h>\nint mid(void){return low();}\n",
            "int mid(void);\n",
        );
        let built = build_all(&fx.cache, &fx.project(&[mid]), Profile::Debug, false, &mut Lock::empty());
        assert!(built.is_ok(), "{:?}", built.err());
    }

    #[test]
    fn a_header_only_library_that_ships_tests_and_examples_is_still_header_only() {
        let dir = tree(
            "hdrtests",
            &[("include/h.h", "#define H 1\n"), ("tests/t.cpp", "int main(){}\n"), ("docs/example.c", "int x;\n")],
        );
        assert_eq!(prepare(&dep("h", None), &dir).unwrap().manifest.project.kind, Kind::HeaderOnly);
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
        let base = build_key("h", "cc:1", Profile::Debug, "c17", "", "");
        assert_eq!(base, build_key("h", "cc:1", Profile::Debug, "c17", "", ""));
        for other in [
            build_key("h2", "cc:1", Profile::Debug, "c17", "", ""),
            build_key("h", "cc:2", Profile::Debug, "c17", "", ""),
            build_key("h", "cc:1", Profile::Release, "c17", "", ""),
            build_key("h", "cc:1", Profile::Debug, "c11", "", ""),
            build_key("h", "cc:1", Profile::Debug, "c17", "-DX", ""),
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
    }

    fn fixture(label: &str) -> Fx {
        let server = Server::start();
        let root = temp(label);
        Fx { cache: Cache::at(&root.join("cache")), server }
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
