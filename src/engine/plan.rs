//! Turns a manifest plus the source tree into the steps that build it.
//! All paths in a plan are relative to the project root; steps run with the
//! root as their working directory.
use crate::flags::Profile;
use crate::manifest::{Kind, Lang, Manifest};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Declaration order is execution order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StepKind {
    Compile,
    Archive,
    Link,
}

#[derive(Clone, Debug)]
pub struct Step {
    pub kind: StepKind,
    pub output: PathBuf,
    pub inputs: Vec<PathBuf>,
    pub argv: Vec<String>,
    pub depfile: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct Target {
    pub name: String,
    pub output: PathBuf,
    pub is_test: bool,
    pub is_bench: bool,
    pub is_bin: bool,
}

#[derive(Debug)]
pub struct Plan {
    pub steps: Vec<Step>,
    pub targets: Vec<Target>,
}

pub struct Options {
    pub mode: Profile,
    pub standard: Option<String>,
    pub tests: bool,
    /// Also plan the programs in `benches/` (built like tests, run by `cforge bench`).
    pub benches: bool,
    /// Plan only the compile steps: `cforge check` does not archive or link.
    pub compile_only: bool,
}

/// Program suffix for the system being built for: the target's when cross-compiling.
fn exe_suffix(target: Option<&str>) -> &'static str {
    match target {
        Some(t) if t.contains("windows") => ".exe",
        Some(_) => "",
        None => std::env::consts::EXE_SUFFIX,
    }
}

/// File name of a shared library for the system being built for.
fn shared_name(name: &str, target: Option<&str>) -> String {
    let windows = target.map_or(cfg!(windows), |t| t.contains("windows"));
    let mac = target.map_or(cfg!(target_os = "macos"), |t| t.contains("macos"));
    if windows {
        format!("{name}.dll")
    } else if mac {
        format!("lib{name}.dylib")
    } else {
        format!("lib{name}.so")
    }
}

/// The compiler command for a cross build: zig, told which system to build for.
pub fn cross_command(zig: &str, target: &str) -> String {
    format!("{zig} -target {target}")
}

pub fn source_lang(p: &Path) -> Option<Lang> {
    match p.extension()?.to_str()? {
        "c" => Some(Lang::C),
        "cpp" | "cc" | "cxx" => Some(Lang::Cpp),
        _ => None,
    }
}

/// The compiler for the project's language: the manifest pin if any, else
/// the platform choice. `cl` is refused because its flags differ from GCC's.
pub fn compiler(m: &Manifest, root: &Path) -> Result<String, String> {
    if let Some(target) = crate::flags::get().target {
        // Only the managed zig can build for another system. The project's own
        // pick if it has one, else the shared default.
        let (version, scope) = match &m.toolchain.managed {
            Some(spec) => (crate::zig::parse_spec(spec)?, crate::zig::scope_of(&m.toolchain)),
            None => (crate::zig::DEFAULT_VERSION.to_string(), crate::zig::Scope::Shared),
        };
        let zig = crate::zig::compiler_command(m.project.language, &version, scope)?;
        return Ok(cross_command(&zig, &target));
    }
    if let Some(spec) = &m.toolchain.managed {
        // The version was checked when the manifest was loaded.
        let version = crate::zig::parse_spec(spec)?;
        return crate::zig::compiler_command(m.project.language, &version, crate::zig::scope_of(&m.toolchain));
    }
    let (pin, default): (&Option<String>, fn() -> String) = match m.project.language {
        Lang::C => (&m.toolchain.c, crate::platform::c_compiler),
        Lang::Cpp => (&m.toolchain.cxx, crate::platform::cxx_compiler),
    };
    if let Some(p) = pin {
        if !crate::toolchain::is_safe_pin(p, root) {
            return Err(format!(
                "[toolchain] pins '{p}', which isn't allowed: it has arguments, is a relative path, or is inside this project; use a compiler name or a path outside the project"
            ));
        }
    }
    let c = match pin {
        Some(p) => crate::toolchain::resolve_binary(m.project.language.as_str(), p),
        None => default(),
    };
    let stem = Path::new(&c).file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
    if stem == "cl" {
        return Err("MSVC (cl) is not supported yet; use gcc or clang".to_string());
    }
    Ok(c)
}

fn check_lang(rel: &Path, lang: Lang) -> Result<(), String> {
    if source_lang(rel) == Some(lang) {
        return Ok(());
    }
    Err(format!(
        "{} is a {} file but this project's language is {}; a project has one language",
        rel.display(),
        if lang == Lang::C { "C++" } else { "C" },
        lang.as_str()
    ))
}

/// Source files under `dir` (relative to `root`), skipping the folder `skip`.
/// A source file in the other language is an error: a project has one.
fn sources(root: &Path, dir: &Path, skip: Option<&Path>, lang: Lang) -> Result<Vec<PathBuf>, String> {
    let skip_abs = skip.map(|s| root.join(s));
    let enter = |p: &Path| skip_abs.as_deref() != Some(p);
    let mut all = Vec::new();
    crate::build::walk_files(&root.join(dir), &enter, &mut HashSet::new(), &mut all);
    let mut out = Vec::new();
    for f in all {
        let rel = f.strip_prefix(root).unwrap_or(&f).to_path_buf();
        if source_lang(&rel).is_some() {
            if rel.to_string_lossy().chars().any(char::is_control) {
                return Err(format!("{:?} has a control character in its name; rename it", rel));
            }
            check_lang(&rel, lang)?;
            out.push(rel);
        }
    }
    Ok(out)
}

