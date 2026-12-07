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
    /// Folders (relative to the prefix, with `/`) that installing this file
    /// created, so uninstall removes those and never one that was already there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dirs: Vec<String>,
}

/// Held while a prefix is being changed, so two installs or uninstalls into
/// it cannot interleave their file and receipt writes.
pub struct PrefixLock(PathBuf);

impl PrefixLock {
    pub fn acquire(prefix: &Path) -> Result<PrefixLock, String> {
        std::fs::create_dir_all(prefix).map_err(|e| format!("{}: {e}", prefix.display()))?;
        let path = prefix.join(".cforge.lock");
        for _ in 0..2 {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut f) => {
                    use std::io::Write;
                    let _ = write!(f, "{}", std::process::id());
                    return Ok(PrefixLock(path));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    // A lock this old belongs to a run that died.
                    let stale = std::fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age > std::time::Duration::from_secs(600));
                    if !stale {
                        return Err(format!(
                            "another cforge is installing into {} (if none is running, delete {})",
                            prefix.display(),
                            path.display()
                        ));
                    }
                    let _ = std::fs::remove_file(&path);
                }
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        Err(format!("could not lock {}", prefix.display()))
    }
}

impl Drop for PrefixLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// `dir` and the folders above it (up to `prefix`) that do not exist yet,
/// as receipt paths.
fn missing_dirs(prefix: &Path, dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut d = dir;
    while d != prefix && !d.exists() {
        if let Ok(rel) = d.strip_prefix(prefix) {
            out.push(rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"));
        }
        match d.parent() {
            Some(p) => d = p,
            None => break,
        }
    }
    out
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
    if let Some(link) = linked_component(prefix, &path) {
        return Err(format!("{} is a link; refusing to read the receipt through it", link.display()));
    }
    match std::fs::read_to_string(&path) {
        Ok(t) => toml::from_str(&t).map(Some).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Writes through a fresh temporary file and renames it into place, so a link
/// at either name is replaced, never followed.
pub(crate) fn write_atomic(path: &Path, data: &[u8], exec: bool) -> Result<(), String> {
    let tmp = path.with_file_name(format!(
        "{}.cforge-tmp-{}",
        path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(),
        std::process::id()
    ));
    let result = (|| {
        // create_new: a link already sitting at the temporary name is an error, not followed
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::io::Write::write_all(&mut f, data).map_err(|e| format!("{}: {e}", tmp.display()))?;
        drop(f);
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
    // Not under the prefix at all counts as unsafe too.
    let Ok(rel) = dest.strip_prefix(prefix) else { return Some(dest.to_path_buf()) };
    let mut cur = prefix.to_path_buf();
    for c in rel.components() {
        cur.push(c);
        if std::fs::symlink_metadata(&cur).is_ok_and(|m| m.file_type().is_symlink()) {
            return Some(cur);
        }
    }
    None
}

/// A receipt path is plain `/`-separated names: no `..`, `.`, empty parts,
/// back-slashes, drive letters or absolute paths, whatever the platform.
fn safe_receipt_path(p: &str) -> bool {
    !p.is_empty()
        && !p.contains(['\\', ':', '\0'])
        && p.split('/').all(|c| !c.is_empty() && c != "." && c != "..")
        && Path::new(p).components().all(|c| matches!(c, std::path::Component::Normal(_)))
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
        if !safe_receipt_path(&to) {
            return Err(format!("{to:?} is not a plain relative path; refusing to install it"));
        }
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
    let mut made: Vec<String> = Vec::new();
    for (disk, to, dest, exec) in plan {
        let step = (|| {
            // Checked again right before writing: the checks above ran earlier.
            if let Some(link) = linked_component(&prefix, &dest) {
                return Err(format!("{} is a link; refusing to install through it", link.display()));
            }
            if std::fs::symlink_metadata(&dest).is_ok() && !owned.contains(&to) && !force {
                return Err(format!("{} appeared since the check; not replacing it", dest.display()));
            }
            let data = std::fs::read(disk).map_err(|e| format!("{}: {e}", disk.display()))?;
            let mut dirs = Vec::new();
            if let Some(dir) = dest.parent() {
                dirs = missing_dirs(&prefix, dir);
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
                made.extend(dirs.iter().cloned());
            }
            let existed = dest.exists();
            write_atomic(&dest, &data, exec)?;
            if !existed {
                created.push(dest.clone());
            }
            Ok::<_, String>(InstalledFile { path: to, sha256: crate::sha256::hex(&data), dirs })
        })();
        match step {
            Ok(f) => done.push(f),
            Err(e) => {
                for c in &created {
                    let _ = std::fs::remove_file(c);
                }
                // Deepest first; only if empty, so nothing else is touched.
                made.sort_by_key(|d| std::cmp::Reverse(d.len()));
                for d in &made {
                    let _ = std::fs::remove_dir(prefix.join(d));
                }
                return Err(e);
            }
        }
    }
    // Files an earlier install put there that this one no longer ships: remove
    // them if they are still as installed, so uninstall stays exact.
    if let Ok(Some(old)) = load_receipt(&prefix, &s.name) {
        // Folders an earlier install made are still this program's to clean up.
        if let Some(first) = done.first_mut() {
            for d in old.files.iter().flat_map(|f| f.dirs.iter()) {
                if !first.dirs.contains(d) {
                    first.dirs.push(d.clone());
                }
            }
        }
        for f in old.files.iter().filter(|f| !done.iter().any(|d| d.path == f.path)) {
            let path = prefix.join(&f.path);
            if safe_receipt_path(&f.path)
                && linked_component(&prefix, &path).is_none()
                && std::fs::read(&path).is_ok_and(|b| crate::sha256::hex(&b) == f.sha256)
            {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    Ok(done)
}

pub fn write_receipt(prefix: &Path, r: &Receipt) -> Result<(), String> {
    let path = receipt_path(prefix, &r.name)?;
    if let Some(link) = linked_component(prefix, &path) {
        return Err(format!("{} is a link; refusing to write the receipt through it", link.display()));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    if let Ok(Some(old)) = load_receipt(prefix, &r.name) {
        if old.source != r.source {
            eprintln!(
                "warning: replaced {} {} that came from {} with one from {}",
                r.name, old.version, old.source, r.source
            );
        }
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
    // Only folders the install made are removed, and only when empty.
    let made: std::collections::HashSet<PathBuf> =
        r.files.iter().flat_map(|f| &f.dirs).filter(|d| safe_receipt_path(d)).map(|d| prefix.join(d)).collect();
    for f in &r.files {
        let path = prefix.join(&f.path);
        if !safe_receipt_path(&f.path) || linked_component(&prefix, &path).is_some() {
            warnings.push(format!("left {} alone: the receipt names an unsafe path", f.path));
            continue;
        }
        match std::fs::read(&path) {
            Ok(data) if crate::sha256::hex(&data) == f.sha256 => {
                std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            }
            Ok(_) => warnings.push(format!("left {} alone: it changed since it was installed", f.path)),
            Err(_) => warnings.push(format!("{} was already gone", f.path)),
        }
    }
    let rp = receipt_path(&prefix, name)?;
    std::fs::remove_file(&rp).map_err(|e| format!("{}: {e}", rp.display()))?;
    // The receipt folders are cforge's own; `share` itself may be someone else's.
    let keep = prefix.join("share");
    let mut dir = rp.parent().map(Path::to_path_buf);
    while let Some(d) = dir {
        if d == prefix || d == keep || std::fs::remove_dir(&d).is_err() {
            break;
        }
        dir = d.parent().map(Path::to_path_buf);
    }
    // Deepest first, so a folder goes only after what was inside it (the
    // receipt folders above are already gone).
    let mut made: Vec<PathBuf> = made.into_iter().filter(|d| linked_component(&prefix, d).is_none()).collect();
    made.sort_by_key(|d| std::cmp::Reverse(d.as_os_str().len()));
    for d in made {
        let _ = std::fs::remove_dir(d);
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

/// Builds and installs a program from a GitHub tag/commit or a hashed https
/// archive. Everything stage 2 checks for libraries is checked here too; the
/// downloaded project's own libraries are never "named by the person".
pub fn install_source(
    cache: &crate::deps::Cache,
    prefix: &Path,
    source: crate::manifest::Source,
    bin: Option<&str>,
    force: bool,
) -> Result<Receipt, String> {
    use crate::manifest::{Dependency, Kind, Source};
    let d = Dependency { name: "program".into(), source: source.clone(), build: None };
    let mut lock = crate::lockfile::Lock::empty();
    let fetched = crate::deps::resolve_one(cache, &d, &mut lock, false, true)?;
    let hash = fetched.locked.hash.clone();
    let mut m = crate::manifest::load(&fetched.dir).map_err(|e| format!("the downloaded project: {e}"))?;
    if m.project.kind != Kind::Bin {
        return Err(format!(
            "{} is a library, not a program; use `cforge add` to use it from a project",
            m.project.name
        ));
    }
    // The downloaded project's own compiler pin is never honoured.
    m.toolchain = crate::manifest::Toolchain::default();
    crate::platform::status(&format!("Installing {} {} (sha256 {hash})", m.project.name, m.project.version));
    // Its own lock file, if it ships one, pins its libraries.
    let mut lock = crate::lockfile::load(&fetched.dir).unwrap_or_else(|_| crate::lockfile::Lock::empty());
    let mut untrusted = cache.clone();
    untrusted.untrusted_root = true;
    let libs = crate::deps::build::build_all(&untrusted, &m, crate::flags::Profile::Release, false, &mut lock)?;
    let plan = crate::deps::build::build_program(&fetched.dir, &hash, &mut m, libs)?;
    let mut s = crate::package::shipped(&fetched.dir, &m, crate::flags::Profile::Release, &plan)?;
    if let Some(b) = bin {
        let want = format!("bin/{b}{}", std::env::consts::EXE_SUFFIX);
        if !s.files.iter().any(|f| f.1 == want) {
            let have: Vec<&str> = s.files.iter().filter_map(|f| f.1.strip_prefix("bin/")).collect();
            return Err(format!("no program named {b:?}; it has: {}", have.join(", ")));
        }
        s.files.retain(|f| !f.1.starts_with("bin/") || f.1 == want);
    }
    let _lock = PrefixLock::acquire(prefix)?;
    let files = install_files(prefix, &s, force)?;
    let (shown, resolved) = match &source {
        Source::Git { url, tag, rev } => (url.clone(), tag.clone().or_else(|| rev.clone()).unwrap_or_default()),
        Source::Url { url, .. } => (crate::deps::fetch::display_url(url), crate::deps::fetch::display_url(url)),
        Source::System | Source::Index { .. } => unreachable!(),
    };
    let r = Receipt { name: s.name, version: s.version, source: shown, resolved, hash, files };
    write_receipt(prefix, &r)?;
    Ok(r)
}

/// `cforge install [--prefix <dir>] [--force]`, or with `--git`/`--url`
/// `[--bin <name>]`: a program from source.
pub fn install_project(args: &[String]) -> Result<(), String> {
    let mut args = args.to_vec();
    let force = flag(&mut args, "--force");
    let prefix = prefix_arg(&mut args)?;
    if args.iter().any(|a| a == "--git" || a == "--url") {
        let mut bin = None;
        if let Some(i) = args.iter().position(|a| a == "--bin") {
            bin = Some(args.get(i + 1).cloned().ok_or("--bin needs a program name")?);
            args.drain(i..=i + 1);
        }
        let mut forms = vec!["_".to_string()];
        forms.extend(args);
        let (dep, dev) = crate::depcmd::parse_add(&forms)?;
        if dev {
            return Err("--dev only applies to `cforge add`".into());
        }
        let mut cache = crate::deps::Cache::standard();
        cache.offline = crate::deps::Policy::from_flags() == crate::deps::Policy::Frozen;
        if crate::flags::get().dry_run {
            println!("+ install {:?} under {}", dep.source, prefix.display());
            return Ok(());
        }
        crate::toolchain::ensure_compiler_selected();
        let r = install_source(&cache, &prefix, dep.source, bin.as_deref(), force)?;
        crate::platform::status(&format!(
            "Installed {} {} ({} files) under {}",
            r.name,
            r.version,
            r.files.len(),
            prefix.display()
        ));
        return Ok(());
    }
    if let Some(extra) = args.first() {
        return Err(format!("unexpected argument {extra:?}"));
    }
    let root = std::env::current_dir().map_err(|e| e.to_string())?;
    let m = crate::manifest::load(&root)?;
    let f = crate::flags::get();
    let mode = f.profile.unwrap_or(crate::flags::Profile::Release);
    let opts = crate::engine::plan::Options {
        mode,
        standard: f.std.clone(),
        tests: false,
        benches: false,
        compile_only: false,
    };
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
    let _lock = PrefixLock::acquire(&prefix)?;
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
    let _lock = if prefix.is_dir() { Some(PrefixLock::acquire(&prefix)?) } else { None };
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
    fn two_installs_cannot_hold_a_prefix_at_once_and_the_lock_is_released() {
        let d = temp("lock");
        let first = PrefixLock::acquire(&d).unwrap();
        let e = PrefixLock::acquire(&d).map(|_| ()).unwrap_err();
        assert!(e.contains("another cforge"), "{e}");
        drop(first);
        assert!(PrefixLock::acquire(&d).is_ok());
    }

    #[test]
    fn uninstall_removes_the_folders_install_made_but_not_ones_that_were_already_there() {
        let d = temp("dirs");
        let s = shipped(&d, SET);
        let prefix = d.join("prefix");
        std::fs::create_dir_all(prefix.join("include")).unwrap(); // the user's own, empty
        let files = install_files(&prefix, &s, false).unwrap();
        write_receipt(&prefix, &receipt(&s, files)).unwrap();
        assert!(prefix.join("include/demo/d.h").is_file());
        uninstall(&prefix, "demo").unwrap();
        assert!(prefix.join("include").is_dir(), "a folder that was there before stays");
        assert!(!prefix.join("include/demo").exists() && !prefix.join("lib").exists() && !prefix.join("bin").exists());
    }

    #[test]
    fn a_reinstall_keeps_track_of_the_folders_the_first_install_made() {
        let d = temp("dirs2");
        let s = shipped(&d, SET);
        let prefix = d.join("prefix");
        for _ in 0..2 {
            let files = install_files(&prefix, &s, false).unwrap();
            write_receipt(&prefix, &receipt(&s, files)).unwrap();
        }
        uninstall(&prefix, "demo").unwrap();
        assert!(!prefix.join("lib").exists() && !prefix.join("include").exists());
    }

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
        let r = receipt(
            &s,
            vec![InstalledFile { path: "../victim.txt".into(), sha256: crate::sha256::hex(b"keep"), dirs: vec![] }],
        );
        std::fs::create_dir_all(&prefix).unwrap();
        write_receipt(&prefix, &r).unwrap();
        let w = uninstall(&prefix, "demo").unwrap();
        assert!(w.iter().any(|m| m.contains("unsafe")), "{w:?}");
        assert!(victim.exists());
    }

    #[test]
    fn reinstalling_removes_files_the_new_build_no_longer_ships() {
        let d = temp("orphans");
        let prefix = d.join("prefix");
        let both = shipped(&d, &[("bin/demo", "a", true), ("bin/tool", "b", true)]);
        let files = install_files(&prefix, &both, false).unwrap();
        write_receipt(&prefix, &receipt(&both, files)).unwrap();
        let one = shipped(&d, &[("bin/demo", "a", true)]);
        let files = install_files(&prefix, &one, false).unwrap();
        write_receipt(&prefix, &receipt(&one, files)).unwrap();
        assert!(!prefix.join("bin/tool").exists(), "no longer shipped, so removed");
        // a file the user changed in the meantime is kept
        let files = install_files(&prefix, &both, false).unwrap();
        write_receipt(&prefix, &receipt(&both, files)).unwrap();
        std::fs::write(prefix.join("bin/tool"), "mine now").unwrap();
        let files = install_files(&prefix, &one, false).unwrap();
        write_receipt(&prefix, &receipt(&one, files)).unwrap();
        assert_eq!(std::fs::read_to_string(prefix.join("bin/tool")).unwrap(), "mine now");
    }

    #[cfg(unix)]
    #[test]
    fn the_receipt_is_never_written_or_removed_through_a_link() {
        let d = temp("receiptlink");
        let outside = d.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let prefix = d.join("prefix");
        std::fs::create_dir_all(&prefix).unwrap();
        std::os::unix::fs::symlink(&outside, prefix.join("share")).unwrap();
        let s = shipped(&d, &[("bin/demo", "a", true)]);
        let r = receipt(&s, vec![]);
        assert!(write_receipt(&prefix, &r).unwrap_err().contains("link"));
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        assert!(load_receipt(&prefix, "demo").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_planted_temp_file_link_is_not_followed() {
        let d = temp("tmplink");
        let victim = d.join("victim");
        std::fs::write(&victim, "keep").unwrap();
        let target = d.join("out/file");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let tmp = target.with_file_name(format!("file.cforge-tmp-{}", std::process::id()));
        std::os::unix::fs::symlink(&victim, &tmp).unwrap();
        assert!(write_atomic(&target, b"new", false).is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
    }

    #[test]
    fn install_refuses_a_shipped_name_that_is_not_a_plain_path() {
        let d = temp("oddname");
        let s = shipped(&d, &[("bin/a\\..\\b", "x", false)]);
        let e = install_files(&d.join("prefix"), &s, false).map(|_| ()).unwrap_err();
        assert!(e.contains("plain relative path"), "{e}");
    }

    #[test]
    fn receipt_paths_with_odd_separators_or_drive_letters_are_unsafe() {
        for bad in ["..\\x", "a\\b", "C:/x", "/abs", "a//b", "./x", "a/../b", "", "a\0b", "x:y"] {
            assert!(!safe_receipt_path(bad), "{bad:?}");
        }
        for good in ["bin/demo", "share/doc/demo/LICENSE", "include/a.b/c.h"] {
            assert!(safe_receipt_path(good), "{good:?}");
        }
        assert!(linked_component(Path::new("/p"), Path::new("/elsewhere/x")).is_some(), "outside the prefix is unsafe");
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

    mod from_source {
        use super::*;
        use crate::deps::testserver::{tar_gz, Reply, Server};
        use crate::deps::Cache;
        use crate::manifest::Source;

        fn have_cc() -> bool {
            crate::platform::command_exists("cc") && crate::platform::command_exists("ar")
        }

        fn toml(name: &str, kind: &str, extra: &str) -> String {
            format!("[project]\nname = \"{name}\"\nlanguage = \"c\"\nkind = \"{kind}\"\n{extra}")
        }

        fn serve(s: &Server, path: &str, files: &[(&str, &str)]) -> Source {
            let bytes = tar_gz(&files.iter().map(|(n, c)| (*n, c.as_bytes())).collect::<Vec<_>>());
            s.route(path, Reply::Body(bytes.clone()));
            Source::Url { url: s.url(path), sha256: crate::sha256::hex(&bytes) }
        }

        fn setup(label: &str) -> (PathBuf, Cache, PathBuf) {
            let d = temp(label);
            (d.clone(), Cache::at(&d.join("cache")), d.join("prefix"))
        }

        const MAIN: &str = "int main(void) { return 0; }\n";

        #[test]
        fn installs_a_program_from_a_url_archive_and_records_the_hash() {
            if !have_cc() {
                return;
            }
            let s = Server::start();
            let (_, cache, prefix) = setup("src_ok");
            let src = serve(
                &s,
                "/p.tgz",
                &[("cforge.toml", &toml("prog", "bin", "")), ("src/main.c", MAIN), ("LICENSE", "mit")],
            );
            let Source::Url { sha256, .. } = &src else { unreachable!() };
            let sha = sha256.clone();
            let r = install_source(&cache, &prefix, src, None, false).unwrap();
            assert_eq!(r.hash, sha);
            assert!(prefix.join(format!("bin/prog{}", std::env::consts::EXE_SUFFIX)).is_file());
            assert!(prefix.join("share/doc/prog/LICENSE").is_file());
            assert_eq!(load_receipt(&prefix, "prog").unwrap().unwrap(), r);
            uninstall(&prefix, "prog").unwrap();
            assert!(!prefix.join("bin").exists());
        }

        #[test]
        fn a_library_project_is_refused_with_a_hint_to_use_add() {
            let s = Server::start();
            let (_, cache, prefix) = setup("src_lib");
            let src = serve(&s, "/l.tgz", &[("cforge.toml", &toml("lib1", "lib", "")), ("src/l.c", "int l;\n")]);
            let e = install_source(&cache, &prefix, src, None, false).map(|_| ()).unwrap_err();
            assert!(e.contains("cforge add"), "{e}");
            assert!(!prefix.exists() || prefix.read_dir().unwrap().count() == 0);
        }

        #[test]
        fn a_wrong_sha256_is_refused_and_nothing_is_installed() {
            let s = Server::start();
            let (_, cache, prefix) = setup("src_sha");
            let Source::Url { url, .. } =
                serve(&s, "/p.tgz", &[("cforge.toml", &toml("prog", "bin", "")), ("src/main.c", MAIN)])
            else {
                unreachable!()
            };
            let e = install_source(&cache, &prefix, Source::Url { url, sha256: "0".repeat(64) }, None, false)
                .map(|_| ())
                .unwrap_err();
            assert!(e.contains("does not match"), "{e}");
            assert!(!prefix.exists());
        }

        #[test]
        fn its_toolchain_pin_is_ignored() {
            if !have_cc() {
                return;
            }
            let s = Server::start();
            let (_, cache, prefix) = setup("src_pin");
            let src = serve(
                &s,
                "/p.tgz",
                &[
                    ("cforge.toml", &toml("prog", "bin", "[toolchain]\nc = \"/nonexistent/evil-cc\"\n")),
                    ("src/main.c", MAIN),
                ],
            );
            install_source(&cache, &prefix, src, None, false).unwrap();
        }

        #[test]
        fn bin_selects_one_program_and_an_unknown_name_lists_the_choices() {
            if !have_cc() {
                return;
            }
            let s = Server::start();
            let (_, cache, prefix) = setup("src_bin");
            let src = serve(
                &s,
                "/p.tgz",
                &[("cforge.toml", &toml("prog", "bin", "")), ("src/main.c", MAIN), ("src/bin/other.c", MAIN)],
            );
            let e = install_source(&cache, &prefix, src.clone(), Some("nope"), false).map(|_| ()).unwrap_err();
            assert!(e.contains("prog") && e.contains("other"), "{e}");
            install_source(&cache, &prefix, src, Some("other"), false).unwrap();
            let exe = |n: &str| prefix.join(format!("bin/{n}{}", std::env::consts::EXE_SUFFIX));
            assert!(exe("other").is_file() && !exe("prog").exists());
        }

        #[test]
        fn a_dependency_of_the_program_on_an_internal_host_is_refused() {
            if !have_cc() {
                return;
            }
            let s = Server::start();
            let (_, mut cache, prefix) = setup("src_ssrf");
            cache.trust_all_hosts = false; // as in a real run
            let lib = serve(&s, "/low.tgz", &[("cforge.toml", &toml("low", "lib", "")), ("src/l.c", "int l;\n")]);
            let Source::Url { url, sha256 } = &lib else { unreachable!() };
            let extra = format!("[dependencies]\nlow = {{ url = \"{url}\", sha256 = \"{sha256}\" }}\n");
            let src = serve(&s, "/p.tgz", &[("cforge.toml", &toml("prog", "bin", &extra)), ("src/main.c", MAIN)]);
            let e = install_source(&cache, &prefix, src, None, false).map(|_| ()).unwrap_err();
            assert!(e.contains("internal address"), "{e}");
            assert!(!prefix.exists());
        }

        #[test]
        fn installing_twice_downloads_once() {
            if !have_cc() {
                return;
            }
            let s = Server::start();
            let (_, cache, prefix) = setup("src_twice");
            let src = serve(&s, "/p.tgz", &[("cforge.toml", &toml("prog", "bin", "")), ("src/main.c", MAIN)]);
            install_source(&cache, &prefix, src.clone(), None, false).unwrap();
            let hits = s.hits();
            install_source(&cache, &prefix, src, None, false).unwrap();
            assert_eq!(s.hits(), hits, "the second install uses the cache");
        }
    }
}
