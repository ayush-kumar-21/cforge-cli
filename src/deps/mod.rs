//! Libraries: fetch, verify, extract, build and cache dependency sources.
use crate::lockfile::{Lock, Locked};
use crate::manifest::{Dependency, Manifest, Source};
use std::path::{Path, PathBuf};

pub mod archive;
pub mod build;
pub mod fetch;
pub mod generate;
pub mod index;
pub mod system;
#[cfg(test)]
pub mod testserver;

/// Where downloaded and built libraries live, shared by every project.
#[derive(Clone)]
pub struct Cache {
    pub root: PathBuf,
    /// Replaces `https://github.com` when set; only tests use this.
    pub github_base: Option<String>,
    /// `--frozen`: nothing may be downloaded.
    pub offline: bool,
    /// Tests only: treat every dependency as named by the project itself, so
    /// local test servers can stand in for transitive ones.
    pub trust_all_hosts: bool,
    /// The root manifest was downloaded, not written by the person at the
    /// keyboard, so its dependencies are not "direct" either.
    pub untrusted_root: bool,
    /// Where the library index is fetched from; tests only (see `CFORGE_INDEX`).
    pub index: Option<String>,
    /// The project's `vendor/` folder (made by `cforge vendor`), when it has one:
    /// archives by hash and index recipes, used before the network.
    pub vendor: Option<PathBuf>,
}

/// What a build may do about `cforge.lock`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Policy {
    /// Bring the lock up to date, fetching what is missing.
    Update,
    /// Fail if the lock is out of date; never write it.
    Locked,
    /// `Locked`, and the network is never used.
    Frozen,
}

impl Policy {
    pub fn from_flags() -> Policy {
        let f = crate::flags::get();
        if f.frozen {
            Policy::Frozen
        } else if f.locked {
            Policy::Locked
        } else {
            Policy::Update
        }
    }
}

pub struct Fetched {
    pub dir: PathBuf,
    pub locked: Locked,
    /// The hash the lock had before, when this fetch changed it.
    pub previous: Option<String>,
}

pub fn cache_root() -> PathBuf {
    if let Some(p) = std::env::var_os("CFORGE_CACHE").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let home = crate::platform::home_dir();
    match crate::platform::os() {
        crate::platform::Os::Macos => home.join("Library/Caches/cforge"),
        crate::platform::Os::Windows => {
            std::env::var_os("LOCALAPPDATA").map_or_else(|| home.join("AppData/Local"), PathBuf::from).join("cforge")
        }
        _ => std::env::var_os("XDG_CACHE_HOME")
            .filter(|p| !p.is_empty())
            .map_or_else(|| home.join(".cache"), PathBuf::from)
            .join("cforge"),
    }
}

