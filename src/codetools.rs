//! `cforge fmt`/`lint`/`compdb`: thin wrappers around clang-format and
//! clang-tidy, fed with the same compile commands `build` runs.
use crate::platform::{self, command_exists};
use std::fs;
use std::path::{Path, PathBuf};

const SOURCE_EXTS: &[&str] = &["c", "cpp", "cc", "cxx", "h", "hpp"];

/// Default roots when no paths are given: the project's source, header and
/// test folders from cforge.toml.
fn default_roots(root: &Path) -> Vec<PathBuf> {
    match crate::manifest::load(root) {
        Ok(m) => [m.paths.src, m.paths.include, m.paths.tests].into_iter().map(PathBuf::from).collect(),
        Err(_) => ["src", "include", "tests"].map(PathBuf::from).to_vec(),
    }
}

/// Recursive: sources may sit in subfolders of src/. With no paths given, hidden
/// folders and the project's build folder are skipped (a source folder that
/// merely shares the build folder's name is not).
fn collect_source_files_in(root: &Path, paths: &[String]) -> Vec<PathBuf> {
    let given = !paths.is_empty();
    let build = crate::manifest::load(root).map(|m| m.paths.build).unwrap_or_else(|_| "build".into());
    let roots: Vec<PathBuf> = if given { paths.iter().map(PathBuf::from).collect() } else { default_roots(root) };
    let build_dir = root.join(&build);
    let enter = |p: &Path| {
        given || (p != build_dir && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| !n.starts_with('.')))
    };
    let mut files = Vec::new();
    let mut visited = Default::default();
    for r in &roots {
        let r = root.join(r);
        if r.is_file() {
            files.push(r);
            continue;
        }
        let mut found = Vec::new();
        crate::build::walk_files(&r, &enter, &mut visited, &mut found);
        files.extend(
            found
                .into_iter()
                .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| SOURCE_EXTS.contains(&e))),
        );
    }
    files.sort();
    files.dedup();
    files
}

fn collect_source_files(paths: &[String]) -> Vec<PathBuf> {
    let root = Path::new(".");
    collect_source_files_in(root, paths).into_iter().map(|p| tool_arg_path(root, p)).collect()
}

/// A path as the tools get it: always `./`-prefixed when relative, so no file
/// name can read as an option (`-x`) or a response file (`@x`).
fn tool_arg_path(root: &Path, p: PathBuf) -> PathBuf {
    let rel = p.strip_prefix(root).map(Path::to_path_buf).unwrap_or(p);
    if rel.is_absolute() {
        rel
    } else {
        Path::new(".").join(rel)
    }
}

/// One line saying how to get a missing tool; nothing is installed for you.
pub(crate) fn need_tool(tool: &str) {
    if command_exists(tool) {
        return;
    }
    let how = match platform::os() {
        platform::Os::Macos => format!("brew install {}", if tool == "clang-tidy" { "llvm" } else { tool }),
        platform::Os::Windows if tool == "doxygen" => "winget install DimitriVanHeesch.Doxygen".to_string(),
        platform::Os::Windows if tool == "gh" => "winget install GitHub.cli".to_string(),
        platform::Os::Windows => "winget install LLVM.LLVM".to_string(),
        _ => format!("apt install {tool}  (or your distribution's package for it)"),
    };
    eprintln!("{} {tool} was not found. Install it, for example: {how}", crate::color::red_err("error:"));
    std::process::exit(1);
}

/// The plan with the libraries' headers added, as far as the cache holds them.
fn plan_for_tools(
    root: &Path,
    m: &crate::manifest::Manifest,
    opts: &crate::engine::plan::Options,
) -> Result<crate::engine::plan::Plan, String> {
    let lock = crate::lockfile::load(root).unwrap_or_else(|_| crate::lockfile::Lock::empty());
    let (deps, missing) = crate::deps::build::cached_headers(&crate::deps::Cache::standard(), m, &lock);
    if !missing.is_empty() {
        eprintln!("note: {} not in the cache; run `cforge sync` so their headers are found", missing.join(", "));
    }
    crate::engine::plan::plan_ext(m, root, opts, &crate::engine::plan::Extras { deps, ..Default::default() })
}

/// `clang-format` arguments: rewrite in place, or with `check` only report.
fn format_args(check: bool, files: &[PathBuf]) -> Vec<String> {
    let mut args: Vec<String> = if check { vec!["--dry-run".into(), "-Werror".into()] } else { vec!["-i".into()] };
    args.extend(files.iter().map(|p| p.display().to_string()));
    args
}

