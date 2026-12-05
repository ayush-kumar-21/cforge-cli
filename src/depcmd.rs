//! `cforge add`, `remove`, `lock`, `sync`, `update` and `tree`.
use crate::deps::{self, Cache, Policy};
use crate::flags::Profile;
use crate::lockfile::Lock;
use crate::manifest::{self, Dependency, Manifest, Source};
use std::path::Path;

/// The three ways to name a dependency, shown when `add` gets none.
pub const ADD_FORMS: &str = "cforge add <name> --git <url> (--tag <tag> | --rev <40-hex commit>)\n  \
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
    deps::lock(cache, &m, root, Some(std::slice::from_ref(&d.name)))?;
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

/// Reads `add`'s arguments: the dependency and whether it is a dev-dependency.
/// An `Err` is a usage error.
pub fn parse_add(args: &[String]) -> Result<(Dependency, bool), String> {
    let (mut name, mut git, mut tag, mut rev, mut url, mut sha, mut system, mut dev) =
        (None, None, None, None, None, None, false, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |what: &str| it.next().cloned().ok_or_else(|| format!("{a} needs a value ({what})"));
        match a.as_str() {
            "--git" => git = Some(value("a repository URL")?),
            "--tag" => tag = Some(value("a tag")?),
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
    let name = name.ok_or_else(|| format!("add needs a dependency name; {}", forms()))?;
    let source = match (git, url, system) {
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
            &["z"][..],
            &["z", "--url", "https://x.org/a.tgz"],
            &["z", "--git", "https://github.com/o/z"],
            &["z", "--system", "--url", "https://x.org/a.tgz", "--sha256", "ab"],
            &["--system"],
            &["z", "--bogus"],
            &["z", "--tag"],
        ] {
            let e = parse_add(&args(bad)).unwrap_err();
            assert!(e.contains("--system") || e.contains("unknown") || e.contains("needs a value"), "{bad:?}: {e}");
        }
        assert!(parse_add(&args(&["z"])).unwrap_err().contains("--git <url>"));
    }
}