struct Ctx {
    compiler: String,
    std: String,
    mode: Profile,
    mode_dir: PathBuf,
    include: PathBuf,
    extra: Vec<String>,
    /// `-I` / `-isystem` flags for compile steps only.
    inc: Vec<String>,
    /// Dependency archives and their link flags, added to every link step.
    dep_archives: Vec<PathBuf>,
    dep_flags: Vec<String>,
    /// The same for dev-dependencies, which only test programs get.
    dev_inc: Vec<String>,
    dev_archives: Vec<PathBuf>,
    dev_flags: Vec<String>,
    libs: Vec<String>,
    steps: Vec<Step>,
    seen: HashSet<PathBuf>,
}

impl Ctx {
    /// The object file for `src`, adding its compile step the first time.
    fn object(&mut self, src: &Path) -> PathBuf {
        self.object_as(src, false)
    }

    fn object_as(&mut self, src: &Path, test: bool) -> PathBuf {
        let mut obj = self.mode_dir.join("obj").join(src).into_os_string();
        obj.push(".o");
        let obj = PathBuf::from(obj);
        if self.seen.insert(obj.clone()) {
            let dev: &[String] = if test { &self.dev_inc } else { &[] };
            let flags: Vec<String> = self.inc.iter().chain(dev).chain(&self.extra).cloned().collect();
            let argv = compile_argv(&self.compiler, &self.std, self.mode, src, &obj, &self.include, &flags);
            let mut dep = obj.clone().into_os_string();
            dep.push(".d");
            self.steps.push(Step {
                kind: StepKind::Compile,
                output: obj.clone(),
                inputs: vec![src.to_path_buf()],
                argv,
                depfile: Some(PathBuf::from(dep)),
            });
        }
        obj
    }

    fn link(&mut self, output: &Path, inputs: Vec<PathBuf>) {
        self.link_as(output, inputs, false)
    }

    fn link_as(&mut self, output: &Path, inputs: Vec<PathBuf>, test: bool) {
        self.link_step(output, inputs, test, false)
    }

    fn link_step(&mut self, output: &Path, inputs: Vec<PathBuf>, test: bool, shared: bool) {
        // CFLAGS/CXXFLAGS go to the link too: -fsanitize, -pthread, -m32 need it.
        let mut argv = compiler_argv(&self.compiler);
        if shared {
            argv.push("-shared".into());
            // A dylib otherwise remembers the path it was built at, and programs fail to load it elsewhere.
            if let Some(file) = output.file_name().map(|f| f.to_string_lossy()).filter(|f| f.ends_with(".dylib")) {
                argv.push(format!("-Wl,-install_name,@rpath/{file}"));
            }
        }
        argv.extend(self.extra.iter().cloned());
        argv.extend(inputs.iter().map(|i| i.to_string_lossy().into_owned()));
        argv.push("-o".into());
        argv.push(output.to_string_lossy().into_owned());
        let mut inputs = inputs;
        let dev: &[PathBuf] = if test { &self.dev_archives } else { &[] };
        for a in dev.iter().chain(&self.dep_archives) {
            argv.push(a.to_string_lossy().into_owned());
            inputs.push(a.clone());
        }
        let dev_flags: &[String] = if test { &self.dev_flags } else { &[] };
        argv.extend(dev_flags.iter().chain(&self.dep_flags).cloned());
        argv.extend(self.libs.iter().map(|l| format!("-l{l}")));
        self.steps.push(Step { kind: StepKind::Link, output: output.to_path_buf(), inputs, argv, depfile: None });
    }

    fn archive(&mut self, output: &Path, inputs: Vec<PathBuf>) {
        // zig brings its own `ar`; everything else uses the system's.
        let (program, _) = crate::platform::command_parts(&self.compiler);
        let mut argv = if crate::zig::is_zig(program) {
            vec![program.to_string(), "ar".to_string()]
        } else {
            vec!["ar".to_string()]
        };
        argv.extend(["rcs".to_string(), output.to_string_lossy().into_owned()]);
        argv.extend(inputs.iter().map(|i| i.to_string_lossy().into_owned()));
        self.steps.push(Step { kind: StepKind::Archive, output: output.to_path_buf(), inputs, argv, depfile: None });
    }
}

/// What a dependency build or a project with dependencies adds to a plan.
#[derive(Clone, Debug, Default)]
pub struct Extras {
    /// An explicit source list (relative to the root) instead of scanning `src/`.
    pub sources: Option<Vec<PathBuf>>,
    /// Extra `-I` folders (a dependency's own include folders).
    pub own_includes: Vec<PathBuf>,
    /// Build only the library: no extra programs, no tests.
    pub library_only: bool,
    /// `-D` definitions for a library built from a recipe.
    pub defines: Vec<String>,
    /// Headers generated from templates, (path, text): part of the library's build key.
    pub generated: Vec<(String, String)>,
    /// Built dependencies: `-isystem` their headers, link their archives and libraries.
    pub deps: Vec<crate::deps::build::Built>,
}

