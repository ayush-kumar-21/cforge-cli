//! `cforge add`, `remove`, `lock`, `sync`, `update`, `tree` and `outdated`.
use crate::deps::index::{self, tag_version as parse_version};
use crate::deps::{self, Cache, Policy};
use crate::flags::Profile;
use crate::lockfile::Lock;
use crate::manifest::{self, Dependency, Manifest, Source};
use std::path::Path;

/// The three ways to name a dependency, shown when `add` gets none.
pub const ADD_FORMS: &str = "cforge add <name>[@<version>]        (from the index; see `cforge search`)\n  \
     cforge add <name> --git <url> (--tag <tag> | --rev <40-hex commit>)\n  \
     cforge add <name> --url <https url> --sha256 <hex>\n  \
     cforge add <name> --system\n  (add --dev to put it in [dev-dependencies])";

/// Adds `d` to the manifest and locks it. The manifest is written only after
/// the dependency was fetched and checked, so a failure changes nothing.
pub fn add(root: &Path, cache: &Cache, d: Dependency, dev: bool) -> Result<(), String> {
    let mut m = manifest::load(root)?;
    m.remove_dependency(&d.name); // adding again replaces
    m.add_dependency(dev, &d);
    m.dependencies()?;
    m.dev_dependencies()?;
    manifest::validate_dependencies(&m)?;
    let lock = deps::lock(cache, &m, root, Some(std::slice::from_ref(&d.name)))?;
    // `cforge add fmt` records what it found as `^<version>`, like cargo and uv.
    if let (Source::Index { req }, Some(l)) = (&d.source, lock.get(&d.name)) {
        if req == "*" {
            if let Some(v) = parse_version(&l.resolved) {
                let req = format!("^{}", v.iter().map(u64::to_string).collect::<Vec<_>>().join("."));
                m.add_dependency(dev, &Dependency { source: Source::Index { req }, ..d.clone() });
            }
        }
    }
    m.save(root)?;
    crate::platform::status(&format!(
        "Added {} to [{}]",
        d.name,
        if dev { "dev-dependencies" } else { "dependencies" }
    ));
    Ok(())
}

/// Removes a dependency from the manifest and the lock. The shared cache keeps its files.
pub fn remove(root: &Path, name: &str) -> Result<(), String> {
    let mut m = manifest::load(root)?;
    if !m.remove_dependency(name) {
        return Err(format!("no dependency named {name:?} in cforge.toml"));
    }
    m.save(root)?;
    let mut lock = crate::lockfile::load(root)?;
    if lock.remove(name) {
        lock.save(root)?;
    }
    crate::platform::status(&format!("Removed {name}"));
    Ok(())
}

/// Locks everything the lock does not cover yet.
pub fn lock(root: &Path, cache: &Cache) -> Result<(), String> {
    let m = manifest::load(root)?;
    deps::lock(cache, &m, root, None)?;
    crate::platform::status("cforge.lock is up to date");
    Ok(())
}

/// Refetches and relocks the named dependencies, or all of them.
pub fn update(root: &Path, cache: &Cache, names: &[String]) -> Result<(), String> {
    let m = manifest::load(root)?;
    let known: Vec<String> = m.dependencies()?.into_iter().chain(m.dev_dependencies()?).map(|d| d.name).collect();
    if let Some(n) = names.iter().find(|n| !known.contains(n)) {
        return Err(format!("no dependency named {n:?} in cforge.toml"));
    }
    deps::lock(cache, &m, root, Some(names))?;
    Ok(())
}

/// Fetches and builds every dependency for `mode`, tests' included, so a
/// later build has nothing left to do for them.
pub fn sync(root: &Path, cache: &Cache, mode: Profile, policy: Policy) -> Result<(), String> {
    let m = manifest::load(root)?;
    deps::prepare_build(cache, &m, root, mode, true, policy)?;
    crate::platform::status("Dependencies are fetched and built");
    Ok(())
}

