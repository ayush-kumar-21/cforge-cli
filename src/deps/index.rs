//! The library index: library names, the versions each has and how to build
//! it. `cforge add fmt` looks `fmt` up here and writes an ordinary dependency.
//!
//! The index is a folder of `<name>.toml` files (a git repository, fetched as
//! one archive and cached), so adding a library is a pull request:
//!
//! ```toml
//! description = "A formatting library"
//! git = "https://github.com/fmtlib/fmt"
//! [versions]            # version = git tag
//! "11.0.2" = "11.0.2"
//! [build]               # only for libraries without their own cforge.toml
//! sources = ["src/format.cc", "src/os.cc"]
//! include = ["include"]
//! ```
use super::{archive, fetch, Cache};
use crate::lockfile::Lock;
use crate::manifest::{self, BuildSpec, Dependency, Source};
use std::path::{Path, PathBuf};

/// Where the index lives unless `CFORGE_INDEX` (an https URL of a `.tar.gz`,
/// or a local folder) says otherwise.
pub const DEFAULT_URL: &str = "https://github.com/ayush-kumar-21/cforge-index/archive/refs/heads/main.tar.gz";
/// A cached index younger than this is used without asking the network.
const FRESH_SECS: u64 = 24 * 3600;

// ---- versions -------------------------------------------------------------

/// "v1.2.3", "1.2" or "release-2.0.1" as numbers; `None` for anything else,
/// and for pre-releases (rc, alpha, beta, ...), which are never suggested.
pub fn tag_version(tag: &str) -> Option<Vec<u64>> {
    let lower = tag.to_ascii_lowercase();
    if ["rc", "alpha", "beta", "pre", "dev", "snapshot"].iter().any(|w| lower.contains(w)) {
        return None;
    }
    let start = tag.find(|c: char| c.is_ascii_digit())?;
    tag[start..].split(['.', '_']).map(|p| p.parse().ok()).collect::<Option<_>>()
}

fn cmp(a: &[u64], b: &[u64]) -> std::cmp::Ordering {
    (0..a.len().max(b.len()))
        .map(|i| a.get(i).unwrap_or(&0).cmp(b.get(i).unwrap_or(&0)))
        .find(|o| o.is_ne())
        .unwrap_or(std::cmp::Ordering::Equal)
}

/// `1.2.3` with the part at `at` raised by one and the rest dropped.
fn bump(v: &[u64], at: usize) -> Vec<u64> {
    let mut out: Vec<u64> = (0..=at).map(|i| *v.get(i).unwrap_or(&0)).collect();
    out[at] += 1;
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Ge,
    Gt,
    Le,
    Lt,
}

/// A version requirement: `^1.2` (compatible, also what a bare `1.2` means),
/// `~1.2` (patch updates), `>=1.2`, `<2`, `=1.2.3` and `*`; commas mean "and".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Req(Vec<(Op, Vec<u64>)>);

impl Req {
    pub fn parse(text: &str) -> Result<Req, String> {
        let mut out = Vec::new();
        for part in text.split(',').map(str::trim) {
            let bad = || {
                format!("version requirement {text:?}: cannot read {part:?} (use ^1.2, ~1.2, >=1.2, <2, =1.2.3 or *)")
            };
            if part == "*" {
                continue;
            }
            let (op, rest) = ["^", "~", ">=", "<=", ">", "<", "="]
                .iter()
                .find_map(|p| part.strip_prefix(p).map(|r| (*p, r.trim())))
                .unwrap_or(("^", part));
            let v: Vec<u64> = rest.split('.').map(|n| n.parse().ok()).collect::<Option<_>>().ok_or_else(bad)?;
            match op {
                "^" => {
                    let at = v.iter().position(|n| *n != 0).unwrap_or(v.len() - 1);
                    out.extend([(Op::Ge, v.clone()), (Op::Lt, bump(&v, at))]);
                }
                "~" => {
                    out.extend([(Op::Ge, v.clone()), (Op::Lt, bump(&v, usize::from(v.len() > 1)))]);
                }
                "=" => out.extend([(Op::Ge, v.clone()), (Op::Le, v)]),
                ">=" => out.push((Op::Ge, v)),
                ">" => out.push((Op::Gt, v)),
                "<=" => out.push((Op::Le, v)),
                _ => out.push((Op::Lt, v)),
            }
        }
        Ok(Req(out))
    }