pub fn plan(m: &Manifest, root: &Path, opts: &Options) -> Result<Plan, String> {
    plan_ext(m, root, opts, &Extras::default())
}

pub fn plan_ext(m: &Manifest, root: &Path, opts: &Options, extras: &Extras) -> Result<Plan, String> {
    let var = if m.project.language == Lang::C { "CFLAGS" } else { "CXXFLAGS" };
    plan_with(m, root, opts, split_flags(&std::env::var(var).unwrap_or_default()), extras)
}

fn inc_flags(own: &[PathBuf], deps: &[&crate::deps::build::Built]) -> Vec<String> {
    own.iter()
        .flat_map(|p| ["-I".to_string(), p.to_string_lossy().into_owned()])
        .chain(
            deps.iter()
                .flat_map(|d| d.include_dirs.iter())
                .flat_map(|p| ["-isystem".to_string(), p.to_string_lossy().into_owned()]),
        )
        .chain(deps.iter().flat_map(|d| d.system_flags.iter().cloned()))
        .collect()
}

fn link_flags(deps: &[&crate::deps::build::Built]) -> Vec<String> {
    deps.iter()
        .flat_map(|d| d.lib_dirs.iter().map(|p| format!("-L{}", p.display())))
        .chain(deps.iter().flat_map(|d| d.libs.iter().map(|l| format!("-l{l}"))))
        .collect()
}

