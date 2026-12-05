//! `cforge doc`: HTML documentation of the project's headers and sources,
//! written by Doxygen (which must be installed; cforge never installs tools).
use crate::manifest::{self, Manifest};
use std::io::Write;
use std::path::Path;

fn quoted(v: &str) -> Result<String, String> {
    if v.chars().any(|c| c == '"' || c == '\\' || c.is_control()) {
        return Err(format!("{v:?} cannot go into a Doxygen setting (no quotes, backslashes or control characters)"));
    }
    Ok(format!("\"{v}\""))
}

/// The Doxygen settings for this project, passed on stdin so no Doxyfile
/// is left behind and no project file can add `@INCLUDE` lines.
fn config(m: &Manifest) -> Result<String, String> {
    let out = format!("{}/doc", m.paths.build);
    let lines = [
        format!("PROJECT_NAME = {}", quoted(&m.project.name)?),
        format!("PROJECT_NUMBER = {}", quoted(&m.project.version)?),
        format!("OUTPUT_DIRECTORY = {}", quoted(&out)?),
        format!("INPUT = {} {}", quoted(&m.paths.include)?, quoted(&m.paths.src)?),
        "RECURSIVE = YES".into(),
        "EXCLUDE_SYMLINKS = YES".into(),
        "EXTRACT_ALL = YES".into(),
        "GENERATE_HTML = YES".into(),
        "GENERATE_LATEX = NO".into(),
        "QUIET = YES".into(),
        "WARN_IF_UNDOCUMENTED = NO".into(),
    ];
    Ok(lines.join("\n") + "\n")
}

/// Doxygen writes into the build folder; a link there would lead it elsewhere.
fn refuse_links(root: &Path, m: &Manifest) -> Result<(), String> {
    let build = root.join(&m.paths.build);
    for p in [build.clone(), build.join("doc")] {
        if std::fs::symlink_metadata(&p).is_ok_and(|md| md.file_type().is_symlink()) {
            return Err(format!("{} is a link; refusing to write documentation through it", p.display()));
        }
    }
    Ok(())
}

pub fn cmd() -> Result<(), String> {
    let root = std::env::current_dir().map_err(|e| e.to_string())?;
    let m = manifest::load(&root)?;
    let cfg = config(&m)?;
    refuse_links(&root, &m)?;
    if crate::flags::get().dry_run {
        println!("+ doxygen -  (settings on stdin)\n{cfg}");
        return Ok(());
    }
    crate::codetools::need_tool("doxygen");
    let mut child = std::process::Command::new("doxygen")
        .arg("-")
        .current_dir(&root)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run doxygen: {e}"))?;
    child.stdin.take().ok_or("no stdin")?.write_all(cfg.as_bytes()).map_err(|e| e.to_string())?;
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("doxygen failed (exit {})", status.code().map_or("signal".into(), |c| c.to_string())));
    }
    crate::platform::status(&format!("Wrote {}/doc/html/index.html", m.paths.build));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{Kind, Lang};

    #[test]
    fn the_settings_name_the_project_and_keep_output_in_the_build_folder() {
        let m = Manifest::new("demo", Lang::C, Kind::Bin, None);
        let c = config(&m).unwrap();
        for want in [
            "PROJECT_NAME = \"demo\"",
            "OUTPUT_DIRECTORY = \"build/doc\"",
            "INPUT = \"include\" \"src\"",
            "EXCLUDE_SYMLINKS = YES",
        ] {
            assert!(c.contains(want), "missing {want:?} in {c}");
        }
        assert!(!c.contains("@INCLUDE"));
    }

    #[test]
    fn a_value_that_could_break_out_of_its_setting_is_refused() {
        let mut m = Manifest::new("demo", Lang::C, Kind::Bin, None);
        m.paths.src = "src\"\nINPUT_FILTER = evil".into();
        assert!(config(&m).unwrap_err().contains("cannot go into a Doxygen setting"));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_the_doc_folder_is_refused() {
        let d = std::env::temp_dir().join(format!("cforge_doc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("build")).unwrap();
        std::os::unix::fs::symlink("/tmp", d.join("build/doc")).unwrap();
        let m = Manifest::new("demo", Lang::C, Kind::Bin, None);
        assert!(refuse_links(&d, &m).unwrap_err().contains("is a link"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
