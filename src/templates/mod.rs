//! `cforge new <name> --template <template>` scaffolds a real, working
//! multi-file starter program into a new project, in C or C++.
//!
//! The five templates are the usual real-world categories: an app
//! (console-app), a compiled library (library), a header-only library
//! (header-only-library), a unit-tested app (tested-app) and a minimal
//! network app (network-service).
//!
//! They are deliberately dependency-free (no `cforge add` needed first) so
//! `cforge build` works out of the box on macOS/Linux/Windows — a template
//! that fails to build on a fresh machine defeats the point.
mod c;
mod cpp;

use crate::manifest::{Kind, Lang, Paths};
use crate::platform;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

pub const TEMPLATES: &[&str] = &["console-app", "library", "header-only-library", "tested-app", "network-service"];

/// The current name for `name`, if it is one.
pub fn canonical_template(name: &str) -> Option<&'static str> {
    TEMPLATES.iter().find(|t| **t == name).copied()
}

pub fn validate_template(name: &str) -> &'static str {
    canonical_template(name).unwrap_or_else(|| {
        crate::usage_error(&format!("unknown --template '{name}' (expected: {})", TEMPLATES.join("|")))
    })
}

/// `--lib-type static` still parses; shared libraries are not built yet.
pub fn validate_lib_type(kind: &str) {
    match kind {
        "static" => {}
        "shared" => crate::usage_error("shared libraries are not supported yet; libraries are built static"),
        other => crate::usage_error(&format!("unknown --lib-type '{other}' (expected: static)")),
    }
}

/// Libraries a template's code needs on Windows (it uses Winsock).
pub fn windows_libs_for(template: &str) -> Vec<String> {
    match canonical_template(template) {
        Some("network-service") => vec!["ws2_32".to_string()],
        _ => Vec::new(),
    }
}

/// What kind of project a template makes.
pub fn kind_for(template: &str) -> Kind {
    match template {
        "library" => Kind::Lib,
        "header-only-library" => Kind::HeaderOnly,
        _ => Kind::Bin,
    }
}

/// Creates `dir` and writes each `(filename, content)` pair into it (via
/// `write_new`, so hand-edited files are never clobbered). Every language
/// submodule's scaffold_* functions are built out of one or two calls to
/// this — a template is just "these files go in this directory."
fn scaffold_files(dir: &Path, files: &[(&str, &str)]) {
    make_dir(dir);
    for (name, content) in files {
        platform::write_new(&dir.join(name), content);
    }
}

/// include/<name>/: a project's public headers get their own folder, so
/// they're included as "<name>/<file>.h" and can't collide with others.
fn public_header_dir(cfg: &Paths, project_name: &str) -> PathBuf {
    Path::new(&cfg.include).join(project_name)
}

/// tests/<name>_test/: where the tested-app template's test program goes.
fn test_dir(cfg: &Paths, project_name: &str) -> PathBuf {
    Path::new(&cfg.tests).join(format!("{project_name}_test"))
}

fn make_dir(dir: &Path) {
    platform::create_dir_all(dir).unwrap_or_else(|e| {
        eprintln!("Error: could not create {}: {e}", dir.display());
        std::process::exit(1);
    });
}

/// Arrow-key picker for `cforge new`/`init` when no language was given.
/// Never blocks where nothing could answer (no tty, --quiet, --dry-run) or
/// on Esc/Ctrl+C: `None` means "use the default" (C++).
pub fn prompt_language() -> Option<String> {
    let flags = crate::flags::get();
    if !(std::io::stdin().is_terminal() && !flags.quiet && !flags.dry_run) {
        return None;
    }
    let langs = ["c", "cpp"];
    let idx =
        dialoguer::Select::new().with_prompt("Select a language").items(langs).default(1).interact_opt().ok()??;
    Some(langs[idx].to_string())
}

/// Arrow-key template picker for `cforge new` when no --template was given.
/// `None` is "no template" (a bare project) — also the answer without a
/// terminal, under --quiet/--dry-run, or on Esc/Ctrl+C.
pub fn prompt_template() -> Option<String> {
    let flags = crate::flags::get();
    if !(std::io::stdin().is_terminal() && !flags.quiet && !flags.dry_run) {
        return None;
    }
    let mut items: Vec<&str> = vec!["none — bare project, no starter files"];
    items.extend(TEMPLATES);
    let idx = dialoguer::Select::new()
        .with_prompt("Select a starter template")
        .items(&items)
        .default(0)
        .interact_opt()
        .ok()??;
    (idx > 0).then(|| TEMPLATES[idx - 1].to_string())
}

/// The project's name as a code identifier: lower snake_case, safe as a C or
/// C++ identifier, a namespace and a folder name (`My-App` and `MyApp` -> `my_app`,
/// `2d-engine` -> `p2d_engine`). Folders, files and symbols in scaffolded
/// code use it; the project's own name stays as typed.
pub fn ident(name: &str) -> String {
    let mut id = String::new();
    let mut prev_lower = false;
    for c in name.chars() {
        if c.is_ascii_uppercase() && prev_lower {
            id.push('_'); // MyApp -> my_app
        }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        id.push(if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' });
    }
    while id.contains("__") {
        id = id.replace("__", "_");
    }
    let id = id.trim_matches('_').to_string();
    match id.chars().next() {
        None => "project".to_string(),
        Some(c) if c.is_ascii_digit() => format!("p{id}"),
        _ => id,
    }
}

/// Writes the template's source files into the project in the current folder.
pub fn scaffold(template: &str, project_name: &str, lang: Lang) {
    let mut m = crate::manifest::load(Path::new(".")).unwrap_or_else(|e| {
        eprintln!("Error: {e}");
        std::process::exit(1);
    });
    let windows = windows_libs_for(template);
    if !windows.is_empty() && m.link.windows.is_empty() && !crate::flags::get().dry_run {
        m.link.windows = windows;
        m.save(Path::new(".")).unwrap_or_else(|e| {
            eprintln!("Error: {e}");
            std::process::exit(1);
        });
    }
    let paths = m.paths;
    let id = ident(project_name);
    match lang {
        Lang::C => c::scaffold(&paths, template, &id, project_name),
        Lang::Cpp => cpp::scaffold(&paths, template, &id, project_name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_service_links_winsock_on_windows() {
        assert_eq!(windows_libs_for("network-service"), ["ws2_32"]);
        assert!(windows_libs_for("console-app").is_empty());
    }

    #[test]
    fn identifiers_are_lower_snake_case_and_never_start_with_a_digit() {
        assert_eq!(ident("my-app"), "my_app");
        assert_eq!(ident("MyApp"), "my_app");
        assert_eq!(ident("HTTPServer"), "httpserver");
        assert_eq!(ident("My.App--v2"), "my_app_v2");
        assert_eq!(ident("2d-engine"), "p2d_engine");
        assert_eq!(ident("__x__"), "x");
        assert_eq!(ident("---"), "project");
        assert_eq!(ident("already_ok"), "already_ok");
    }
}
