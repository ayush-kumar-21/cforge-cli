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

/// Pre-0.2 names, still accepted so existing scripts keep working.
const OLD_NAMES: &[(&str, &str)] = &[
    ("cli", "console-app"),
    ("lib", "library"),
    ("header-lib", "header-only-library"),
    ("test", "tested-app"),
    ("server", "network-service"),
];

/// The current name for `name`, whether it is already current or an old one.
pub fn canonical_template(name: &str) -> Option<&'static str> {
    let name = OLD_NAMES.iter().find(|(old, _)| *old == name).map_or(name, |(_, new)| new);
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
    match lang {
        Lang::C => c::scaffold(&paths, template, project_name),
        Lang::Cpp => cpp::scaffold(&paths, template, project_name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_service_links_winsock_on_windows() {
        assert_eq!(windows_libs_for("network-service"), ["ws2_32"]);
        assert_eq!(windows_libs_for("server"), ["ws2_32"]);
        assert!(windows_libs_for("console-app").is_empty());
    }

    #[test]
    fn old_and_new_template_names_resolve_to_the_new_name() {
        for (old, new) in [
            ("cli", "console-app"),
            ("lib", "library"),
            ("header-lib", "header-only-library"),
            ("test", "tested-app"),
            ("server", "network-service"),
        ] {
            assert_eq!(canonical_template(old), Some(new));
            assert_eq!(canonical_template(new), Some(new));
        }
        assert_eq!(canonical_template("nope"), None);
    }
}