static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl Cache {
    pub fn standard() -> Cache {
        Cache {
            root: cache_root(),
            github_base: None,
            offline: false,
            trust_all_hosts: false,
            untrusted_root: false,
            index: None,
            vendor: None,
        }
    }

    /// Uses `<root>/vendor` for archives and recipes, if the project has one.
    pub fn with_vendor(mut self, root: &Path) -> Cache {
        let v = root.join("vendor");
        self.vendor = v.is_dir().then_some(v);
        self
    }

    /// An archive of the vendor folder, by hash. Callers still verify the hash.
    fn vendored_archive(&self, hash: &str) -> Option<Vec<u8>> {
        let ok = hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
        ok.then(|| self.vendor.as_ref().and_then(|v| std::fs::read(v.join("archives").join(hash)).ok())).flatten()
    }

    /// The index recipe `cforge vendor` saved for `name`, if any.
    pub fn vendored_recipe(&self, name: &str) -> Option<String> {
        let v = self.vendor.as_ref()?;
        crate::manifest::valid_name(name)
            .then(|| std::fs::read_to_string(v.join("index").join(format!("{name}.toml"))).ok())
            .flatten()
    }
    #[cfg(test)]
    pub fn at(root: &Path) -> Cache {
        Cache {
            root: root.to_path_buf(),
            github_base: None,
            offline: false,
            trust_all_hosts: cfg!(test),
            untrusted_root: false,
            index: None,
            vendor: None,
        }
    }

    pub(crate) fn archives(&self) -> PathBuf {
        self.root.join("archives")
    }
    pub fn sources(&self) -> PathBuf {
        self.root.join("sources")
    }

    /// The cache folders, owner-only on Unix.
    fn ensure_dirs(&self) -> Result<(), String> {
        for d in [self.root.clone(), self.archives(), self.sources(), self.root.join("tmp")] {
            std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700))
                    .map_err(|e| format!("{}: {e}", d.display()))?;
            }
        }
        Ok(())
    }

    /// A fresh path in the cache's temp folder; things are made here and renamed into place.
    fn tmp_path(&self) -> PathBuf {
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        self.root.join("tmp").join(format!("{}-{n}-{t}", std::process::id()))
    }

    fn store_archive(&self, hash: &str, bytes: &[u8]) -> Result<(), String> {
        let target = self.archives().join(hash);
        if target.is_file() {
            return Ok(());
        }
        let tmp = self.tmp_path();
        std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
        if std::fs::rename(&tmp, &target).is_err() {
            let _ = std::fs::remove_file(&tmp);
            if !target.is_file() {
                return Err(format!("could not store {}", target.display()));
            }
        }
        Ok(())
    }

    /// The extracted source folder for an archive, extracting it if needed.
    fn ensure_source(&self, hash: &str, bytes: &[u8]) -> Result<PathBuf, String> {
        let dir = self.sources().join(hash);
        if dir.join(".complete").is_file() {
            return Ok(dir);
        }
        if dir.exists() {
            let _ = std::fs::remove_dir_all(&dir); // an earlier run was cut short
        }
        let tmp = self.tmp_path();
        archive::extract(bytes, &tmp)?;
        std::fs::write(tmp.join(".complete"), "").map_err(|e| format!("{}: {e}", tmp.display()))?;
        if std::fs::rename(&tmp, &dir).is_err() {
            let _ = std::fs::remove_dir_all(&tmp);
            if !dir.join(".complete").is_file() {
                return Err(format!("could not store {}", dir.display()));
            }
        }
        Ok(dir)
    }
}

fn download_archive(cache: &Cache, d: &Dependency, direct: bool) -> Result<Vec<u8>, String> {
    if cache.offline {
        return Err(format!(
            "dependency {:?} is not in the cache and --frozen forbids downloading it; run `cforge sync` while online",
            d.name
        ));
    }
    let mut url = fetch::archive_url(&d.source)?;
    if let Some(base) = &cache.github_base {
        if let Some(rest) = url.strip_prefix("https://github.com") {
            url = format!("{base}{rest}");
        }
    }
    fetch::download(&url, direct).map_err(|e| format!("dependency {:?}: {e}", d.name))
}