    pub fn matches(&self, v: &[u64]) -> bool {
        self.0.iter().all(|(op, w)| {
            let o = cmp(v, w);
            match op {
                Op::Ge => o.is_ge(),
                Op::Gt => o.is_gt(),
                Op::Le => o.is_le(),
                Op::Lt => o.is_lt(),
            }
        })
    }
}

/// Whether the locked tag `resolved` satisfies `req`.
pub fn satisfies(req: &str, resolved: &str) -> bool {
    matches!((Req::parse(req), tag_version(resolved)), (Ok(r), Some(v)) if r.matches(&v))
}

// ---- entries --------------------------------------------------------------

pub struct Entry {
    pub name: String,
    pub description: String,
    pub git: String,
    /// Newest first: (version, tag).
    pub versions: Vec<(Vec<u64>, String)>,
    pub build: Option<BuildSpec>,
}

fn show(v: &[u64]) -> String {
    v.iter().map(u64::to_string).collect::<Vec<_>>().join(".")
}

impl Entry {
    pub fn parse(name: &str, text: &str) -> Result<Entry, String> {
        let bad = |e: String| format!("index entry {name:?}: {e}");
        let t: toml::Table = toml::from_str(text).map_err(|e| bad(e.to_string()))?;
        let git = t
            .get("git")
            .and_then(|g| g.as_str())
            .ok_or_else(|| bad("needs git = \"https://github.com/<owner>/<repo>\"".into()))?;
        let description = t.get("description").and_then(|d| d.as_str()).unwrap_or("").to_string();
        let table = t.get("versions").and_then(|v| v.as_table()).filter(|v| !v.is_empty());
        let table = table.ok_or_else(|| bad("needs a [versions] table of version = \"tag\"".into()))?;
        let mut versions = Vec::new();
        for (k, tag) in table {
            let v = tag_version(k)
                .filter(|v| show(v) == *k)
                .ok_or_else(|| bad(format!("version {k:?} must be numbers such as 1.2.3")))?;
            let tag = tag.as_str().ok_or_else(|| bad(format!("the tag of {k} must be a string")))?;
            versions.push((v, tag.to_string()));
        }
        versions.sort_by(|a, b| cmp(&b.0, &a.0));
        // Vet the repository, every tag and the recipe exactly like a hand-written dependency.
        let build = t.get("build").cloned();
        for (_, tag) in &versions {
            let mut dep =
                toml::Table::from_iter([("git".to_string(), git.into()), ("tag".to_string(), tag.as_str().into())]);
            if let Some(b) = &build {
                dep.insert("build".into(), b.clone());
            }
            manifest::parse_dependency(name, &dep.into()).map_err(bad)?;
        }
        let build = match &build {
            None => None,
            Some(b) => {
                let dep = toml::Table::from_iter([
                    ("git".to_string(), git.into()),
                    ("tag".to_string(), versions[0].1.as_str().into()),
                    ("build".to_string(), b.clone()),
                ]);
                manifest::parse_dependency(name, &dep.into()).map_err(bad)?.build
            }
        };
        Ok(Entry { name: name.to_string(), description, git: git.to_string(), versions, build })
    }

    /// The newest version `req` allows.
    pub fn pick(&self, req: &str) -> Result<&(Vec<u64>, String), String> {
        let r = Req::parse(req)?;
        self.versions.iter().find(|(v, _)| r.matches(v)).ok_or_else(|| {
            let all: Vec<String> = self.versions.iter().map(|(v, _)| show(v)).collect();
            format!("no version of {:?} matches {req:?} (the index has {})", self.name, all.join(", "))
        })
    }