/// `cforge vendor`: copies every locked library's archive (and the index recipe it was
/// built from) into `vendor/`, so the project builds with no network and no index. The
/// sha256 in `cforge.lock` is still checked against each file; commit the folder.
pub fn vendor(root: &Path, cache: &Cache, mode: Profile, policy: Policy) -> Result<(), String> {
    let m = manifest::load(root)?;
    deps::prepare_build(cache, &m, root, mode, true, policy)?;
    let lock = crate::lockfile::load(root)?;
    let dir = root.join("vendor");
    let (archives, recipes) = (dir.join("archives"), dir.join("index"));
    for d in [&archives, &recipes] {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let index = index::open(cache, false).ok();
    let (mut keep_a, mut keep_r) = (Vec::new(), Vec::new());
    for l in &lock.package {
        if l.hash == "system" {
            continue;
        }
        let from = cache.archives().join(&l.hash);
        let to = archives.join(&l.hash);
        if !to.is_file() {
            std::fs::copy(&from, &to).map_err(|e| format!("{} -> {}: {e}", from.display(), to.display()))?;
        }
        keep_a.push(l.hash.clone());
        if let Some(text) = index.as_ref().and_then(|i| i.raw(&l.name)) {
            std::fs::write(recipes.join(format!("{}.toml", l.name)), text)
                .map_err(|e| format!("{}: {e}", recipes.display()))?;
            keep_r.push(format!("{}.toml", l.name));
        }
    }
    // Leave nothing behind that the lock no longer lists.
    for (d, keep) in [(&archives, &keep_a), (&recipes, &keep_r)] {
        for e in std::fs::read_dir(d).map_err(|e| format!("{}: {e}", d.display()))?.flatten() {
            if !keep.contains(&e.file_name().to_string_lossy().into_owned()) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    crate::platform::status(&format!(
        "Vendored {} librar{} into vendor/ (commit it; builds now need no network)",
        keep_a.len(),
        if keep_a.len() == 1 { "y" } else { "ies" }
    ));
    Ok(())
}

fn describe(l: &crate::lockfile::Locked) -> String {
    if l.hash == "system" {
        "system".to_string()
    } else {
        format!("{} {} {}", l.source, l.resolved, &l.hash[..l.hash.len().min(8)])
    }
}

fn tree_lines(cache: &Cache, lock: &Lock, d: &Dependency, depth: usize, path: &mut Vec<String>, out: &mut Vec<String>) {
    let pad = "  ".repeat(depth);
    let Some(l) = lock.get(&d.name) else {
        let how = if depth > 1 { "sync" } else { "lock" };
        out.push(format!("{pad}{}  (not locked; run `cforge {how}`)", d.name));
        return;
    };
    out.push(format!("{pad}{}  {}", d.name, describe(l)));
    if d.source == Source::System || path.contains(&d.name) || depth >= 16 {
        return;
    }
    let dir = cache.sources().join(&l.hash);
    if !dir.join(".complete").is_file() {
        out.push(format!("{pad}  (not in the cache; run `cforge sync` to see what it needs)"));
        return;
    }
    if !dir.join("cforge.toml").is_file() {
        return;
    }
    let Ok(m) = manifest::load(&dir) else { return };
    path.push(d.name.clone());
    for t in m.dependencies().unwrap_or_default() {
        tree_lines(cache, lock, &t, depth + 1, path, out);
    }
    path.pop();
}

/// The project and its dependencies, transitive ones indented.
pub fn tree(root: &Path, cache: &Cache) -> Result<String, String> {
    let m: Manifest = manifest::load(root)?;
    let lock = crate::lockfile::load(root)?;
    let mut out = vec![format!("{} {}", m.project.name, m.project.version)];
    for (list, dev) in [(m.dependencies()?, false), (m.dev_dependencies()?, true)] {
        for d in list {
            let mut lines = Vec::new();
            tree_lines(cache, &lock, &d, 1, &mut Vec::new(), &mut lines);
            if dev {
                lines[0].push_str("  (dev)");
            }
            out.extend(lines);
        }
    }
    Ok(out.join("\n"))
}

/// The newest release tag in `git ls-remote --tags` output.
fn newest_tag(ls_remote: &str) -> Option<String> {
    ls_remote
        .lines()
        .filter_map(|l| l.split('\t').nth(1)?.strip_prefix("refs/tags/"))
        .filter(|t| !t.ends_with("^{}"))
        .filter_map(|t| Some((parse_version(t)?, t.to_string())))
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, t)| t)
}

/// One line per tag-pinned git dependency: what it is at and what is newest.
fn outdated_lines(deps: &[Dependency], list_tags: &dyn Fn(&str) -> Result<String, String>) -> Vec<String> {
    let mut out = Vec::new();
    for d in deps {
        let Source::Git { url, tag: Some(tag), .. } = &d.source else { continue };
        let line = match list_tags(url).map(|o| newest_tag(&o)) {
            Err(e) => format!("{}  {tag}  (could not check: {e})", d.name),
            Ok(None) => format!("{}  {tag}  (no release tags found)", d.name),
            Ok(Some(latest)) => match (parse_version(tag), parse_version(&latest)) {
                (Some(a), Some(b)) if b > a => format!("{}  {tag} -> {latest}", d.name),
                (Some(_), Some(_)) => continue,
                _ => format!("{}  {tag}  (newest is {latest}; the current tag is not a version number)", d.name),
            },
        };
        out.push(line);
    }
    out
}

/// `git ls-remote --tags <url>`: https only, never asks for a password, and
/// nothing the repository contains is run.
fn git_tags(url: &str) -> Result<String, String> {
    manifest::check_transport(url)?;
    let out = std::process::Command::new("git")
        .args(["ls-remote", "--tags", "--refs", "--", url])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "https")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("git is needed to list tags: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("git failed").to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// One line per index library whose locked version is not the newest the index has.
fn index_outdated_lines(deps: &[Dependency], lock: &Lock, idx: &index::Index) -> Vec<String> {
    let mut out = Vec::new();
    for d in deps {
        let Source::Index { req } = &d.source else { continue };
        let Some(l) = lock.get(&d.name) else { continue };
        let Ok(Some(e)) = idx.get(&d.name) else { continue };
        let Some(have) = parse_version(&l.resolved) else { continue };
        let newest = &e.versions[0];
        if newest.0 > have && newest.0.iter().ne(have.iter()) {
            let note = if index::satisfies(req, &newest.1) {
                "`cforge update` takes it"
            } else {
                "outside the requirement; edit it to take it"
            };
            out.push(format!("{}  {} -> {}  ({note})", d.name, l.resolved, e.latest()));
        }
    }
    out
}

/// `cforge search [text]`: library names and descriptions from the index. An
/// exact name also lists its versions.
pub fn search(cache: &Cache, query: &str) -> Result<String, String> {
    let idx = index::open(cache, false)?;
    let found = idx.search(query);
    if found.is_empty() {
        return Ok(format!("No library in the index matches {query:?}."));
    }
    let width = found.iter().map(|e| e.name.len()).max().unwrap_or(0);
    let mut out: Vec<String> =
        found.iter().map(|e| format!("{:<width$}  {:<8}  {}", e.name, e.latest(), e.description)).collect();
    if let [e] = found.as_slice().iter().filter(|e| e.name == query).collect::<Vec<_>>()[..] {
        let all: Vec<String> =
            e.versions.iter().map(|(v, _)| v.iter().map(u64::to_string).collect::<Vec<_>>().join(".")).collect();
        out.push(format!("\nversions: {}\nadd it:   cforge add {}", all.join(", "), e.name));
    }
    Ok(out.join("\n"))
}

/// `cforge outdated`: the project's own libraries that have a newer release
/// (tag-pinned git ones from their repository, index ones from the index).
/// Changes nothing; run `cforge add` again to take one.
pub fn outdated(root: &Path, cache: &Cache) -> Result<String, String> {
    let m: Manifest = manifest::load(root)?;
    let mut all = m.dependencies()?;
    all.extend(m.dev_dependencies()?);
    let mut lines = outdated_lines(&all, &git_tags);
    if all.iter().any(|d| matches!(d.source, Source::Index { .. })) {
        let idx = index::open(cache, true)?;
        lines.extend(index_outdated_lines(&all, &crate::lockfile::load(root)?, &idx));
    }
    Ok(if lines.is_empty() { "All tag-pinned libraries are up to date.".to_string() } else { lines.join("\n") })
}

/// Reads `add`'s arguments: the dependency and whether it is a dev-dependency.
/// An `Err` is a usage error.
pub fn parse_add(args: &[String]) -> Result<(Dependency, bool), String> {
    let (mut name, mut git, mut tag, mut rev, mut url, mut sha, mut system, mut dev, mut version) =
        (None, None, None, None, None, None, false, false, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |what: &str| it.next().cloned().ok_or_else(|| format!("{a} needs a value ({what})"));
        match a.as_str() {
            "--git" => git = Some(value("a repository URL")?),
            "--tag" => tag = Some(value("a tag")?),
            "--version" => version = Some(value("a version requirement such as ^1.2")?),
            "--rev" => rev = Some(value("a commit")?),
            "--url" => url = Some(value("an https URL")?),
            "--sha256" => sha = Some(value("the archive's SHA-256")?),
            "--system" => system = true,
            "--dev" => dev = true,
            o if o.starts_with('-') => return Err(format!("unknown option {o}")),
            o if name.is_none() => name = Some(o.to_string()),
            o => return Err(format!("unexpected argument {o:?}")),
        }
    }
    let forms = || format!("use one of:\n  {ADD_FORMS}");
    let name: String = name.ok_or_else(|| format!("add needs a dependency name; {}", forms()))?;
    let (name, at) = match name.split_once('@') {
        Some((n, r)) => (n.to_string(), Some(r.to_string())),
        None => (name, None),
    };
    let by_index = git.is_none() && url.is_none() && !system;
    if !by_index && (version.is_some() || at.is_some()) {
        return Err(format!(
            "a version requirement only goes with the index, not --git, --url or --system; {}",
            forms()
        ));
    }
    let source = match (git, url, system) {
        (None, None, false) => {
            if tag.is_some() || rev.is_some() || sha.is_some() {
                return Err(format!("--tag, --rev and --sha256 need --git or --url; {}", forms()));
            }
            let req = version.or(at).unwrap_or_else(|| "*".to_string());
            index::Req::parse(&req)?;
            Source::Index { req }
        }
        (Some(url), None, false) => {
            if tag.is_none() && rev.is_none() {
                return Err(format!("--git needs --tag or --rev (a branch name is not enough); {}", forms()));
            }
            Source::Git { url, tag, rev }
        }
        (None, Some(url), false) => {
            let sha256 = sha.ok_or_else(|| format!("--url needs --sha256; {}", forms()))?;
            Source::Url { url, sha256 }
        }
        (None, None, true) => Source::System,
        _ => return Err(format!("name exactly one source; {}", forms())),
    };
    Ok((Dependency { name, source, build: None }, dev))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deps::testserver::{tar_gz, Reply, Server};
    use crate::manifest::{Kind, Lang};
    use std::path::PathBuf;

    fn project(label: &str) -> (PathBuf, Cache) {
        let root = std::env::temp_dir().join(format!("cforge_depcmd_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Manifest::new("demo", Lang::C, Kind::Bin, None).save(&root).unwrap();
        (root.clone(), Cache::at(&root.join("cache")))
    }

    fn lib(server: &Server, name: &str, extra: &str) -> Dependency {
        let toml = format!("[project]\nname = \"{name}\"\nlanguage = \"c\"\nkind = \"lib\"\n{extra}");
        let bytes = tar_gz(&[("cforge.toml", toml.as_bytes()), ("src/x.c", b"int x(void){return 1;}\n")]);
        server.route(&format!("/{name}.tgz"), Reply::Body(bytes.clone()));
        Dependency {
            name: name.into(),
            source: Source::Url { url: server.url(&format!("/{name}.tgz")), sha256: crate::sha256::hex(&bytes) },
            build: None,
        }
    }

    #[test]
    fn add_edits_the_manifest_and_the_lock() {
        let s = Server::start();
        let (root, cache) = project("add");
        add(&root, &cache, lib(&s, "alib", ""), false).unwrap();
        let m = manifest::load(&root).unwrap();
        assert_eq!(m.dependencies().unwrap()[0].name, "alib");
        assert!(crate::lockfile::load(&root).unwrap().get("alib").is_some());
    }

    #[test]
    fn add_dev_goes_to_dev_dependencies() {
        let s = Server::start();
        let (root, cache) = project("dev");
        add(&root, &cache, lib(&s, "dlib", ""), true).unwrap();
        let m = manifest::load(&root).unwrap();
        assert!(m.dependencies().unwrap().is_empty());
        assert_eq!(m.dev_dependencies().unwrap()[0].name, "dlib");
    }

    #[test]
    fn a_failed_add_changes_nothing() {
        let s = Server::start();
        let (root, cache) = project("fail");
        let mut d = lib(&s, "alib", "");
        let Source::Url { url, .. } = &d.source else { unreachable!() };
        d.source = Source::Url { url: url.clone(), sha256: "0".repeat(64) };
        let e = add(&root, &cache, d, false).unwrap_err();
        assert!(e.contains("alib"), "{e}");
        assert!(manifest::load(&root).unwrap().dependencies().unwrap().is_empty());
        assert!(!root.join("cforge.lock").exists() || crate::lockfile::load(&root).unwrap().package.is_empty());
    }

    #[test]
    fn add_rejects_http_to_a_remote_host_and_a_project_named_dependency() {
        let (root, cache) = project("bad");
        let remote = Dependency {
            name: "x".into(),
            source: Source::Url { url: "http://example.com/x.tgz".into(), sha256: "0".repeat(64) },
            build: None,
        };
        assert!(add(&root, &cache, remote, false).unwrap_err().contains("https"));
        let same = Dependency { name: "demo".into(), source: Source::System, build: None };
        assert!(add(&root, &cache, same, false).unwrap_err().contains("same name as the project"));
    }

    #[test]
    fn remove_deletes_manifest_and_lock_entries_and_unknown_names_fail() {
        let s = Server::start();
        let (root, cache) = project("rm");
        add(&root, &cache, lib(&s, "alib", ""), false).unwrap();
        remove(&root, "alib").unwrap();
        assert!(manifest::load(&root).unwrap().dependencies().unwrap().is_empty());
        assert!(crate::lockfile::load(&root).unwrap().get("alib").is_none());
        assert!(remove(&root, "alib").unwrap_err().contains("alib"));
    }

    #[test]
    fn lock_after_a_manual_edit_fetches_the_new_dependency() {
        let s = Server::start();
        let (root, cache) = project("lock");
        let mut m = manifest::load(&root).unwrap();
        m.add_dependency(false, &lib(&s, "alib", ""));
        m.save(&root).unwrap();
        lock(&root, &cache).unwrap();
        assert!(crate::lockfile::load(&root).unwrap().get("alib").is_some());
    }

    #[test]
    fn update_follows_a_moved_tag_and_unknown_names_fail() {
        let s = Server::start();
        s.route("/o/a/archive/refs/tags/1.tar.gz", Reply::Body(tar_gz(&[("f.c", b"old")])));
        let (root, mut cache) = project("upd");
        cache.github_base = Some(format!("http://127.0.0.1:{}", s.port));
        let d = Dependency {
            name: "a".into(),
            source: Source::Git { url: "https://github.com/o/a".into(), tag: Some("1".into()), rev: None },
            build: None,
        };
        add(&root, &cache, d, false).unwrap();
        let first = crate::lockfile::load(&root).unwrap().get("a").unwrap().hash.clone();
        s.route("/o/a/archive/refs/tags/1.tar.gz", Reply::Body(tar_gz(&[("f.c", b"moved")])));
        update(&root, &cache, &[]).unwrap();
        assert_ne!(crate::lockfile::load(&root).unwrap().get("a").unwrap().hash, first);
        assert!(update(&root, &cache, &["nope".into()]).unwrap_err().contains("nope"));
    }

    #[test]
    fn tree_lists_transitive_dependencies_indented() {
        let s = Server::start();
        let (root, cache) = project("tree");
        let low = lib(&s, "low", "");
        let Source::Url { url, sha256 } = &low.source else { unreachable!() };
        let mid = lib(&s, "mid", &format!("[dependencies]\nlow = {{ url = \"{url}\", sha256 = \"{sha256}\" }}\n"));
        let mut m = manifest::load(&root).unwrap();
        m.add_dependency(false, &mid);
        m.save(&root).unwrap();
        lock(&root, &cache).unwrap();
        let before = tree(&root, &cache).unwrap();
        assert!(before.contains("\n  mid  "), "{before}");
        assert!(before.contains("\n    low  (not locked; run `cforge sync`)"), "{before}");
        if crate::platform::command_exists("cc") && crate::platform::command_exists("ar") {
            sync(&root, &cache, Profile::Debug, Policy::Update).unwrap();
            let after = tree(&root, &cache).unwrap();
            assert!(after.contains("\n    low  "), "{after}");
            assert!(!after.contains("not locked"), "{after}");
        }
    }

    /// A project whose index has `alib` at `versions`, each version served from a test server.
    fn indexed(label: &str, versions: &[&str]) -> (PathBuf, Cache, Server) {
        let s = Server::start();
        let (root, mut cache) = project(label);
        cache.github_base = Some(format!("http://127.0.0.1:{}", s.port));
        for v in versions {
            let toml = "[project]\nname = \"alib\"\nlanguage = \"c\"\nkind = \"lib\"\n";
            let bytes = tar_gz(&[
                ("cforge.toml", toml.as_bytes()),
                ("src/x.c", format!("int x(void){{return {};}}\n", v.len()).as_bytes()),
            ]);
            s.route(&format!("/o/alib/archive/refs/tags/v{v}.tar.gz"), Reply::Body(bytes));
        }
        let idx = root.join("idx");
        cache.index = Some(idx.to_string_lossy().into_owned());
        set_index(&idx, versions);
        (root, cache, s)
    }

    fn set_index(idx: &Path, versions: &[&str]) {
        std::fs::create_dir_all(idx).unwrap();
        let rows: String = versions.iter().map(|v| format!("\"{v}\" = \"v{v}\"\n")).collect();
        std::fs::write(
            idx.join("alib.toml"),
            format!("description = \"a test library\"\ngit = \"https://github.com/o/alib\"\n[versions]\n{rows}"),
        )
        .unwrap();
    }

    fn by_name(spec: &str) -> Dependency {
        parse_add(&args(&[spec])).unwrap().0
    }

    fn locked_tag(root: &Path) -> String {
        crate::lockfile::load(root).unwrap().get("alib").unwrap().resolved.clone()
    }

    #[test]
    fn adding_by_name_takes_the_newest_version_and_records_a_caret_requirement() {
        let (root, cache, _s) = indexed("byname", &["1.0", "2.0"]);
        add(&root, &cache, by_name("alib"), false).unwrap();
        assert_eq!(locked_tag(&root), "v2.0");
        assert_eq!(
            manifest::load(&root).unwrap().dependencies().unwrap()[0].source,
            Source::Index { req: "^2.0".into() }
        );
    }

    #[test]
    fn adding_with_a_range_takes_the_newest_version_inside_it() {
        let (root, cache, _s) = indexed("range", &["1.0", "1.5", "2.0"]);
        add(&root, &cache, by_name("alib@^1"), false).unwrap();
        assert_eq!(locked_tag(&root), "v1.5");
        assert_eq!(
            manifest::load(&root).unwrap().dependencies().unwrap()[0].source,
            Source::Index { req: "^1".into() }
        );
        let e = add(&root, &cache, by_name("alib@^3"), false).unwrap_err();
        assert!(e.contains("2.0") && e.contains("^3"), "{e}");
        assert_eq!(locked_tag(&root), "v1.5", "a failed add changes nothing");
    }

    #[test]
    fn the_lock_holds_a_version_until_update_moves_it_within_the_range() {
        let (root, cache, s) = indexed("pin", &["2.0"]);
        add(&root, &cache, by_name("alib"), false).unwrap();
        let bytes = tar_gz(&[
            ("cforge.toml", b"[project]\nname = \"alib\"\nlanguage = \"c\"\nkind = \"lib\"\n"),
            ("src/x.c", b"int x(void){return 9;}\n"),
        ]);
        s.route("/o/alib/archive/refs/tags/v2.1.tar.gz", Reply::Body(bytes));
        set_index(&root.join("idx"), &["2.0", "2.1"]);
        lock(&root, &cache).unwrap();
        assert_eq!(locked_tag(&root), "v2.0", "lock alone keeps the pinned version");
        update(&root, &cache, &["alib".into()]).unwrap();
        assert_eq!(locked_tag(&root), "v2.1");
        // Tightening the requirement past the lock relocks to a version that fits.
        let mut m = manifest::load(&root).unwrap();
        m.add_dependency(
            false,
            &Dependency { name: "alib".into(), source: Source::Index { req: "<2.1".into() }, build: None },
        );
        m.save(&root).unwrap();
        lock(&root, &cache).unwrap();
        assert_eq!(locked_tag(&root), "v2.0");
    }

    #[test]
    fn outdated_reports_index_libraries_and_whether_the_requirement_allows_the_new_version() {
        let (root, cache, s) = indexed("outd", &["1.0"]);
        add(&root, &cache, by_name("alib"), false).unwrap();
        assert_eq!(outdated(&root, &cache).unwrap(), "All tag-pinned libraries are up to date.");
        s.route("/o/alib/archive/refs/tags/v2.0.tar.gz", Reply::Body(tar_gz(&[("f.c", b"x")])));
        set_index(&root.join("idx"), &["1.0", "2.0"]);
        let out = outdated(&root, &cache).unwrap();
        assert!(out.contains("alib  v1.0 -> 2.0") && out.contains("outside the requirement"), "{out}");
    }

    #[test]
    fn search_lists_matches_and_the_versions_of_an_exact_name() {
        let (_root, cache, _s) = indexed("srch", &["1.0", "2.0"]);
        assert!(search(&cache, "test lib").unwrap().contains("alib"));
        let one = search(&cache, "alib").unwrap();
        assert!(one.contains("2.0, 1.0") && one.contains("cforge add alib"), "{one}");
        assert!(search(&cache, "zzz").unwrap().contains("No library"));
    }

    #[test]
    fn a_locked_index_library_builds_without_the_index_or_the_network() {
        let (root, cache, s) = indexed("frozen", &["1.0"]);
        add(&root, &cache, by_name("alib"), false).unwrap();
        s.stop();
        std::fs::remove_dir_all(root.join("idx")).unwrap();
        lock(&root, &cache).unwrap(); // covered by the lock: nothing to ask
        let mut offline = cache.clone();
        offline.offline = true;
        offline.index = Some(root.join("gone").to_string_lossy().into_owned());
        let l = crate::lockfile::load(&root).unwrap();
        let d = index::concretize(&offline, &by_name("alib@^1"), &l, false).unwrap();
        assert!(matches!(d.source, Source::Git { tag: Some(ref t), .. } if t == "v1.0"), "{d:?}");
    }

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn add_arguments_make_one_dependency_or_a_usage_error_showing_the_forms() {
        let (d, dev) = parse_add(&args(&["z", "--git", "https://github.com/o/z", "--tag", "1.0", "--dev"])).unwrap();
        assert!(dev && d.name == "z");
        assert!(matches!(d.source, Source::Git { tag: Some(ref t), rev: None, .. } if t == "1.0"));
        let (d, _) = parse_add(&args(&["m", "--system"])).unwrap();
        assert_eq!(d.source, Source::System);
        for bad in [
            &["z", "--tag", "1.0"][..],
            &["z@^1", "--system"],
            &["z@oops"],
            &["z", "--url", "https://x.org/a.tgz"],
            &["z", "--git", "https://github.com/o/z"],
            &["z", "--system", "--url", "https://x.org/a.tgz", "--sha256", "ab"],
            &["--system"],
            &["z", "--bogus"],
            &["z", "--tag"],
        ] {
            let e = parse_add(&args(bad)).unwrap_err();
            assert!(
                e.contains("--system")
                    || e.contains("unknown")
                    || e.contains("needs a value")
                    || e.contains("version requirement"),
                "{bad:?}: {e}"
            );
        }
        assert!(parse_add(&args(&["--system"])).unwrap_err().contains("--git <url>"));
        let (d, _) = parse_add(&args(&["fmt@^10"])).unwrap();
        assert_eq!((d.name.as_str(), d.source), ("fmt", Source::Index { req: "^10".into() }));
        let (d, _) = parse_add(&args(&["fmt", "--version", ">=9, <11"])).unwrap();
        assert_eq!(d.source, Source::Index { req: ">=9, <11".into() });
        assert_eq!(parse_add(&args(&["fmt"])).unwrap().0.source, Source::Index { req: "*".into() });
    }

    #[test]
    fn versions_parse_from_common_tag_shapes_and_skip_prereleases() {
        assert_eq!(parse_version("v1.2.3"), Some(vec![1, 2, 3]));
        assert_eq!(parse_version("release-2.10"), Some(vec![2, 10]));
        assert_eq!(parse_version("1.0.0-rc1"), None);
        assert_eq!(parse_version("nightly"), None);
        assert_eq!(parse_version("v1.x"), None);
    }

    #[test]
    fn the_newest_tag_compares_numbers_not_text() {
        let out = "aaa\trefs/tags/v1.9.0\nbbb\trefs/tags/v1.10.0\nccc\trefs/tags/v2.0.0-beta1\nddd\trefs/tags/junk\n";
        assert_eq!(newest_tag(out).as_deref(), Some("v1.10.0"));
        assert_eq!(newest_tag("nothing"), None);
    }

    #[test]
    fn outdated_reports_only_newer_tag_pinned_git_libraries() {
        let git = |name: &str, tag: Option<&str>| Dependency {
            name: name.into(),
            source: Source::Git { url: "https://example.com/a/b".into(), tag: tag.map(String::from), rev: None },
            build: None,
        };
        let url = Dependency {
            name: "u".into(),
            source: Source::Url { url: "https://x/y.tgz".into(), sha256: "0".repeat(64) },
            build: None,
        };
        let lister = |_: &str| Ok("a\trefs/tags/v1.10.0\nb\trefs/tags/v1.2.0\n".to_string());
        let lines = outdated_lines(&[git("old", Some("v1.2.0")), git("same", Some("v1.10.0")), url], &lister);
        assert_eq!(lines, ["old  v1.2.0 -> v1.10.0"]);
        let down = |_: &str| Err("offline".to_string());
        let lines = outdated_lines(&[git("a", Some("v1.0.0"))], &down);
        assert!(lines[0].contains("could not check: offline"), "{lines:?}");
        assert!(outdated_lines(&[git("pinned", None)], &lister).is_empty(), "rev-pinned is skipped");
    }
}