fn plan_with(m: &Manifest, root: &Path, opts: &Options, extra: Vec<String>, extras: &Extras) -> Result<Plan, String> {
    let lang = m.project.language;
    let mut extra = extra;
    extra.extend(extras.defines.iter().chain(&m.build.defines).map(|d| format!("-D{d}")));
    let own_includes: Vec<PathBuf> =
        extras.own_includes.iter().cloned().chain(m.build.include.iter().map(PathBuf::from)).collect();
    let std = opts.standard.clone().unwrap_or_else(|| m.project.standard.clone());
    crate::manifest::validate_standard(lang, &std)?;
    let (dev_deps, main_deps): (Vec<&crate::deps::build::Built>, Vec<&crate::deps::build::Built>) =
        extras.deps.iter().partition(|d| d.dev);
    let target_flag = crate::flags::get().target;
    let target = target_flag.as_deref();
    let exe = exe_suffix(target);
    let mut cx = Ctx {
        compiler: compiler(m, root)?,
        std,
        mode: opts.mode,
        mode_dir: Path::new(&m.paths.build).join(opts.mode.dir_name()),
        include: PathBuf::from(&m.paths.include),
        extra,
        inc: inc_flags(&own_includes, &main_deps),
        dep_archives: main_deps.iter().flat_map(|d| d.archives.iter().cloned()).collect(),
        dep_flags: link_flags(&main_deps),
        dev_inc: inc_flags(&[], &dev_deps),
        dev_archives: dev_deps.iter().flat_map(|d| d.archives.iter().cloned()).collect(),
        dev_flags: link_flags(&dev_deps),
        libs: m
            .link
            .libs
            .iter()
            .chain(if target.map_or(cfg!(windows), |t| t.contains("windows")) {
                m.link.windows.iter()
            } else {
                [].iter()
            })
            .cloned()
            .collect(),
        steps: Vec::new(),
        seen: HashSet::new(),
    };
    let src = Path::new(&m.paths.src);
    let bin_dir = src.join("bin");
    let kind = m.project.kind;
    let name = &m.project.name;
    let mut targets = Vec::new();

    let main_srcs = match (&extras.sources, kind) {
        (_, Kind::HeaderOnly) => Vec::new(),
        (Some(list), _) => list.clone(),
        (None, _) => sources(root, src, Some(&bin_dir), lang)?,
    };
    if kind != Kind::HeaderOnly && main_srcs.is_empty() {
        return Err(format!("no source files found in {}/", m.paths.src));
    }
    // Code in a shared library must be position-independent (Windows DLLs always are).
    if kind == Kind::Shared && !target.map_or(cfg!(windows), |t| t.contains("windows")) {
        cx.extra.push("-fPIC".into());
    }
    let main_objs: Vec<PathBuf> = main_srcs.iter().map(|s| cx.object(s)).collect();
    let archive = cx.mode_dir.join(format!("lib{name}.a"));
    match kind {
        Kind::Bin => {
            let out = cx.mode_dir.join(format!("{name}{exe}"));
            cx.link(&out, main_objs.clone());
            targets.push(Target { name: name.clone(), output: out, is_test: false, is_bench: false, is_bin: true });
        }
        Kind::Lib => {
            cx.archive(&archive, main_objs.clone());
            targets.push(Target {
                name: name.clone(),
                output: archive.clone(),
                is_test: false,
                is_bench: false,
                is_bin: false,
            });
        }
        Kind::Shared => {
            let out = cx.mode_dir.join(shared_name(name, target));
            cx.link_step(&out, main_objs.clone(), false, true);
            targets.push(Target { name: name.clone(), output: out, is_test: false, is_bench: false, is_bin: false });
        }
        Kind::HeaderOnly => {}
    }

    // What a test (or an extra program) links besides its own objects.
    let shared: Vec<PathBuf> = match kind {
        Kind::Lib => vec![archive.clone()],
        // Tests link the library's own objects, so they run without a library path.
        Kind::Shared => main_objs.clone(),
        Kind::Bin => main_srcs
            .iter()
            .zip(&main_objs)
            .filter(|(s, _)| s.file_stem().and_then(|f| f.to_str()) != Some("main"))
            .map(|(_, o)| o.clone())
            .collect(),
        Kind::HeaderOnly => Vec::new(),
    };

    // ponytail: extra programs link only their own files (plus the library for
    // kind=lib); sharing the main program's objects needs a library target.
    let mut extra_programs: Vec<(String, Vec<PathBuf>)> = Vec::new();
    if !extras.library_only {
        for entry in sorted_entries(&root.join(&bin_dir)) {
            let rel = bin_dir.join(entry.file_name().unwrap_or_default());
            if entry.is_dir() {
                let files = sources(root, &rel, None, lang)?;
                if !files.is_empty() {
                    extra_programs.push((entry.file_name().unwrap().to_string_lossy().into_owned(), files));
                }
            } else if source_lang(&rel).is_some() {
                check_lang(&rel, lang)?;
                let stem = rel.file_stem().unwrap().to_string_lossy().into_owned();
                extra_programs.push((stem, vec![rel]));
            }
        }
    }
    for (pname, files) in extra_programs {
        let mut inputs: Vec<PathBuf> = files.iter().map(|f| cx.object(f)).collect();
        if kind == Kind::Lib {
            inputs.push(archive.clone());
        } else if kind == Kind::Shared {
            inputs.extend(main_objs.iter().cloned());
        }
        let out = cx.mode_dir.join(format!("{pname}{exe}"));
        cx.link(&out, inputs);
        targets.push(Target { name: pname, output: out, is_test: false, is_bench: false, is_bin: true });
    }

    // Tests and benchmarks: one program per folder, linked with the dev libraries.
    for (wanted, folder, is_test) in [(opts.tests, m.paths.tests.as_str(), true), (opts.benches, "benches", false)] {
        if !wanted || extras.library_only {
            continue;
        }
        for entry in sorted_entries(&root.join(folder)).into_iter().filter(|e| e.is_dir()) {
            let tname = entry.file_name().unwrap().to_string_lossy().into_owned();
            let files = sources(root, &Path::new(folder).join(&tname), None, lang)?;
            if files.is_empty() {
                continue;
            }
            let mut inputs: Vec<PathBuf> = files.iter().map(|f| cx.object_as(f, true)).collect();
            inputs.extend(shared.iter().cloned());
            let out = cx.mode_dir.join(folder).join(format!("{tname}{exe}"));
            cx.link_as(&out, inputs, true);
            targets.push(Target { name: tname, output: out, is_test, is_bench: !is_test, is_bin: true });
        }
    }
    if opts.compile_only {
        cx.steps.retain(|s| s.kind == StepKind::Compile);
    }
    Ok(Plan { steps: cx.steps, targets })
}

fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> =
        std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    v.sort();
    v
}

/// $CC may be a command line ("ccache cc"): program first, then its arguments.
fn compiler_argv(compiler: &str) -> Vec<String> {
    let (program, args) = crate::platform::command_parts(compiler);
    std::iter::once(program).chain(args).map(String::from).collect()
}

pub fn compile_argv(
    compiler: &str,
    std: &str,
    mode: Profile,
    src: &Path,
    obj: &Path,
    include: &Path,
    extra: &[String],
) -> Vec<String> {
    let mut a = compiler_argv(compiler);
    a.push(format!("-std={std}"));
    let mode_flags: &[&str] = match mode {
        Profile::Debug => &["-O0", "-g"],
        Profile::Release => &["-O2", "-DNDEBUG"],
        Profile::RelWithDebInfo => &["-O2", "-g", "-DNDEBUG"],
    };
    a.extend(mode_flags.iter().map(|s| s.to_string()));
    a.extend(["-Wall", "-Wextra", "-Wpedantic"].map(String::from));
    a.push("-I".into());
    a.push(include.to_string_lossy().into_owned());
    a.extend(extra.iter().cloned());
    a.extend(["-MMD".to_string(), "-MF".to_string(), format!("{}.d", obj.display())]);
    a.extend(["-c".to_string(), src.to_string_lossy().into_owned()]);
    a.push("-o".into());
    a.push(obj.to_string_lossy().into_owned());
    a
}