    pub fn latest(&self) -> String {
        show(&self.versions[0].0)
    }
}

// ---- the index on disk ----------------------------------------------------

#[derive(Debug)]
pub struct Index {
    dir: PathBuf,
}

impl Index {
    /// The text of one entry's file, as published.
    pub fn raw(&self, name: &str) -> Option<String> {
        manifest::valid_name(name)
            .then(|| std::fs::read_to_string(self.dir.join(format!("{name}.toml"))).ok())
            .flatten()
    }

    pub fn get(&self, name: &str) -> Result<Option<Entry>, String> {
        if !manifest::valid_name(name) {
            return Err(format!("{name:?} is not a valid library name"));
        }
        match std::fs::read_to_string(self.dir.join(format!("{name}.toml"))) {
            Ok(text) => Entry::parse(name, &text).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("index entry {name:?}: {e}")),
        }
    }

    /// Entries whose name or description contains `query` (all for ""), by name.
    /// An entry that does not parse is skipped here; `get` reports it.
    pub fn search(&self, query: &str) -> Vec<Entry> {
        let q = query.to_ascii_lowercase();
        let mut out: Vec<Entry> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let file = e.file_name().to_string_lossy().into_owned();
                let name = file.strip_suffix(".toml")?;
                manifest::valid_name(name).then_some(())?;
                Entry::parse(name, &std::fs::read_to_string(e.path()).ok()?).ok()
            })
            .filter(|e| e.name.to_ascii_lowercase().contains(&q) || e.description.to_ascii_lowercase().contains(&q))
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }
}

impl Cache {
    fn index_location(&self) -> String {
        self.index
            .clone()
            .or_else(|| std::env::var("CFORGE_INDEX").ok().filter(|s| !s.is_empty()))
            .unwrap_or_else(|| DEFAULT_URL.to_string())
    }
}

fn age_secs(p: &Path) -> Option<u64> {
    std::fs::metadata(p).ok()?.modified().ok()?.elapsed().ok().map(|d| d.as_secs())
}