/// compile_commands.json for the planned compile steps.
fn compile_commands_json(root: &Path, plan: &crate::engine::plan::Plan) -> String {
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let entries: Vec<String> = plan
        .steps
        .iter()
        .filter(|s| s.kind == crate::engine::plan::StepKind::Compile)
        .map(|s| {
            let cmd: Vec<String> =
                s.argv.iter().map(|a| if a.contains(' ') { format!("\"{a}\"") } else { a.clone() }).collect();
            format!(
                "  {{\"directory\": \"{}\", \"command\": \"{}\", \"file\": \"{}\"}}",
                esc(&root.display().to_string()),
                esc(&cmd.join(" ")),
                esc(&s.inputs[0].display().to_string())
            )
        })
        .collect();
    format!("[\n{}\n]\n", entries.join(",\n"))
}

pub fn compdb() {
    let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let m = crate::manifest::load(&root).unwrap_or_else(|e| {
        eprintln!("Error: {e}");
        std::process::exit(1);
    });
    let f = crate::flags::get();
    let opts = crate::engine::plan::Options {
        mode: f.mode(),
        standard: f.std,
        tests: true,
        benches: false,
        compile_only: false,
    };
    let plan = plan_for_tools(&root, &m, &opts).unwrap_or_else(|e| {
        eprintln!("Error: {e}");
        std::process::exit(1);
    });
    if f.dry_run {
        return;
    }
    crate::install::write_atomic(
        Path::new("compile_commands.json"),
        compile_commands_json(&root, &plan).as_bytes(),
        false,
    )
    .unwrap_or_else(|e| {
        eprintln!("Error: could not write compile_commands.json: {e}");
        std::process::exit(1);
    });
    platform::status("Wrote compile_commands.json");
}

pub fn format(args: &[String]) {
    let check = args.iter().any(|a| a == "--check");
    let paths: Vec<String> = args.iter().filter(|a| *a != "--check").cloned().collect();
    need_tool("clang-format");
    let files = collect_source_files(&paths);
    if files.is_empty() {
        platform::status("No source files found to format.");
        return;
    }
    let f = crate::flags::get();
    let args = format_args(check, &files);
    if f.verbose >= 2 || f.dry_run {
        println!("+ clang-format {}", args.join(" "));
    }
    if f.dry_run {
        return;
    }
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    if !platform::run("clang-format", &arg_refs) {
        if check {
            eprintln!("{} some files are not formatted; run `cforge fmt`", crate::color::red_err("error:"));
        }
        std::process::exit(1);
    }
    platform::status(if check { "All files are formatted." } else { "Formatted." });
}

