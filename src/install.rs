//! `cforge install` and `cforge uninstall`: put a project's programs, library
//! and headers under a prefix, and take exactly that back out.
use crate::package::Shipped;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledFile {
    /// Relative to the prefix, with `/`.
    pub path: String,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub name: String,
    pub version: String,
    /// `project:<folder>` or the source it was built from.
    pub source: String,
    pub resolved: String,
    /// The archive's SHA-256, or `local` for a project installed from disk.
    pub hash: String,
    #[serde(default)]
    pub files: Vec<InstalledFile>,
}

pub fn default_prefix() -> PathBuf {
    if let Some(p) = std::env::var_os("CFORGE_PREFIX").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    if crate::platform::os() == crate::platform::Os::Windows {
        return std::env::var_os("LOCALAPPDATA")
            .map_or_else(|| crate::platform::home_dir().join("AppData/Local"), PathBuf::from)
            .join("Programs")
            .join("cforge");
    }
    crate::platform::home_dir().join(".local")
}

fn receipts_dir(prefix: &Path) -> PathBuf {
    prefix.join("share").join("cforge").join("receipts")
}

fn receipt_path(prefix: &Path, name: &str) -> Result<PathBuf, String> {
    if !crate::manifest::valid_name(name) {
        return Err(format!("{name:?} is not a valid name"));
    }
    Ok(receipts_dir(prefix).join(format!("{name}.toml")))
}