/// Opens the index. A cached copy is used while it is fresh or the network is
/// off; `refresh` asks the network now. A failed refresh falls back to the
/// cached copy with a warning, so being offline never blocks a build.
pub fn open(cache: &Cache, refresh: bool) -> Result<Index, String> {
    let location = cache.index_location();
    if !location.contains("://") {
        let dir = PathBuf::from(&location);
        return if dir.is_dir() {
            Ok(Index { dir })
        } else {
            Err(format!("CFORGE_INDEX {location:?} is not a folder"))
        };
    }
    let key = &crate::sha256::hex(location.as_bytes())[..16];
    let dir = cache.root.join("index").join(key);
    let stamp = dir.join(".complete");
    let have = stamp.is_file();
    let stale = age_secs(&stamp).is_none_or(|a| a > FRESH_SECS);
    if have && !(refresh || stale) || cache.offline {
        return if have {
            Ok(Index { dir })
        } else {
            Err("the library index is not in the cache and --frozen forbids downloading it; run `cforge sync` while online".into())
        };
    }
    let fetched = fetch::download(&location, true).map_err(|e| format!("library index: {e}"));
    match fetched {
        Ok(bytes) => {
            cache.ensure_dirs()?;
            let tmp = cache.tmp_path();
            archive::extract(&bytes, &tmp)?;
            std::fs::write(tmp.join(".complete"), "").map_err(|e| format!("{}: {e}", tmp.display()))?;
            std::fs::create_dir_all(dir.parent().unwrap()).map_err(|e| format!("{}: {e}", dir.display()))?;
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::rename(&tmp, &dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            Ok(Index { dir })
        }
        Err(e) if have => {
            eprintln!("warning: {e}; using the cached index");
            Ok(Index { dir })
        }
        Err(e) => Err(e),
    }
}

// ---- turning a name into a dependency --------------------------------------

/// A dependency with a real source. An index dependency becomes the git
/// source and recipe the index gives; anything else is returned as it is.
/// While the lock still holds a version `req` allows, that version stays
/// (and the network is not asked); `refresh` picks the newest again.
pub fn concretize(cache: &Cache, d: &Dependency, lock: &Lock, refresh: bool) -> Result<Dependency, String> {
    let Source::Index { req } = &d.source else { return Ok(d.clone()) };
    let pinned = lock.get(&d.name).filter(|l| !refresh && l.hash.len() == 64 && satisfies(req, &l.resolved));
    // A vendored recipe for a locked version is used as is: the build then depends on
    // nothing but the project (`cforge vendor`), not on what the index says today.
    if let (Some(l), Some(text)) = (pinned, cache.vendored_recipe(&d.name)) {
        if let Ok(e) = Entry::parse(&d.name, &text) {
            if e.versions.iter().any(|(_, t)| *t == l.resolved) {
                let source = Source::Git { url: e.git.clone(), tag: Some(l.resolved.clone()), rev: None };
                return Ok(Dependency { name: d.name.clone(), source, build: d.build.clone().or(e.build.clone()) });
            }
        }
    }
    let entry = match open(cache, refresh).and_then(|i| i.get(&d.name)) {
        Ok(Some(e)) => e,
        Ok(None) => {
            return Err(format!(
                "dependency {:?}: no library of that name in the index (try `cforge search {}`)",
                d.name, d.name
            ))
        }
        // The lock already knows where it came from; only a recipe needs the index.
        Err(_) if pinned.is_some() => {
            let l = pinned.unwrap();
            let source = Source::Git { url: l.source.clone(), tag: Some(l.resolved.clone()), rev: None };
            return Ok(Dependency { name: d.name.clone(), source, build: d.build.clone() });
        }
        Err(e) => return Err(format!("dependency {:?}: {e}", d.name)),
    };
    let tag = match pinned.filter(|l| entry.versions.iter().any(|(_, t)| *t == l.resolved)) {
        Some(l) => l.resolved.clone(),
        None => entry.pick(req).map_err(|e| format!("dependency {:?}: {e}", d.name))?.1.clone(),
    };
    Ok(Dependency {
        name: d.name.clone(),
        source: Source::Git { url: entry.git.clone(), tag: Some(tag), rev: None },
        build: d.build.clone().or(entry.build.clone()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn underscore_separated_tags_are_versions() {
        assert_eq!(tag_version("curl-8_24_0"), Some(vec![8, 24, 0]));
        assert!(satisfies("^8.24", "curl-8_24_0"));
    }

    fn req(r: &str, v: &str) -> bool {
        Req::parse(r).unwrap().matches(&tag_version(v).unwrap())
    }

    #[test]
    fn requirements_follow_caret_tilde_and_comparison_rules() {
        assert!(req("^1.2", "1.9.0") && !req("^1.2", "2.0.0") && !req("^1.2", "1.1.9"));
        assert!(req("1.2", "1.2.5"), "a bare version means ^");
        assert!(req("^0.2.3", "0.2.9") && !req("^0.2.3", "0.3.0"));
        assert!(req("^0.0.3", "0.0.3") && !req("^0.0.3", "0.0.4"));
        assert!(req("~1.2.3", "1.2.9") && !req("~1.2.3", "1.3.0") && req("~1", "1.9") && !req("~1", "2.0"));
        assert!(req(">=1.2, <2", "1.10.0") && !req(">=1.2, <2", "2.0.0"));
        assert!(req("=1.2.3", "1.2.3") && !req("=1.2.3", "1.2.4") && req("*", "9.9"));
        assert!(req("^11", "11.0.2") && !req("^11", "10.2.1") && req("^1.0", "1.0"), "missing parts are zero");
        assert!(Req::parse("^x").is_err() && Req::parse("").is_err() && Req::parse(">=").is_err());
    }

    const FMT: &str = "description = \"formatting\"\ngit = \"https://github.com/fmtlib/fmt\"\n[versions]\n\"10.2.1\" = \"10.2.1\"\n\"11.0.2\" = \"11.0.2\"\n\"9.1.0\" = \"9.1.0\"\n[build]\nsources = [\"src/format.cc\"]\ninclude = [\"include\"]\n";

    #[test]
    fn an_entry_picks_the_newest_version_a_requirement_allows() {
        let e = Entry::parse("fmt", FMT).unwrap();
        assert_eq!(e.latest(), "11.0.2");
        assert_eq!(e.pick("^10").unwrap().1, "10.2.1");
        assert_eq!(e.pick("*").unwrap().1, "11.0.2");
        let err = e.pick("^12").unwrap_err();
        assert!(err.contains("11.0.2") && err.contains("9.1.0"), "{err}");
        assert_eq!(e.build.as_ref().unwrap().sources, ["src/format.cc"]);
    }

    #[test]
    fn a_vendored_recipe_is_used_for_a_locked_version_without_the_index() {
        let root = std::env::temp_dir().join(format!("cforge_vendor_recipe_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("vendor/index")).unwrap();
        std::fs::write(root.join("vendor/index/fmt.toml"), FMT).unwrap();
        let mut cache = Cache::at(&root.join("cache")).with_vendor(&root);
        cache.index = Some(root.join("no-such-index").display().to_string());
        let mut lock = Lock::empty();
        lock.upsert(crate::lockfile::Locked {
            name: "fmt".into(),
            source: "https://github.com/fmtlib/fmt".into(),
            resolved: "10.2.1".into(),
            hash: "a".repeat(64),
        });
        let d = Dependency { name: "fmt".into(), source: Source::Index { req: "^10".into() }, build: None };
        let c = concretize(&cache, &d, &lock, false).unwrap();
        assert_eq!(c.build.unwrap().sources, ["src/format.cc"], "the recipe came from vendor/index");
        // A version the vendored recipe does not list is not trusted to it.
        lock.upsert(crate::lockfile::Locked {
            name: "fmt".into(),
            source: "x".into(),
            resolved: "99.0.0".into(),
            hash: "a".repeat(64),
        });
        assert!(concretize(&cache, &d, &lock, false).is_err());
    }

    #[test]
    fn a_bad_entry_is_refused_like_a_bad_dependency() {
        for (text, why) in [
            ("git = \"https://example.com/a/b\"\n[versions]\n\"1.0\" = \"1.0\"\n", "github"),
            ("git = \"https://github.com/a/b\"\n", "[versions]"),
            ("git = \"https://github.com/a/b\"\n[versions]\n\"v1\" = \"v1\"\n", "numbers"),
            ("git = \"https://github.com/a/b\"\n[versions]\n\"1.0\" = \"--evil\"\n", "tag"),
            (
                "git = \"https://github.com/a/b\"\n[versions]\n\"1.0\" = \"1.0\"\n[build]\nsources = [\"../x.c\"]\n",
                "inside",
            ),
            ("[versions]\n\"1.0\" = \"1.0\"\n", "git"),
        ] {
            let e = Entry::parse("x", text).err().unwrap_or_else(|| panic!("{text}"));
            assert!(e.contains(why), "{e}");
        }
    }

    fn folder(label: &str, files: &[(&str, &str)]) -> (PathBuf, Cache) {
        let root = std::env::temp_dir().join(format!("cforge_index_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("idx")).unwrap();
        for (n, t) in files {
            std::fs::write(root.join("idx").join(format!("{n}.toml")), t).unwrap();
        }
        let mut cache = Cache::at(&root.join("cache"));
        cache.index = Some(root.join("idx").to_string_lossy().into_owned());
        (root, cache)
    }

    fn dep(req: &str) -> Dependency {
        Dependency { name: "fmt".into(), source: Source::Index { req: req.into() }, build: None }
    }

    #[test]
    fn concretize_gives_the_git_source_and_recipe_and_keeps_a_locked_version() {
        let (_root, cache) = folder("conc", &[("fmt", FMT)]);
        let c = concretize(&cache, &dep("^10"), &Lock::empty(), false).unwrap();
        assert!(matches!(&c.source, Source::Git { tag: Some(t), .. } if t == "10.2.1"));
        assert_eq!(c.build.unwrap().include, ["include"]);
        let mut lock = Lock::empty();
        lock.upsert(crate::lockfile::Locked {
            name: "fmt".into(),
            source: "https://github.com/fmtlib/fmt".into(),
            resolved: "10.2.1".into(),
            hash: "0".repeat(64),
        });
        let kept = concretize(&cache, &dep("*"), &lock, false).unwrap();
        assert!(
            matches!(&kept.source, Source::Git { tag: Some(t), .. } if t == "10.2.1"),
            "the lock wins until update"
        );
        let newer = concretize(&cache, &dep("*"), &lock, true).unwrap();
        assert!(matches!(&newer.source, Source::Git { tag: Some(t), .. } if t == "11.0.2"));
        let own =
            Dependency { build: Some(BuildSpec { sources: vec!["x.c".into()], ..Default::default() }), ..dep("*") };
        assert_eq!(
            concretize(&cache, &own, &Lock::empty(), false).unwrap().build.unwrap().sources,
            ["x.c"],
            "the manifest's recipe wins"
        );
    }

    #[test]
    fn unknown_names_and_unsatisfiable_requirements_say_so() {
        let (_root, cache) = folder("unk", &[("fmt", FMT)]);
        let e = concretize(&cache, &Dependency { name: "nope".into(), ..dep("*") }, &Lock::empty(), false).unwrap_err();
        assert!(e.contains("nope") && e.contains("cforge search"), "{e}");
        assert!(concretize(&cache, &dep("^12"), &Lock::empty(), false).unwrap_err().contains("11.0.2"));
    }

    #[test]
    fn search_matches_names_and_descriptions() {
        let (_root, cache) = folder("find", &[("fmt", FMT), ("zlib", "description = \"compression\"\ngit = \"https://github.com/madler/zlib\"\n[versions]\n\"1.3.1\" = \"v1.3.1\"\n")]);
        let idx = open(&cache, false).unwrap();
        assert_eq!(idx.search("").len(), 2);
        assert_eq!(idx.search("COMPRESS")[0].name, "zlib");
        assert_eq!(idx.search("fmt")[0].latest(), "11.0.2");
        assert!(idx.search("zzz").is_empty());
    }

    #[test]
    fn a_downloaded_index_is_cached_and_survives_the_network_going_away() {
        use crate::deps::testserver::{tar_gz, Reply, Server};
        let s = Server::start();
        s.route("/index.tar.gz", Reply::Body(tar_gz(&[("fmt.toml", FMT.as_bytes())])));
        let root = std::env::temp_dir().join(format!("cforge_index_net_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut cache = Cache::at(&root);
        cache.index = Some(s.url("/index.tar.gz"));
        assert_eq!(open(&cache, false).unwrap().search("fmt").len(), 1);
        let hits = s.hits();
        assert_eq!(open(&cache, false).unwrap().search("fmt").len(), 1);
        assert_eq!(s.hits(), hits, "a fresh cache is not refetched");
        s.stop();
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(open(&cache, true).unwrap().search("fmt").len(), 1, "a failed refresh falls back to the cache");
        cache.offline = true;
        assert_eq!(open(&cache, false).unwrap().search("fmt").len(), 1);
        let empty = Cache { root: root.join("none"), offline: true, ..cache.clone() };
        assert!(open(&empty, false).unwrap_err().contains("cforge sync"));
    }
}