pub fn lint(paths: &[String]) {
    need_tool("clang-tidy");
    let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let m = crate::manifest::load(&root).unwrap_or_else(|e| {
        eprintln!("Error: {e}");
        std::process::exit(1);
    });
    let f = crate::flags::get();
    let opts = crate::engine::plan::Options {
        mode: f.mode(),
        standard: f.std,
        tests: true,
        benches: false,
        compile_only: false,
    };
    let plan = plan_for_tools(&root, &m, &opts).unwrap_or_else(|e| {
        eprintln!("Error: {e}");
        std::process::exit(1);
    });
    // The database lives in the build folder, not in the project's root.
    let dir = root.join(&m.paths.build);
    if !f.dry_run {
        let write = fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|()| {
            crate::install::write_atomic(
                &dir.join("compile_commands.json"),
                compile_commands_json(&root, &plan).as_bytes(),
                false,
            )
        });
        if let Err(e) = write {
            eprintln!("Error: could not write {}: {e}", dir.join("compile_commands.json").display());
            std::process::exit(1);
        }
    }
    let files = collect_source_files(paths);
    if files.is_empty() {
        platform::status("No source files found to lint.");
        return;
    }
    let dir_str = dir.display().to_string();
    let mut ok = true;
    for file in &files {
        let path_str = file.display().to_string();
        if f.dry_run {
            println!("+ clang-tidy -p {dir_str} {path_str}");
        } else if !platform::run("clang-tidy", &["-p", &dir_str, &path_str]) {
            ok = false;
        }
    }
    if !ok {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan::{Plan, Step, StepKind};

    #[test]
    fn compile_commands_lists_each_compile_step() {
        let step = Step {
            kind: StepKind::Compile,
            output: "build/debug/obj/src/a.c.o".into(),
            inputs: vec!["src/a.c".into()],
            argv: vec!["cc".into(), "-c".into(), "src/my file.c".into()],
            depfile: None,
        };
        let link =
            Step { kind: StepKind::Link, output: "x".into(), inputs: vec![], argv: vec!["cc".into()], depfile: None };
        let json = compile_commands_json(Path::new("/p"), &Plan { steps: vec![step, link], targets: vec![] });
        assert!(json.contains("\"file\": \"src/a.c\""), "{json}");
        assert!(json.contains("\"directory\": \"/p\""), "{json}");
        assert!(json.contains("\\\"src/my file.c\\\""), "{json}");
        assert_eq!(json.matches("\"file\"").count(), 1, "link steps are not compile commands");
    }

    fn tree(label: &str, files: &[&str]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cforge_tools_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        crate::manifest::Manifest::new("demo", crate::manifest::Lang::C, crate::manifest::Kind::Bin, None)
            .save(&d)
            .unwrap();
        for f in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "int x;\n").unwrap();
        }
        d
    }

    #[test]
    fn fmt_default_paths_skip_hidden_folders_but_not_source_folders_named_build() {
        let d = tree("fmtroots", &["src/a.c", "src/build/b.c", "src/.hidden/c.c", "include/h.h", "tests/t/main.c"]);
        let names: Vec<String> = collect_source_files_in(&d, &[])
            .iter()
            .map(|p| p.strip_prefix(&d).unwrap().to_string_lossy().replace('\\', "/"))
            .collect();
        assert_eq!(names, ["include/h.h", "src/a.c", "src/build/b.c", "tests/t/main.c"]);
        let explicit = collect_source_files_in(&d, &["src/build".to_string()]);
        assert_eq!(explicit.len(), 1, "an explicit path is honoured");
    }

    #[test]
    fn file_names_are_never_read_by_the_tools_as_options_or_response_files() {
        let root = Path::new(".");
        for name in ["-x.c", "@list.c", "src/a.c", "./-x.c"] {
            let got = tool_arg_path(root, PathBuf::from(name));
            assert!(got.starts_with("."), "{name} -> {got:?}");
            assert!(!got.to_string_lossy().starts_with(['-', '@']), "{got:?}");
        }
        assert_eq!(tool_arg_path(root, PathBuf::from("./src/a.c")), PathBuf::from("./src/a.c"));
    }

    #[test]
    fn fmt_check_reports_instead_of_rewriting() {
        let files = [PathBuf::from("a.c")];
        assert_eq!(format_args(true, &files), ["--dry-run", "-Werror", "a.c"]);
        assert_eq!(format_args(false, &files), ["-i", "a.c"]);
    }

    #[test]
    fn compile_commands_include_library_headers_as_isystem() {
        use crate::deps::testserver::{tar_gz, Reply, Server};
        let s = Server::start();
        let toml = "[project]\nname = \"zl\"\nlanguage = \"c\"\nkind = \"lib\"\n";
        let bytes = tar_gz(&[("cforge.toml", toml.as_bytes()), ("src/z.c", b"int z;\n"), ("include/z.h", b"int z;\n")]);
        s.route("/zl.tgz", Reply::Body(bytes.clone()));
        let d = tree("compdb", &["src/main.c"]);
        let dep = crate::manifest::Dependency {
            name: "zl".into(),
            source: crate::manifest::Source::Url { url: s.url("/zl.tgz"), sha256: crate::sha256::hex(&bytes) },
            build: None,
        };
        let mut m = crate::manifest::load(&d).unwrap();
        m.add_dependency(false, &dep);
        m.save(&d).unwrap();
        let cache = crate::deps::Cache::at(&d.join("cache"));
        let lock = crate::deps::lock(&cache, &m, &d, None).unwrap();
        let (deps, missing) = crate::deps::build::cached_headers(&cache, &m, &lock);
        assert!(missing.is_empty(), "{missing:?}");
        let opts = crate::engine::plan::Options {
            mode: crate::flags::Profile::Debug,
            standard: None,
            tests: true,
            benches: false,
            compile_only: false,
        };
        let plan =
            crate::engine::plan::plan_ext(&m, &d, &opts, &crate::engine::plan::Extras { deps, ..Default::default() })
                .unwrap();
        let json = compile_commands_json(&d, &plan);
        let json = json.replace("\\\\", "/");
        assert!(json.contains("-isystem ") && json.contains("/include -MMD"), "{json}");
        // not in the cache: reported, not an error
        let other = crate::deps::Cache::at(&d.join("empty"));
        let (none, missing) = crate::deps::build::cached_headers(&other, &m, &lock);
        assert!(none.is_empty() && missing == ["zl"]);
    }
}