pub fn load_receipt(prefix: &Path, name: &str) -> Result<Option<Receipt>, String> {
    let path = receipt_path(prefix, name)?;
    match std::fs::read_to_string(&path) {
        Ok(t) => toml::from_str(&t).map(Some).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn write_atomic(path: &Path, data: &[u8], exec: bool) -> Result<(), String> {
    let tmp = path.with_file_name(format!(
        "{}.cforge-tmp-{}",
        path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(),
        std::process::id()
    ));
    let result = (|| {
        std::fs::write(&tmp, data).map_err(|e| format!("{}: {e}", tmp.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if exec { 0o755 } else { 0o644 };
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))
                .map_err(|e| format!("{}: {e}", tmp.display()))?;
        }
        let _ = exec;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// A folder on the way down from `prefix` to `dest` that is a link: writing
/// through it could leave the prefix.
fn linked_component(prefix: &Path, dest: &Path) -> Option<PathBuf> {
    let rel = dest.strip_prefix(prefix).ok()?;
    let mut cur = prefix.to_path_buf();
    for c in rel.components() {
        cur.push(c);
        if std::fs::symlink_metadata(&cur).is_ok_and(|m| m.file_type().is_symlink()) {
            return Some(cur);
        }
    }
    None
}

/// Where a shipped file goes under the prefix.
fn destination(name: &str, rel: &str) -> String {
    match rel.split('/').next() {
        Some("bin" | "lib" | "include") => rel.to_string(),
        _ => format!("share/doc/{name}/{rel}"),
    }
}

/// Copies `s` under `prefix`. Never replaces a file this project's receipt does
/// not list (unless `force`), never writes through a link, and undoes what it
/// created if anything fails. The caller writes the receipt.
pub fn install_files(prefix: &Path, s: &Shipped, force: bool) -> Result<Vec<InstalledFile>, String> {
    std::fs::create_dir_all(prefix).map_err(|e| format!("{}: {e}", prefix.display()))?;
    let prefix = std::fs::canonicalize(prefix).map_err(|e| format!("{}: {e}", prefix.display()))?;
    let owned: Vec<String> =
        load_receipt(&prefix, &s.name)?.map(|r| r.files.into_iter().map(|f| f.path).collect()).unwrap_or_default();
    let mut plan = Vec::new();
    for (disk, rel, exec) in &s.files {
        let to = destination(&s.name, rel);
        let dest = prefix.join(&to);
        if let Some(link) = linked_component(&prefix, &dest) {
            return Err(format!("{} is a link; refusing to install through it", link.display()));
        }
        if std::fs::symlink_metadata(&dest).is_ok() && !owned.contains(&to) && !force {
            return Err(format!(
                "{} already exists and was not installed by cforge; remove it or use --force",
                dest.display()
            ));
        }
        plan.push((disk, to, dest, *exec));
    }
    let mut done: Vec<InstalledFile> = Vec::new();
    let mut created: Vec<PathBuf> = Vec::new();
    for (disk, to, dest, exec) in plan {
        let step = (|| {
            let data = std::fs::read(disk).map_err(|e| format!("{}: {e}", disk.display()))?;
            if let Some(dir) = dest.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            let existed = dest.exists();
            write_atomic(&dest, &data, exec)?;
            if !existed {
                created.push(dest.clone());
            }
            Ok::<_, String>(InstalledFile { path: to, sha256: crate::sha256::hex(&data) })
        })();
        match step {
            Ok(f) => done.push(f),
            Err(e) => {
                for c in &created {
                    let _ = std::fs::remove_file(c);
                }
                return Err(e);
            }
        }
    }
    Ok(done)
}

pub fn write_receipt(prefix: &Path, r: &Receipt) -> Result<(), String> {
    let path = receipt_path(prefix, &r.name)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let body = toml::to_string_pretty(r).map_err(|e| e.to_string())?;
    write_atomic(&path, body.as_bytes(), false)
}

/// Removes what `name`'s receipt lists, except files changed since. Returns
/// warnings for the ones left behind.
pub fn uninstall(prefix: &Path, name: &str) -> Result<Vec<String>, String> {
    let prefix = std::fs::canonicalize(prefix).map_err(|e| format!("{}: {e}", prefix.display()))?;
    let r =
        load_receipt(&prefix, name)?.ok_or_else(|| format!("{name:?} is not installed under {}", prefix.display()))?;
    let mut warnings = Vec::new();
    for f in &r.files {
        let path = prefix.join(&f.path);
        if f.path.split('/').any(|c| c == ".." || c.is_empty()) || linked_component(&prefix, &path).is_some() {
            warnings.push(format!("left {} alone: the receipt names an unsafe path", f.path));
            continue;
        }
        match std::fs::read(&path) {
            Ok(data) if crate::sha256::hex(&data) == f.sha256 => {
                std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                let mut dir = path.parent().map(Path::to_path_buf);
                while let Some(d) = dir {
                    if d == prefix || !d.starts_with(&prefix) || std::fs::remove_dir(&d).is_err() {
                        break;
                    }
                    dir = d.parent().map(Path::to_path_buf);
                }
            }
            Ok(_) => warnings.push(format!("left {} alone: it changed since it was installed", f.path)),
            Err(_) => warnings.push(format!("{} was already gone", f.path)),
        }
    }
    let rp = receipt_path(&prefix, name)?;
    std::fs::remove_file(&rp).map_err(|e| format!("{}: {e}", rp.display()))?;
    let mut dir = rp.parent().map(Path::to_path_buf);
    while let Some(d) = dir {
        if d == prefix || std::fs::remove_dir(&d).is_err() {
            break;
        }
        dir = d.parent().map(Path::to_path_buf);
    }
    Ok(warnings)
}

fn prefix_arg(args: &mut Vec<String>) -> Result<PathBuf, String> {
    let mut prefix = None;
    if let Some(i) = args.iter().position(|a| a == "--prefix") {
        let v = args.get(i + 1).cloned().ok_or("--prefix needs a folder")?;
        args.drain(i..=i + 1);
        prefix = Some(PathBuf::from(v));
    }
    let p = prefix.unwrap_or_else(default_prefix);
    Ok(if p.is_absolute() { p } else { std::env::current_dir().map_err(|e| e.to_string())?.join(p) })
}

fn flag(args: &mut Vec<String>, name: &str) -> bool {
    let before = args.len();
    args.retain(|a| a != name);
    args.len() != before
}

/// `cforge install [--prefix <dir>] [--force]`.
pub fn install_project(args: &[String]) -> Result<(), String> {
    let mut args = args.to_vec();
    let force = flag(&mut args, "--force");
    let prefix = prefix_arg(&mut args)?;
    if let Some(extra) = args.first() {
        return Err(format!("unexpected argument {extra:?}"));
    }
    let root = std::env::current_dir().map_err(|e| e.to_string())?;
    let m = crate::manifest::load(&root)?;
    let f = crate::flags::get();
    let mode = f.profile.unwrap_or(crate::flags::Profile::Release);
    let opts = crate::engine::plan::Options { mode, standard: f.std.clone(), tests: false };
    if f.dry_run {
        let plan = crate::engine::plan::plan(&m, &root, &opts)?;
        for (_, rel, _) in crate::package::shipped(&root, &m, mode, &plan)?.files {
            println!("+ {}/{}", prefix.display(), destination(&m.project.name, &rel));
        }
        return Ok(());
    }
    crate::toolchain::ensure_compiler_selected();
    let (plan, _) = crate::engine::exec::build(&root, &opts, None)?;
    let s = crate::package::shipped(&root, &m, mode, &plan)?;
    let files = install_files(&prefix, &s, force)?;
    let n = files.len();
    write_receipt(
        &prefix,
        &Receipt {
            name: s.name.clone(),
            version: s.version.clone(),
            source: format!("project:{}", root.display()),
            resolved: s.version.clone(),
            hash: "local".into(),
            files,
        },
    )?;
    crate::platform::status(&format!("Installed {} {} ({n} files) under {}", s.name, s.version, prefix.display()));
    Ok(())
}

/// `cforge uninstall <name> [--prefix <dir>]`.
pub fn uninstall_cmd(args: &[String]) -> Result<(), String> {
    let mut args = args.to_vec();
    let prefix = prefix_arg(&mut args)?;
    let [name] = args.as_slice() else { return Err("usage: cforge uninstall <name> [--prefix <dir>]".into()) };
    for w in uninstall(&prefix, name)? {
        eprintln!("warning: {w}");
    }
    crate::platform::status(&format!("Uninstalled {name}"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(label: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cforge_install_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn shipped(dir: &Path, files: &[(&str, &str, bool)]) -> Shipped {
        let src = dir.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let files = files
            .iter()
            .enumerate()
            .map(|(i, (rel, body, exec))| {
                let p = src.join(format!("f{i}"));
                std::fs::write(&p, body).unwrap();
                (p, rel.to_string(), *exec)
            })
            .collect();
        Shipped { name: "demo".into(), version: "1.0.0".into(), files }
    }

    fn receipt(s: &Shipped, files: Vec<InstalledFile>) -> Receipt {
        Receipt {
            name: s.name.clone(),
            version: s.version.clone(),
            source: "project:x".into(),
            resolved: "1.0.0".into(),
            hash: "local".into(),
            files,
        }
    }

    const SET: &[(&str, &str, bool)] = &[
        ("LICENSE", "mit", false),
        ("bin/demo", "exe", true),
        ("include/demo/d.h", "h", false),
        ("lib/libdemo.a", "ar", false),
    ];

    #[test]
    fn install_copies_programs_libraries_and_headers_under_the_prefix() {
        let d = temp("copy");
        let s = shipped(&d, SET);
        let prefix = d.join("prefix");
        let files = install_files(&prefix, &s, false).unwrap();
        assert_eq!(std::fs::read_to_string(prefix.join("bin/demo")).unwrap(), "exe");
        assert!(prefix.join("include/demo/d.h").is_file() && prefix.join("lib/libdemo.a").is_file());
        assert!(prefix.join("share/doc/demo/LICENSE").is_file(), "license goes to share/doc");
        assert_eq!(files.len(), 4);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(prefix.join("bin/demo")).unwrap().permissions().mode() & 0o777, 0o755);
        }
    }

    #[test]
    fn install_refuses_to_overwrite_a_file_it_did_not_install_and_names_it() {
        let d = temp("foreign");
        let s = shipped(&d, SET);
        let prefix = d.join("prefix");
        std::fs::create_dir_all(prefix.join("bin")).unwrap();
        std::fs::write(prefix.join("bin/demo"), "mine").unwrap();
        let e = install_files(&prefix, &s, false).map(|_| ()).unwrap_err();
        assert!(e.contains("bin") && e.contains("demo") && e.contains("--force"), "{e}");
        assert_eq!(std::fs::read_to_string(prefix.join("bin/demo")).unwrap(), "mine");
        assert!(!prefix.join("lib").exists(), "nothing else was installed either");
        install_files(&prefix, &s, true).unwrap();
        assert_eq!(std::fs::read_to_string(prefix.join("bin/demo")).unwrap(), "exe", "--force replaces it");
    }

    #[cfg(unix)]
    #[test]
    fn install_refuses_when_a_parent_folder_or_the_target_is_a_link() {
        let d = temp("links");
        let s = shipped(&d, SET);
        let outside = d.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let prefix = d.join("prefix");
        std::fs::create_dir_all(&prefix).unwrap();
        std::os::unix::fs::symlink(&outside, prefix.join("bin")).unwrap();
        let e = install_files(&prefix, &s, true).map(|_| ()).unwrap_err();
        assert!(e.contains("link"), "{e}");
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "nothing written outside the prefix");
        std::fs::remove_file(prefix.join("bin")).unwrap();
        std::fs::create_dir_all(prefix.join("bin")).unwrap();
        std::fs::write(outside.join("victim"), "keep").unwrap();
        std::os::unix::fs::symlink(outside.join("victim"), prefix.join("bin/demo")).unwrap();
        let e = install_files(&prefix, &s, true).map(|_| ()).unwrap_err();
        assert!(e.contains("link") || e.contains("demo"), "{e}");
        assert_eq!(std::fs::read_to_string(outside.join("victim")).unwrap(), "keep");
    }

    #[test]
    fn a_prefix_that_is_itself_a_link_is_followed_once_and_stays_inside_it() {
        #[cfg(unix)]
        {
            let d = temp("prefixlink");
            let real = d.join("real");
            std::fs::create_dir_all(&real).unwrap();
            std::os::unix::fs::symlink(&real, d.join("p")).unwrap();
            install_files(&d.join("p"), &shipped(&d, SET), false).unwrap();
            assert!(real.join("bin/demo").is_file());
        }
    }

    #[test]
    fn reinstall_over_its_own_files_works() {
        let d = temp("again");
        let s = shipped(&d, SET);
        let prefix = d.join("prefix");
        let files = install_files(&prefix, &s, false).unwrap();
        write_receipt(&prefix, &receipt(&s, files)).unwrap();
        install_files(&prefix, &s, false).unwrap();
    }

    #[test]
    fn a_failed_copy_undoes_what_it_created_and_writes_no_receipt() {
        let d = temp("fail");
        let mut s = shipped(&d, SET);
        s.files.push((d.join("missing-source"), "lib/zzz.a".into(), false));
        let prefix = d.join("prefix");
        assert!(install_files(&prefix, &s, false).is_err());
        assert!(!prefix.join("bin/demo").exists() && !prefix.join("lib/libdemo.a").exists());
        assert!(!receipts_dir(&prefix).exists());
    }

    #[test]
    fn the_receipt_lists_hashes_and_round_trips() {
        let d = temp("receipt");
        let s = shipped(&d, SET);
        let prefix = d.join("prefix");
        let files = install_files(&prefix, &s, false).unwrap();
        let r = receipt(&s, files);
        write_receipt(&prefix, &r).unwrap();
        assert_eq!(load_receipt(&prefix, "demo").unwrap().unwrap(), r);
        assert!(r.files.iter().any(|f| f.path == "bin/demo" && f.sha256 == crate::sha256::hex(b"exe")));
    }

    #[test]
    fn uninstall_removes_matching_files_and_empty_folders() {
        let d = temp("remove");
        let s = shipped(&d, SET);
        let prefix = d.join("prefix");
        let files = install_files(&prefix, &s, false).unwrap();
        write_receipt(&prefix, &receipt(&s, files)).unwrap();
        assert!(uninstall(&prefix, "demo").unwrap().is_empty());
        assert!(!prefix.join("bin").exists() && !prefix.join("share").exists());
        assert!(prefix.is_dir(), "the prefix itself stays");
    }

    #[test]
    fn uninstall_leaves_a_modified_file_and_says_so() {
        let d = temp("modified");
        let s = shipped(&d, SET);
        let prefix = d.join("prefix");
        let files = install_files(&prefix, &s, false).unwrap();
        write_receipt(&prefix, &receipt(&s, files)).unwrap();
        std::fs::write(prefix.join("bin/demo"), "edited by me").unwrap();
        let w = uninstall(&prefix, "demo").unwrap();
        assert!(w.iter().any(|m| m.contains("bin/demo") && m.contains("changed")), "{w:?}");
        assert_eq!(std::fs::read_to_string(prefix.join("bin/demo")).unwrap(), "edited by me");
        assert!(!prefix.join("lib/libdemo.a").exists());
    }

    #[test]
    fn uninstall_never_follows_a_hostile_receipt() {
        let d = temp("hostile");
        let prefix = d.join("prefix");
        let victim = d.join("victim.txt");
        std::fs::write(&victim, "keep").unwrap();
        let s = shipped(&d, &[("bin/demo", "x", true)]);
        let r = receipt(&s, vec![InstalledFile { path: "../victim.txt".into(), sha256: crate::sha256::hex(b"keep") }]);
        std::fs::create_dir_all(&prefix).unwrap();
        write_receipt(&prefix, &r).unwrap();
        let w = uninstall(&prefix, "demo").unwrap();
        assert!(w.iter().any(|m| m.contains("unsafe")), "{w:?}");
        assert!(victim.exists());
    }

    #[test]
    fn uninstall_unknown_name_fails_and_names_with_path_characters_are_refused() {
        let d = temp("unknown");
        std::fs::create_dir_all(&d).unwrap();
        assert!(uninstall(&d, "nope").unwrap_err().contains("not installed"));
        for bad in ["../x", "a/b", ""] {
            assert!(uninstall(&d, bad).is_err(), "{bad:?}");
        }
    }
}