/// Makes sure one dependency's source is in the cache, verified, and recorded
/// in `lock`. A covered lock entry is trusted over the network; `refresh`
/// ignores the lock entry and fetches again. `direct`: the project's own
/// manifest names it (see `fetch::download`).
pub fn resolve_one(
    cache: &Cache,
    d: &Dependency,
    lock: &mut Lock,
    refresh: bool,
    direct: bool,
) -> Result<Fetched, String> {
    if d.source == Source::System {
        let locked =
            Locked { name: d.name.clone(), source: "system".into(), resolved: "system".into(), hash: "system".into() };
        lock.upsert(locked.clone());
        return Ok(Fetched { dir: PathBuf::new(), locked, previous: None });
    }
    if let Source::Index { .. } = d.source {
        return Err(format!("dependency {:?}: a library from the index must be resolved first", d.name));
    }
    cache.ensure_dirs()?;
    let (source, resolved) = match &d.source {
        Source::Git { url, tag, rev } => (url.clone(), tag.clone().or_else(|| rev.clone()).unwrap_or_default()),
        Source::Url { url, .. } => (url.clone(), url.clone()),
        Source::System | Source::Index { .. } => unreachable!(),
    };
    // The hash this archive must have, and where that expectation came from.
    let from_lock =
        (!refresh && lock.covers(std::slice::from_ref(d))).then(|| lock.get(&d.name).map(|l| l.hash.clone())).flatten();
    let (expected, why) = match (&from_lock, &d.source) {
        (Some(h), _) => (Some(h.clone()), "does not match cforge.lock"),
        (None, Source::Url { sha256, .. }) => (Some(sha256.clone()), "does not match the sha256 in cforge.toml"),
        _ => (None, ""),
    };
    let mismatch = |got: &str| {
        format!(
            "dependency {:?}: the archive {why} (expected {}, got {got}); refusing to use it",
            d.name,
            expected.as_deref().unwrap_or("")
        )
    };
    let cached = expected
        .as_ref()
        .and_then(|h| std::fs::read(cache.archives().join(h)).ok().or_else(|| cache.vendored_archive(h)));
    let bytes = match cached {
        Some(b) => b,
        None => download_archive(cache, d, direct)?,
    };
    let got = crate::sha256::hex(&bytes);
    if expected.as_ref().is_some_and(|e| *e != got) {
        return Err(mismatch(&got));
    }
    cache.store_archive(&got, &bytes)?;
    let dir = cache.ensure_source(&got, &bytes)?;
    let previous = lock.get(&d.name).map(|l| l.hash.clone()).filter(|old| *old != got);
    let locked = Locked { name: d.name.clone(), source, resolved, hash: got };
    lock.upsert(locked.clone());
    Ok(Fetched { dir, locked, previous })
}

/// Brings `cforge.lock` up to date with the manifest: fetches what the lock
/// does not cover. `update` names dependencies to fetch again regardless (an
/// empty list means all of them).
pub fn lock(cache: &Cache, m: &Manifest, root: &Path, update: Option<&[String]>) -> Result<Lock, String> {
    let mut lock = crate::lockfile::load(root)?;
    let before = lock.clone();
    let all: Vec<Dependency> = m.dependencies()?.into_iter().chain(m.dev_dependencies()?).collect();
    for d in &all {
        let named = update.is_some_and(|u| u.is_empty() || u.contains(&d.name));
        if named || !lock.covers(std::slice::from_ref(d)) {
            let c = index::concretize(cache, d, &lock, named)?;
            let was = lock.get(&d.name).map(|l| l.resolved.clone());
            let f = resolve_one(cache, &c, &mut lock, named, true)?;
            // Only the same tag with other content is suspicious; a new version is expected to differ.
            let same_tag = was.as_deref() == Some(f.locked.resolved.as_str());
            match f.previous.as_ref().filter(|_| same_tag) {
                Some(old) => eprintln!(
                    "warning: {} {} now has different content than before (sha256 {} -> {}); check that this is expected",
                    d.name, f.locked.resolved, old, f.locked.hash
                ),
                None if f.locked.hash != "system" => {
                    eprintln!("   Locked {} {} (sha256 {})", d.name, f.locked.resolved, f.locked.hash)
                }
                None => {}
            }
        }
    }
    if lock != before {
        lock.save(root)?;
    }
    Ok(lock)
}

/// The dependencies a build needs: dev-dependencies only for tests.
pub fn needed(m: &Manifest, tests: bool) -> Result<Vec<Dependency>, String> {
    let mut v = m.dependencies()?;
    if tests {
        v.extend(m.dev_dependencies()?);
    }
    Ok(v)
}

/// Locks what a build needs, as `policy` allows. Under `Locked` and `Frozen`
/// the lock file is never written.
pub fn lock_for_build(cache: &Cache, m: &Manifest, root: &Path, tests: bool, policy: Policy) -> Result<Lock, String> {
    if policy == Policy::Update {
        let mut view = m.clone();
        if !tests {
            view.dev_dependencies.clear();
        }
        return lock(cache, &view, root, None);
    }
    let lock = crate::lockfile::load(root)?;
    if !lock.covers(&needed(m, tests)?) {
        return Err("cforge.lock is out of date with cforge.toml; run `cforge lock` (or drop --locked/--frozen)".into());
    }
    Ok(lock)
}