/// Splits a CFLAGS-style variable into words.
pub fn split_flags(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_shared_library_is_compiled_position_independent_and_linked_with_shared() {
        let root = tree("shared", &["src/a.c"]);
        let p = plan(&manifest(Lang::C, Kind::Shared), &root, &opts(Profile::Debug, false)).unwrap();
        let compile = p.steps.iter().find(|s| s.kind == StepKind::Compile).unwrap();
        let link = p.steps.iter().find(|s| s.kind == StepKind::Link).unwrap();
        assert!(compile.argv.contains(&"-fPIC".to_string()) || cfg!(windows));
        assert!(link.argv.contains(&"-shared".to_string()));
        assert_eq!(count(&p, StepKind::Archive), 0);
        assert!(!p.targets[0].is_bin);
        assert_eq!(p.targets[0].output.file_name().unwrap().to_string_lossy(), super::shared_name("demo", None));
    }

    #[test]
    fn shared_libraries_are_named_for_the_system_they_are_built_for() {
        assert_eq!(super::shared_name("m", Some("x86_64-linux-gnu")), "libm.so");
        assert_eq!(super::shared_name("m", Some("aarch64-macos")), "libm.dylib");
        assert_eq!(super::shared_name("m", Some("x86_64-windows-gnu")), "m.dll");
    }

    #[test]
    fn cross_builds_name_the_target_and_use_its_program_suffix() {
        assert_eq!(super::cross_command("\"/c/zig\" cc", "x86_64-linux-gnu"), "\"/c/zig\" cc -target x86_64-linux-gnu");
        let cmd = super::cross_command("\"/a b/zig\" c++", "aarch64-macos");
        let (program, args) = crate::platform::command_parts(&cmd);
        assert_eq!((program, args), ("/a b/zig", vec!["c++", "-target", "aarch64-macos"]));
        assert_eq!(super::exe_suffix(Some("x86_64-windows-gnu")), ".exe");
        assert_eq!(super::exe_suffix(Some("aarch64-macos")), "");
        assert_eq!(super::exe_suffix(None), std::env::consts::EXE_SUFFIX);
    }

    use super::*;
    use crate::manifest::Manifest;

    fn tree(label: &str, files: &[&str]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cforge_plan_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for f in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "int x;\n").unwrap();
        }
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn manifest(lang: Lang, kind: Kind) -> Manifest {
        let mut m = Manifest::new("demo", lang, kind, None);
        m.toolchain.c = Some("cc".into());
        m.toolchain.cxx = Some("c++".into());
        m
    }

    fn opts(mode: Profile, tests: bool) -> Options {
        Options { mode, standard: None, tests, benches: false, compile_only: false }
    }

    fn count(p: &Plan, k: StepKind) -> usize {
        p.steps.iter().filter(|s| s.kind == k).count()
    }

    #[test]
    fn project_build_table_adds_include_folders_and_defines() {
        let root = tree("buildtable", &["src/a.cpp"]);
        let mut m = manifest(Lang::Cpp, Kind::Bin);
        m.build.include = vec!["src".into(), "third".into()];
        m.build.defines = vec!["VER=\"2\"".into(), "FLAG".into()];
        let p = plan(&m, &root, &opts(Profile::Debug, false)).unwrap();
        let line = p.steps.iter().find(|s| s.kind == StepKind::Compile).unwrap().argv.join(" ");
        assert!(line.contains("-I src") && line.contains("-I third"), "{line}");
        assert!(line.contains("-DVER=\"2\"") && line.contains("-DFLAG"), "{line}");
    }

    #[test]
    fn compile_argv_debug_cpp() {
        let a = compile_argv(
            "g++",
            "c++17",
            Profile::Debug,
            Path::new("src/a.cpp"),
            Path::new("build/debug/obj/src/a.cpp.o"),
            Path::new("include"),
            &[],
        );
        let line = a.join(" ");
        assert!(a[0] == "g++", "{line}");
        for want in [
            "-std=c++17",
            "-O0",
            "-g",
            "-Wall",
            "-Wextra",
            "-Wpedantic",
            "-I include",
            "-MMD -MF build/debug/obj/src/a.cpp.o.d",
            "-c src/a.cpp",
            "-o build/debug/obj/src/a.cpp.o",
        ] {
            assert!(line.contains(want), "missing {want:?} in {line}");
        }
    }

    #[test]
    fn release_uses_o2_and_ndebug() {
        let a =
            compile_argv("gcc", "c17", Profile::Release, Path::new("a.c"), Path::new("a.o"), Path::new("include"), &[]);
        assert!(a.contains(&"-O2".to_string()) && a.contains(&"-DNDEBUG".to_string()));
        assert!(!a.contains(&"-g".to_string()));
    }

    #[test]
    fn extra_flags_are_appended_and_split() {
        assert_eq!(split_flags("-Werror  -DX=1"), vec!["-Werror", "-DX=1"]);
        let a = compile_argv(
            "gcc",
            "c17",
            Profile::Debug,
            Path::new("a.c"),
            Path::new("a.o"),
            Path::new("include"),
            &["-Werror".into()],
        );
        assert!(a.contains(&"-Werror".to_string()));
    }

    #[test]
    fn bin_project_plans_one_link_with_all_sources() {
        let root = tree("bin", &["src/main.c", "src/util/helper.c", "include/h.h"]);
        let p = plan(&manifest(Lang::C, Kind::Bin), &root, &opts(Profile::Debug, false)).unwrap();
        assert_eq!(count(&p, StepKind::Compile), 2);
        assert_eq!(count(&p, StepKind::Link), 1);
        let link = p.steps.iter().find(|s| s.kind == StepKind::Link).unwrap();
        assert_eq!(link.inputs.len(), 2);
        assert_eq!(p.targets.len(), 1);
        assert!(p.targets[0].is_bin && p.targets[0].name == "demo");
    }

    #[test]
    fn src_bin_entries_become_extra_executables() {
        let root = tree("extra", &["src/main.c", "src/bin/tool.c", "src/bin/big/a.c", "src/bin/big/b.c"]);
        let p = plan(&manifest(Lang::C, Kind::Bin), &root, &opts(Profile::Debug, false)).unwrap();
        let mut names: Vec<_> = p.targets.iter().map(|t| t.name.clone()).collect();
        names.sort();
        assert_eq!(names, vec!["big", "demo", "tool"]);
        let main_link = p
            .steps
            .iter()
            .find(|s| s.output.ends_with(&p.targets.iter().find(|t| t.name == "demo").unwrap().output))
            .unwrap();
        assert_eq!(main_link.inputs.len(), 1, "src/bin files must not join the main program");
    }

    #[test]
    fn lib_project_plans_archive_not_link() {
        let root = tree("lib", &["src/a.c", "src/b.c"]);
        let p = plan(&manifest(Lang::C, Kind::Lib), &root, &opts(Profile::Debug, false)).unwrap();
        assert_eq!(count(&p, StepKind::Archive), 1);
        assert_eq!(count(&p, StepKind::Link), 0);
        assert_eq!(p.steps.iter().find(|s| s.kind == StepKind::Archive).unwrap().argv[..2], ["ar", "rcs"]);
    }

    #[test]
    fn header_only_plans_no_compile_steps() {
        let root = tree("ho", &["include/h.h", "src/ignored.c"]);
        let p = plan(&manifest(Lang::C, Kind::HeaderOnly), &root, &opts(Profile::Debug, false)).unwrap();
        assert!(p.steps.is_empty());
    }

    #[test]
    fn tests_exclude_main_when_linking() {
        let root = tree("tests", &["src/main.c", "src/logic.c", "tests/logic_test/t.c"]);
        let p = plan(&manifest(Lang::C, Kind::Bin), &root, &opts(Profile::Debug, true)).unwrap();
        let t = p.targets.iter().find(|t| t.is_test).unwrap();
        assert_eq!(t.name, "logic_test");
        let link = p.steps.iter().find(|s| s.kind == StepKind::Link && s.output == t.output).unwrap();
        let ins: Vec<String> = link.inputs.iter().map(|i| i.to_string_lossy().into_owned()).collect();
        assert!(ins.iter().any(|i| i.contains("logic.c")) && !ins.iter().any(|i| i.contains("main.c")), "{ins:?}");
        // main.c is compiled once for the program, not duplicated for tests
        let outs: HashSet<_> = p.steps.iter().map(|s| s.output.clone()).collect();
        assert_eq!(outs.len(), p.steps.len(), "duplicate step outputs");
    }

    #[test]
    fn same_stem_different_extension_do_not_collide() {
        let root = tree("collide", &["src/a.cc", "src/a.cpp"]);
        let p = plan(&manifest(Lang::Cpp, Kind::Lib), &root, &opts(Profile::Debug, false)).unwrap();
        assert_eq!(count(&p, StepKind::Compile), 2);
        let outs: HashSet<_> = p.steps.iter().map(|s| s.output.clone()).collect();
        assert_eq!(outs.len(), p.steps.len());
    }

    #[test]
    fn wrong_extension_for_language_is_error() {
        let root = tree("wrong", &["src/main.cpp"]);
        let e = plan(&manifest(Lang::C, Kind::Bin), &root, &opts(Profile::Debug, false)).unwrap_err();
        assert!(e.contains("main.cpp"), "{e}");
    }

    #[test]
    fn paths_with_spaces_stay_single_argv_entries() {
        let root = tree("spaces", &["src/my file.c"]);
        let p = plan(&manifest(Lang::C, Kind::Bin), &root, &opts(Profile::Debug, false)).unwrap();
        let c = p.steps.iter().find(|s| s.kind == StepKind::Compile).unwrap();
        let want = Path::new("src").join("my file.c").to_string_lossy().into_owned();
        assert!(c.argv.contains(&want), "{:?}", c.argv);
    }

    #[test]
    fn cl_pin_is_a_clear_error() {
        let root = tree("cl", &["src/main.c"]);
        let mut m = manifest(Lang::C, Kind::Bin);
        m.toolchain.c = Some("cl.exe".into());
        let e = plan(&m, &root, &opts(Profile::Debug, false)).unwrap_err();
        assert!(e.contains("MSVC"), "{e}");
    }

    #[test]
    fn standard_override_wins() {
        let root = tree("std", &["src/main.cpp"]);
        let o = Options {
            mode: Profile::Debug,
            standard: Some("c++20".into()),
            tests: false,
            benches: false,
            compile_only: false,
        };
        let p = plan(&manifest(Lang::Cpp, Kind::Bin), &root, &o).unwrap();
        assert!(p.steps[0].argv.contains(&"-std=c++20".to_string()));
    }

    #[test]
    fn manifest_pin_with_arguments_or_inside_project_is_refused() {
        let root = tree("pin", &["src/main.c"]);
        for pin in ["gcc -E", "bin/evil", "./evil", root.join("evil").to_string_lossy().as_ref()] {
            let mut m = manifest(Lang::C, Kind::Bin);
            m.toolchain.c = Some(pin.to_string());
            let e = plan(&m, &root, &opts(Profile::Debug, false)).unwrap_err();
            assert!(e.contains("toolchain") && e.contains(pin), "{pin}: {e}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn source_names_with_control_characters_are_refused() {
        let root = tree("ctrl", &["src/main.c", "src/bad\tname.c"]);
        let e = plan(&manifest(Lang::C, Kind::Bin), &root, &opts(Profile::Debug, false)).unwrap_err();
        assert!(e.contains("control character"), "{e}");
    }

    #[test]
    fn header_only_builds_examples_under_src_bin() {
        let root = tree("hoex", &["include/h.h", "src/bin/demo_example/main.c"]);
        let p = plan(&manifest(Lang::C, Kind::HeaderOnly), &root, &opts(Profile::Debug, false)).unwrap();
        assert_eq!(count(&p, StepKind::Link), 1);
        assert!(p.targets.iter().any(|t| t.name == "demo_example" && t.is_bin));
    }

    #[test]
    fn compiler_setting_with_arguments_is_split_into_program_and_arguments() {
        let a = compile_argv(
            "ccache cc",
            "c17",
            Profile::Debug,
            Path::new("src/a.c"),
            Path::new("o.o"),
            Path::new("include"),
            &[],
        );
        assert_eq!(&a[..2], ["ccache", "cc"], "{a:?}");
    }

    #[test]
    fn cflags_and_link_libraries_reach_the_link_step() {
        let root = tree("linkflags", &["src/main.c"]);
        let mut m = manifest(Lang::C, Kind::Bin);
        m.link.libs = vec!["m".into()];
        m.link.windows = vec!["ws2_32".into()];
        let p =
            plan_with(&m, &root, &opts(Profile::Debug, false), vec!["-fsanitize=address".into()], &Extras::default())
                .unwrap();
        let link = p.steps.iter().find(|s| s.kind == StepKind::Link).unwrap();
        assert!(link.argv.contains(&"-fsanitize=address".to_string()), "{:?}", link.argv);
        assert!(link.argv.contains(&"-lm".to_string()), "{:?}", link.argv);
        assert_eq!(link.argv.contains(&"-lws2_32".to_string()), cfg!(windows), "{:?}", link.argv);
    }

    fn built(name: &str) -> crate::deps::build::Built {
        crate::deps::build::Built {
            name: name.into(),
            include_dirs: vec![PathBuf::from(format!("/cache/{name}/include"))],
            archives: vec![PathBuf::from(format!("/cache/{name}/lib{name}.a"))],
            libs: vec!["m".into()],
            lib_dirs: vec![PathBuf::from(format!("/cache/{name}/lib"))],
            system_flags: vec![format!("-D{}_X", name.to_uppercase())],
            dev: false,
        }
    }

    #[test]
    fn benchmarks_are_planned_only_when_asked_for_and_are_not_tests() {
        let root = tree("benches", &["src/main.c", "benches/b/main.c", "tests/t/main.c"]);
        let m = manifest(Lang::C, Kind::Bin);
        let plain = plan(&m, &root, &opts(Profile::Release, true)).unwrap();
        assert!(plain.targets.iter().all(|t| !t.is_bench), "{:?}", plain.targets);
        let with = plan(&m, &root, &Options { benches: true, ..opts(Profile::Release, false) }).unwrap();
        let b = with.targets.iter().find(|t| t.is_bench).expect("a benchmark target");
        assert!(b.name == "b" && !b.is_test && b.is_bin, "{b:?}");
        assert!(b.output.to_string_lossy().replace('\\', "/").contains("release/benches/b"), "{:?}", b.output);
        assert!(with.targets.iter().all(|t| !t.is_test), "tests stay out unless asked");
    }

    #[test]
    fn compile_only_plans_no_archive_or_link_steps() {
        let root = tree("checkonly", &["src/main.c", "src/a.c", "tests/t/main.c"]);
        let m = manifest(Lang::C, Kind::Bin);
        let p = plan(&m, &root, &Options { compile_only: true, ..opts(Profile::Debug, true) }).unwrap();
        assert!(count(&p, StepKind::Compile) >= 3);
        assert_eq!(count(&p, StepKind::Link) + count(&p, StepKind::Archive), 0);
    }

    #[test]
    fn dev_dependencies_reach_test_programs_only() {
        let root = tree("devdeps", &["src/main.c", "tests/t/main.c"]);
        let mut dev = built("dlib");
        dev.dev = true;
        let extras = Extras { deps: vec![dev, built("zlib")], ..Extras::default() };
        let p = plan_ext(&manifest(Lang::C, Kind::Bin), &root, &opts(Profile::Debug, true), &extras).unwrap();
        let step = |out: &str| {
            let slashed = |s: String| s.replace('\\', "/");
            let s = p
                .steps
                .iter()
                .find(|s| slashed(s.output.to_string_lossy().into_owned()).trim_end_matches(".exe").ends_with(out));
            slashed(s.unwrap().argv.join(" "))
        };
        for (out, has_dev) in [("src/main.c.o", false), ("tests/t/main.c.o", true)] {
            let line = step(out);
            assert_eq!(line.contains("/cache/dlib/include"), has_dev, "{line}");
            assert!(line.contains("/cache/zlib/include"), "{line}");
        }
        let (main_link, test_link) = (step("debug/demo"), step("tests/t"));
        assert!(!main_link.contains("libdlib.a") && !main_link.contains("-DDLIB_X"), "{main_link}");
        assert!(
            test_link.contains("libdlib.a") && test_link.find("libdlib.a") < test_link.find("libzlib.a"),
            "{test_link}"
        );
        // the same main program is planned identically with or without tests
        let without = plan_ext(
            &manifest(Lang::C, Kind::Bin),
            &root,
            &opts(Profile::Debug, false),
            &Extras { deps: vec![built("zlib")], ..Extras::default() },
        )
        .unwrap();
        let only = |plan: &Plan| {
            plan.steps
                .iter()
                .filter(|s| !s.output.to_string_lossy().contains("tests"))
                .map(|s| s.argv.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(only(&p), only(&without), "building tests does not change how the program is built");
    }

    #[test]
    fn plan_adds_isystem_for_dependency_headers_and_their_flags() {
        let root = tree("isystem", &["src/main.c"]);
        let extras = Extras { deps: vec![built("zlib")], own_includes: vec!["inc2".into()], ..Extras::default() };
        let p = plan_ext_for_test(&manifest(Lang::C, Kind::Bin), &root, &extras);
        let c = p.steps.iter().find(|s| s.kind == StepKind::Compile).unwrap();
        let line = c.argv.join(" ");
        assert!(line.contains("-I inc2"), "{line}");
        assert!(line.contains("-isystem /cache/zlib/include"), "{line}");
        assert!(line.contains("-DZLIB_X"), "{line}");
        assert!(line.find("-I include").unwrap() < line.find("-isystem").unwrap(), "{line}");
    }

    #[test]
    fn plan_links_dependency_archives_after_project_objects() {
        let root = tree("deplink", &["src/main.c", "tests/t/main.c"]);
        let extras = Extras { deps: vec![built("png"), built("zlib")], ..Extras::default() };
        let m = manifest(Lang::C, Kind::Bin);
        let p = plan_ext(&m, &root, &opts(Profile::Debug, true), &extras).unwrap();
        for link in p.steps.iter().filter(|s| s.kind == StepKind::Link) {
            let argv = &link.argv;
            let pos = |x: &str| argv.iter().position(|a| a == x).unwrap_or_else(|| panic!("{x} missing in {argv:?}"));
            assert!(pos("/cache/png/libpng.a") < pos("/cache/zlib/libzlib.a"), "{argv:?}");
            assert!(pos("-o") < pos("/cache/png/libpng.a"), "{argv:?}");
            assert!(argv.contains(&"-lm".to_string()));
            assert!(pos("-L/cache/png/lib") < pos("-lm"), "{argv:?}");
            assert!(
                link.inputs.contains(&PathBuf::from("/cache/zlib/libzlib.a")),
                "archives are inputs: {:?}",
                link.inputs
            );
        }
    }

    #[test]
    fn explicit_sources_replace_scanning_and_library_only_skips_programs_and_tests() {
        let root = tree("explicit", &["a.c", "b.c", "src/bin/prog.c", "tests/t/main.c"]);
        let mut m = manifest(Lang::C, Kind::Lib);
        m.paths.src = ".".into();
        let extras = Extras { sources: Some(vec!["a.c".into()]), library_only: true, ..Extras::default() };
        let p = plan_ext(&m, &root, &opts(Profile::Debug, true), &extras).unwrap();
        let outs: Vec<String> = p.steps.iter().map(|s| s.output.to_string_lossy().into_owned()).collect();
        assert_eq!(p.steps.len(), 2, "{outs:?}");
        assert!(
            outs.iter().any(|o| o.ends_with("a.c.o")) && !outs.iter().any(|o| o.contains("b.c") || o.contains("prog")),
            "{outs:?}"
        );
        assert_eq!(p.targets.len(), 1);
    }

    fn plan_ext_for_test(m: &Manifest, root: &Path, extras: &Extras) -> Plan {
        plan_ext(m, root, &opts(Profile::Debug, false), extras).unwrap()
    }
}
