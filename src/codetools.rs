//! `cforge format`/`lint`/`compdb`: thin wrappers around clang-format,
//! clang-tidy, and the same CMake setup `build` uses.
use crate::platform::{self, command_exists, install_pkg};
use std::fs;
use std::path::{Path, PathBuf};

const SOURCE_EXTS: &[&str] = &["c", "cpp", "cc", "cxx", "h", "hpp"];

/// Default roots when no paths are given: the project's source, header and
/// test folders from cforge.toml.
fn default_roots() -> Vec<PathBuf> {
    match crate::manifest::load(Path::new(".")) {
        Ok(m) => [m.paths.src, m.paths.include, m.paths.tests].into_iter().map(PathBuf::from).collect(),
        Err(_) => ["src", "include", "tests"].map(PathBuf::from).to_vec(),
    }
}

/// Recursive: sources may sit in subfolders of src/.
fn collect_source_files(paths: &[String]) -> Vec<PathBuf> {
    let roots: Vec<PathBuf> =
        if paths.is_empty() { default_roots() } else { paths.iter().map(PathBuf::from).collect() };

    let mut files = Vec::new();
    let mut visited = Default::default();
    for root in &roots {
        if root.is_file() {
            files.push(root.clone());
            continue;
        }
        let mut found = Vec::new();
        crate::build::walk_files(root, &|_| true, &mut visited, &mut found);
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
    let opts = crate::engine::plan::Options { mode: f.mode(), standard: f.std, tests: true };
    let plan = crate::engine::plan::plan(&m, &root, &opts).unwrap_or_else(|e| {
        eprintln!("Error: {e}");
        std::process::exit(1);
    });
    if f.dry_run {
        return;
    }
    fs::write("compile_commands.json", compile_commands_json(&root, &plan)).unwrap_or_else(|e| {
        eprintln!("Error: could not write compile_commands.json: {e}");
        std::process::exit(1);
    });
    platform::status("Wrote compile_commands.json");
}

pub fn format(paths: &[String]) {
    if !command_exists("clang-format") {
        install_pkg("clang-format");
    }
    let files = collect_source_files(paths);
    if files.is_empty() {
        platform::status("No source files found to format.");
        return;
    }
    let f = crate::flags::get();
    let mut args = vec!["-i".to_string()];
    args.extend(files.iter().map(|p| p.display().to_string()));
    if f.verbose >= 2 || f.dry_run {
        println!("+ clang-format {}", args.join(" "));
    }
    if f.dry_run {
        return;
    }
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    if !platform::run("clang-format", &arg_refs) {
        std::process::exit(1);
    }
    platform::status("Formatted.");
}

pub fn lint(paths: &[String]) {
    if !command_exists("clang-tidy") {
        install_pkg("clang-tidy");
    }
    if !Path::new("compile_commands.json").is_file() {
        compdb();
    }
    let files = collect_source_files(paths);
    if files.is_empty() {
        platform::status("No source files found to lint.");
        return;
    }
    let mut ok = true;
    for file in &files {
        let path_str = file.display().to_string();
        if !platform::run("clang-tidy", &["-p", ".", &path_str]) {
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
}