/// Locks and builds every library a build needs (see `lock_for_build`),
/// saving the lock when it learned something and `policy` allows writing.
pub fn prepare_build(
    cache: &Cache,
    m: &Manifest,
    root: &Path,
    mode: crate::flags::Profile,
    tests: bool,
    policy: Policy,
) -> Result<Vec<build::Built>, String> {
    // The project's compiler pin is checked against the project before any
    // library is fetched or built with it.
    crate::engine::plan::compiler(m, root)?;
    let mut lock = lock_for_build(cache, m, root, tests, policy)?;
    let before = lock.clone();
    let built = build::build_all(cache, m, mode, tests, &mut lock)?;
    if lock != before {
        if policy != Policy::Update {
            return Err("cforge.lock is out of date (a library needs one it does not list); run `cforge lock`".into());
        }
        lock.save(root)?;
    }
    Ok(built)
}

#[cfg(test)]
mod tests {
    use super::testserver::{tar_gz, Reply, Server};
    use super::*;
    use crate::manifest::{Kind, Lang, Source};

    fn temp(label: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cforge_deps_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sha(b: &[u8]) -> String {
        crate::sha256::hex(b)
    }

    fn url_dep(name: &str, url: &str, sha256: &str) -> Dependency {
        Dependency { name: name.into(), source: Source::Url { url: url.into(), sha256: sha256.into() }, build: None }
    }

    fn git_dep(name: &str, tag: &str) -> Dependency {
        Dependency {
            name: name.into(),
            source: Source::Git { url: format!("https://github.com/o/{name}"), tag: Some(tag.into()), rev: None },
            build: None,
        }
    }

    fn manifest_of(deps: &[Dependency]) -> Manifest {
        let mut m = Manifest::new("demo", Lang::C, Kind::Bin, None);
        for d in deps {
            m.add_dependency(false, d);
        }
        m
    }

    fn cache_for(label: &str, s: &Server) -> (Cache, PathBuf) {
        let root = temp(label);
        let mut c = Cache::at(&root.join("cache"));
        c.github_base = Some(format!("http://127.0.0.1:{}", s.port));
        (c, root)
    }

    #[test]
    fn first_lock_downloads_and_records_the_hash() {
        let s = Server::start();
        let a = tar_gz(&[("a.c", b"int a;")]);
        s.route("/z.tgz", Reply::Body(a.clone()));
        let (cache, root) = cache_for("first", &s);
        let m = manifest_of(&[url_dep("zlib", &s.url("/z.tgz"), &sha(&a))]);
        let lock = lock(&cache, &m, &root, None).unwrap();
        assert_eq!(lock.get("zlib").unwrap().hash, sha(&a));
        assert!(cache.root.join("archives").join(sha(&a)).is_file());
        assert_eq!(std::fs::read(cache.root.join("sources").join(sha(&a)).join("a.c")).unwrap(), b"int a;");
    }

    #[test]
    fn a_vendored_archive_stands_in_for_the_network_and_the_cache_but_not_for_the_hash() {
        let s = Server::start();
        let a = tar_gz(&[("a.c", b"int a;")]);
        s.route("/z.tgz", Reply::Body(a.clone()));
        let (cache, root) = cache_for("vendor", &s);
        let m = manifest_of(&[url_dep("zlib", &s.url("/z.tgz"), &sha(&a))]);
        let first = lock(&cache, &m, &root, None).unwrap();
        // `cforge vendor` in miniature: the archive goes to <project>/vendor/archives/<hash>.
        let project = temp("vendor_project");
        std::fs::create_dir_all(project.join("vendor/archives")).unwrap();
        std::fs::copy(cache.root.join("archives").join(sha(&a)), project.join("vendor/archives").join(sha(&a)))
            .unwrap();
        s.stop();
        // A brand new cache, frozen, and no server: only the vendor folder can supply it.
        let mut fresh = Cache::at(&temp("vendor_fresh")).with_vendor(&project);
        fresh.offline = true;
        let mut lock2 = first.clone();
        let f = resolve_one(&fresh, &m.dependencies().unwrap()[0], &mut lock2, false, true).unwrap();
        assert_eq!(std::fs::read(f.dir.join("a.c")).unwrap(), b"int a;");
        // Without the vendor folder the same request fails.
        let mut bare = Cache::at(&temp("vendor_bare"));
        bare.offline = true;
        assert!(resolve_one(&bare, &m.dependencies().unwrap()[0], &mut first.clone(), false, true).is_err());
        // A vendored file that does not match the lock is refused.
        std::fs::write(project.join("vendor/archives").join(sha(&a)), tar_gz(&[("a.c", b"evil")])).unwrap();
        let mut tampered = Cache::at(&temp("vendor_tampered")).with_vendor(&project);
        tampered.offline = true;
        let e = match resolve_one(&tampered, &m.dependencies().unwrap()[0], &mut first.clone(), false, true) {
            Err(e) => e,
            Ok(_) => panic!("a tampered vendored archive was accepted"),
        };
        assert!(e.contains("refusing to use it"), "{e}");
    }

    #[test]
    fn second_lock_uses_no_network() {
        let s = Server::start();
        let a = tar_gz(&[("a.c", b"1")]);
        s.route("/z.tgz", Reply::Body(a.clone()));
        let (cache, root) = cache_for("second", &s);
        let m = manifest_of(&[url_dep("zlib", &s.url("/z.tgz"), &sha(&a))]);
        let first = lock(&cache, &m, &root, None).unwrap();
        let hits = s.hits();
        let mut again = first.clone();
        let f = resolve_one(&cache, &m.dependencies().unwrap()[0], &mut again, false, true).unwrap();
        assert_eq!(s.hits(), hits);
        assert!(f.dir.join("a.c").is_file());
        s.stop();
        assert!(lock(&cache, &m, &root, None).is_ok(), "a covered lock needs no server");
    }

    #[test]
    fn url_dependency_with_wrong_sha256_is_refused_and_nothing_is_cached() {
        let s = Server::start();
        s.route("/z.tgz", Reply::Body(tar_gz(&[("a.c", b"1")])));
        let (cache, root) = cache_for("wrongsha", &s);
        let m = manifest_of(&[url_dep("zlib", &s.url("/z.tgz"), &"0".repeat(64))]);
        let e = lock(&cache, &m, &root, None).unwrap_err();
        assert!(e.contains("zlib") && e.contains("sha256"), "{e}");
        let entries = |d: &str| std::fs::read_dir(cache.root.join(d)).map_or(0, |r| r.count());
        assert_eq!((entries("archives"), entries("sources")), (0, 0));
    }

    #[test]
    fn cached_archive_edited_after_locking_is_refused() {
        let s = Server::start();
        let a = tar_gz(&[("a.c", b"1")]);
        s.route("/z.tgz", Reply::Body(a.clone()));
        let (cache, root) = cache_for("tamper", &s);
        let m = manifest_of(&[url_dep("zlib", &s.url("/z.tgz"), &sha(&a))]);
        let mut l = lock(&cache, &m, &root, None).unwrap();
        std::fs::write(cache.root.join("archives").join(sha(&a)), b"evil").unwrap();
        let e = resolve_one(&cache, &m.dependencies().unwrap()[0], &mut l, false, true).map(|_| ()).unwrap_err();
        assert!(e.contains("zlib") && e.contains("does not match"), "{e}");
    }

    #[test]
    fn changed_tag_in_manifest_relocks_only_that_dependency() {
        let s = Server::start();
        for (p, body) in [
            ("/o/a/archive/refs/tags/1.tar.gz", "a1"),
            ("/o/a/archive/refs/tags/2.tar.gz", "a2"),
            ("/o/b/archive/refs/tags/1.tar.gz", "b1"),
        ] {
            s.route(p, Reply::Body(tar_gz(&[("f.c", body.as_bytes())])));
        }
        let (cache, root) = cache_for("retag", &s);
        let first = lock(&cache, &manifest_of(&[git_dep("a", "1"), git_dep("b", "1")]), &root, None).unwrap();
        crate::lockfile::Lock { version: 1, package: first.package.clone() }.save(&root).unwrap();
        let hits = s.hits();
        let second = lock(&cache, &manifest_of(&[git_dep("a", "2"), git_dep("b", "1")]), &root, None).unwrap();
        assert_eq!(s.hits(), hits + 1, "only a is fetched again");
        assert_eq!(second.get("a").unwrap().resolved, "2");
        assert_eq!(second.get("b").unwrap(), first.get("b").unwrap());
    }

    #[test]
    fn update_refetches_even_when_locked() {
        let s = Server::start();
        s.route("/o/a/archive/refs/tags/1.tar.gz", Reply::Body(tar_gz(&[("f.c", b"old")])));
        let (cache, root) = cache_for("update", &s);
        let m = manifest_of(&[git_dep("a", "1")]);
        let first = lock(&cache, &m, &root, None).unwrap();
        first.save(&root).unwrap();
        s.route("/o/a/archive/refs/tags/1.tar.gz", Reply::Body(tar_gz(&[("f.c", b"moved tag")])));
        assert_eq!(lock(&cache, &m, &root, None).unwrap().get("a").unwrap().hash, first.get("a").unwrap().hash);
        let updated = lock(&cache, &m, &root, Some(&["a".to_string()])).unwrap();
        assert_ne!(updated.get("a").unwrap().hash, first.get("a").unwrap().hash);
    }

    #[test]
    fn refreshing_a_tag_that_now_has_different_content_reports_the_old_hash() {
        let s = Server::start();
        s.route("/o/a/archive/refs/tags/1.tar.gz", Reply::Body(tar_gz(&[("f.c", b"old")])));
        let (cache, root) = cache_for("moved_tag", &s);
        let d = git_dep("a", "1");
        let mut l = lock(&cache, &manifest_of(std::slice::from_ref(&d)), &root, None).unwrap();
        let old = l.get("a").unwrap().hash.clone();
        let same = resolve_one(&cache, &d, &mut l, true, true).unwrap();
        assert_eq!(same.previous, None, "unchanged content is not a change");
        s.route("/o/a/archive/refs/tags/1.tar.gz", Reply::Body(tar_gz(&[("f.c", b"different")])));
        let moved = resolve_one(&cache, &d, &mut l, true, true).unwrap();
        assert_eq!(moved.previous, Some(old));
        assert_ne!(moved.locked.hash, moved.previous.unwrap());
    }

    #[test]
    fn a_locked_dependency_whose_archive_changed_upstream_is_refused() {
        let s = Server::start();
        s.route("/o/a/archive/refs/tags/1.tar.gz", Reply::Body(tar_gz(&[("f.c", b"old")])));
        let (cache, root) = cache_for("moved", &s);
        let m = manifest_of(&[git_dep("a", "1")]);
        let first = lock(&cache, &m, &root, None).unwrap();
        s.route("/o/a/archive/refs/tags/1.tar.gz", Reply::Body(tar_gz(&[("f.c", b"swapped")])));
        std::fs::remove_dir_all(&cache.root).unwrap(); // a fresh machine
        let mut l = first;
        let e = resolve_one(&cache, &m.dependencies().unwrap()[0], &mut l, false, true).map(|_| ()).unwrap_err();
        assert!(e.contains("a") && e.contains("does not match"), "{e}");
    }

    #[test]
    fn interrupted_download_leaves_no_cache_entry() {
        let s = Server::start();
        s.route("/z.tgz", Reply::Truncated(b"half an archive".to_vec()));
        let (cache, root) = cache_for("cut", &s);
        let m = manifest_of(&[url_dep("zlib", &s.url("/z.tgz"), &"0".repeat(64))]);
        assert!(lock(&cache, &m, &root, None).is_err());
        let entries = |d: &str| std::fs::read_dir(cache.root.join(d)).map_or(0, |r| r.count());
        assert_eq!((entries("archives"), entries("sources")), (0, 0));
    }

    #[test]
    fn two_threads_resolving_the_same_dependency_both_succeed() {
        let s = Server::start();
        let a = tar_gz(&[("a.c", b"1")]);
        s.route("/z.tgz", Reply::Body(a.clone()));
        let (cache, _root) = cache_for("race", &s);
        let cache = std::sync::Arc::new(cache);
        let dep = url_dep("zlib", &s.url("/z.tgz"), &sha(&a));
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let (c, d) = (cache.clone(), dep.clone());
                std::thread::spawn(move || resolve_one(&c, &d, &mut Lock::empty(), false, true).map(|f| f.dir))
            })
            .collect();
        for h in handles {
            assert!(h.join().unwrap().unwrap().join("a.c").is_file());
        }
    }

    #[test]
    fn missing_cache_and_unreachable_network_names_the_command_to_run() {
        let s = Server::start();
        let a = tar_gz(&[("a.c", b"1")]);
        s.route("/z.tgz", Reply::Body(a.clone()));
        let url = s.url("/z.tgz");
        let (cache, root) = cache_for("offline", &s);
        let m = manifest_of(&[url_dep("zlib", &url, &sha(&a))]);
        let mut l = lock(&cache, &m, &root, None).unwrap();
        s.stop();
        std::thread::sleep(std::time::Duration::from_millis(100));
        std::fs::remove_dir_all(&cache.root).unwrap();
        let e = resolve_one(&cache, &m.dependencies().unwrap()[0], &mut l, false, true).map(|_| ()).unwrap_err();
        assert!(e.contains("cforge sync"), "{e}");
    }

    #[test]
    fn a_source_folder_without_the_complete_marker_is_rebuilt() {
        let s = Server::start();
        let a = tar_gz(&[("a.c", b"1")]);
        s.route("/z.tgz", Reply::Body(a.clone()));
        let (cache, root) = cache_for("broken", &s);
        let m = manifest_of(&[url_dep("zlib", &s.url("/z.tgz"), &sha(&a))]);
        let mut l = lock(&cache, &m, &root, None).unwrap();
        let src = cache.root.join("sources").join(sha(&a));
        std::fs::remove_file(src.join(".complete")).unwrap();
        std::fs::write(src.join("junk"), "x").unwrap();
        let f = resolve_one(&cache, &m.dependencies().unwrap()[0], &mut l, false, true).unwrap();
        assert!(f.dir.join(".complete").is_file() && f.dir.join("a.c").is_file() && !f.dir.join("junk").exists());
    }

    #[cfg(unix)]
    #[test]
    fn cache_folders_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let s = Server::start();
        let a = tar_gz(&[("a.c", b"1")]);
        s.route("/z.tgz", Reply::Body(a.clone()));
        let (cache, root) = cache_for("perm", &s);
        lock(&cache, &manifest_of(&[url_dep("zlib", &s.url("/z.tgz"), &sha(&a))]), &root, None).unwrap();
        for d in ["", "archives", "sources"] {
            let mode = std::fs::metadata(cache.root.join(d)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{d}");
        }
    }

    #[test]
    fn cache_root_honours_cforge_cache_and_has_a_platform_default() {
        assert!(cache_root().to_string_lossy().contains("cforge"));
    }

    #[test]
    fn a_compiler_pin_inside_the_project_is_refused_before_any_library_is_fetched() {
        let s = Server::start();
        let (cache, root) = cache_for("pinroot", &s);
        s.route("/o/a/archive/refs/tags/1.tar.gz", Reply::Body(tar_gz(&[("f.c", b"x")])));
        let mut m = manifest_of(&[git_dep("a", "1")]);
        m.toolchain.c = Some(root.join("evil-cc").to_string_lossy().into_owned());
        let e = prepare_build(&cache, &m, &root, crate::flags::Profile::Debug, false, Policy::Update)
            .map(|_| ())
            .unwrap_err();
        assert!(e.contains("isn't allowed"), "{e}");
        assert_eq!(s.hits(), 0);
    }
}
