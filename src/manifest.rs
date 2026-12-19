//! `cforge.toml`: the one file that describes a project (name, language,
//! standard, kind, compiler pin, folders, dependencies).
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    C,
    Cpp,
}

impl Lang {
    pub fn as_str(self) -> &'static str {
        match self {
            Lang::C => "c",
            Lang::Cpp => "cpp",
        }
    }
    pub fn parse(s: &str) -> Option<Lang> {
        match s {
            "c" => Some(Lang::C),
            "cpp" => Some(Lang::Cpp),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Bin,
    Lib,
    /// A shared library: `.so`, `.dylib` or `.dll`.
    Shared,
    HeaderOnly,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    pub language: Lang,
    #[serde(default)]
    pub standard: String,
    pub kind: Kind,
    /// One line about the project, for installers (.deb, .rpm, .msi).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Who looks after it, as `Name <email>`, for installers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintainer: Option<String>,
    /// An SPDX license name such as `MIT`, for installers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
}

fn default_version() -> String {
    "0.1.0".to_string()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Toolchain {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cxx: Option<String>,
    /// A compiler cforge downloads itself: `zig` or `zig@<version>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed: Option<String>,
    /// Where the managed compiler lives: `shared` (the default) or `isolated`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Paths {
    pub src: String,
    pub include: String,
    pub tests: String,
    pub build: String,
}

/// System libraries every link step adds as `-l<name>`; `windows` only on Windows.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Link {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub libs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<String>,
}

/// Extra compiler settings for the project's own code: more `-I` folders
/// (relative to the project) and `-D` definitions.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Build {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub defines: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub project: Project,
    #[serde(default)]
    pub toolchain: Toolchain,
    #[serde(default = "default_paths")]
    pub paths: Paths,
    #[serde(default)]
    pub link: Link,
    #[serde(default, skip_serializing_if = "Build::is_empty")]
    pub build: Build,
    #[serde(default)]
    pub dependencies: toml::Table,
    #[serde(default, rename = "dev-dependencies")]
    pub dev_dependencies: toml::Table,
}

fn default_paths() -> Paths {
    Paths { src: "src".into(), include: "include".into(), tests: "tests".into(), build: "build".into() }
}

pub fn valid_standards(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::C => &["c89", "c99", "c11", "c17", "c23"],
        Lang::Cpp => &["c++11", "c++14", "c++17", "c++20", "c++23"],
    }
}

pub fn default_standard(lang: Lang) -> &'static str {
    match lang {
        Lang::C => "c17",
        Lang::Cpp => "c++17",
    }
}

pub fn validate_standard(lang: Lang, value: &str) -> Result<(), String> {
    if valid_standards(lang).contains(&value) {
        return Ok(());
    }
    Err(format!("unknown {} standard '{value}' (expected: {})", lang.as_str(), valid_standards(lang).join("|")))
}

const FILE: &str = "cforge.toml";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Git {
        url: String,
        tag: Option<String>,
        rev: Option<String>,
    },
    Url {
        url: String,
        sha256: String,
    },
    /// A library found by name in the index, at any version matching `req`.
    Index {
        req: String,
    },
    System,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildSpec {
    pub sources: Vec<String>,
    pub include: Vec<String>,
    /// Preprocessor definitions the library is compiled with: `NAME` or `NAME=value`.
    pub defines: Vec<String>,
    /// Like `defines`, and also given to every project that uses the library
    /// (what its headers need to agree with how it was built).
    pub public_defines: Vec<String>,
    /// The same two, only when building on Windows.
    pub defines_windows: Vec<String>,
    pub public_defines_windows: Vec<String>,
    /// Index libraries this one is built against, as (name, version requirement).
    pub requires: Vec<(String, String)>,
    /// System libraries to link (`-l<name>`), everywhere / on Windows only.
    pub link: Vec<String>,
    pub link_windows: Vec<String>,
    /// Files to copy inside the library's folder before building, (from, to):
    /// for headers a library ships as `*.prebuilt` or `*.in` that its own build generates.
    pub copy: Vec<(String, String)>,
    /// Templates to fill in inside the library's folder before building, (template, output),
    /// with the values in `config` (and `config_windows` on top, on Windows).
    pub generate: Vec<(String, String)>,
    /// Exact text replacements in the library's files before building, (file, find, replace):
    /// for a release that does not compile with current compilers.
    pub patch: Vec<(String, String, String)>,
    pub config: Vec<(String, String)>,
    pub config_windows: Vec<(String, String)>,
    pub std: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependency {
    pub name: String,
    pub source: Source,
    pub build: Option<BuildSpec>,
}

pub fn load(dir: &Path) -> Result<Manifest, String> {
    let text = std::fs::read_to_string(dir.join(FILE)).map_err(|e| format!("{FILE}: {e}"))?;
    let mut m: Manifest = toml::from_str(&text).map_err(|e| format!("{FILE}: {e}"))?;
    if m.project.standard.is_empty() {
        m.project.standard = default_standard(m.project.language).to_string();
    }
    validate_standard(m.project.language, &m.project.standard).map_err(|e| format!("{FILE}: {e}"))?;
    validate_names(&m).map_err(|e| format!("{FILE}: {e}"))?;
    validate_build(&m.build).map_err(|e| format!("{FILE}: {e}"))?;
    validate_dependencies(&m).map_err(|e| format!("{FILE}: {e}"))?;
    // A cross build keeps its output apart from the native one: build/<target>/<mode>.
    if let Some(t) = crate::flags::get().target {
        m.paths.build = format!("{}/{t}", m.paths.build);
    }
    Ok(m)
}

impl Build {
    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.defines.is_empty()
    }
}

fn validate_build(b: &Build) -> Result<(), String> {
    for i in &b.include {
        if !is_plain_folder(i) {
            return Err(format!("[build] include = {i:?} must be a folder inside the project"));
        }
    }
    for d in &b.defines {
        let name = d.split('=').next().unwrap_or("");
        let ok = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !d.chars().any(char::is_control);
        if !ok {
            return Err(format!("[build] defines = {d:?} must look like NAME or NAME=value"));
        }
    }
    Ok(())
}

pub fn validate_dependencies(m: &Manifest) -> Result<(), String> {
    let (normal, dev) = (m.dependencies()?, m.dev_dependencies()?);
    for d in normal.iter().chain(&dev) {
        if d.name == m.project.name {
            return Err(format!("dependency {:?} has the same name as the project", d.name));
        }
    }
    match normal.iter().find(|d| dev.iter().any(|o| o.name == d.name)) {
        Some(d) => Err(format!("dependency {:?} is in both [dependencies] and [dev-dependencies]; keep one", d.name)),
        None => Ok(()),
    }
}

/// A folder setting is one relative path of plain names: not empty, no "..",
/// no root or drive, no leading '-' (it would read as a compiler option), no
/// control characters.
pub fn is_plain_folder(value: &str) -> bool {
    let plain = Path::new(value).components().all(|c| matches!(c, std::path::Component::Normal(_)));
    !value.is_empty() && !value.starts_with('-') && plain && !value.chars().any(char::is_control)
}

/// The project name and folders end up in file paths and compiler arguments,
/// and the file ships with the project, so a checkout must not be able to
/// point them outside the project or turn them into compiler options.
fn validate_toolchain(t: &Toolchain) -> Result<(), String> {
    if let Some(spec) = &t.managed {
        crate::zig::parse_spec(spec).map_err(|e| format!("[toolchain] managed: {e}"))?;
        if t.c.is_some() || t.cxx.is_some() {
            return Err(
                "[toolchain] managed cannot be combined with c or cxx: the managed compiler is the compiler".into()
            );
        }
    }
    match (t.scope.as_deref(), &t.managed) {
        (None | Some("shared" | "isolated"), _) => {}
        (Some(other), _) => {
            return Err(format!("[toolchain] scope {other:?} must be \"shared\" or \"isolated\" (for the system compiler, leave out managed)"))
        }
    }
    if t.scope.is_some() && t.managed.is_none() {
        return Err("[toolchain] scope only applies together with managed".into());
    }
    Ok(())
}

pub fn validate_names(m: &Manifest) -> Result<(), String> {
    let name = &m.project.name;
    if !valid_name(name) {
        return Err(format!("project name {name:?} may only contain letters, digits, '_', '-' and '.'"));
    }
    for (key, value) in
        [("src", &m.paths.src), ("include", &m.paths.include), ("tests", &m.paths.tests), ("build", &m.paths.build)]
    {
        if !is_plain_folder(value) {
            return Err(format!("paths.{key} = {value:?} must be a folder inside the project"));
        }
    }
    validate_toolchain(&m.toolchain)?;
    let v = &m.project.version;
    if v.is_empty()
        || v.contains("..")
        || !v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '_' | '-'))
    {
        return Err(format!("project version {v:?} may only contain letters, digits, '.', '+', '_' and '-'"));
    }
    for lib in m.link.libs.iter().chain(&m.link.windows) {
        if !link_name_ok(lib) {
            return Err(format!("link library {lib:?} may only contain letters, digits, '_', '+', '.' and '-'"));
        }
    }
    Ok(())
}

/// A dependency or project name: letters, digits, '_', '-' and '.'.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name != "."
        && name != ".."
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// (scheme, host) of a URL, refusing credentials. `None` if it is not `scheme://host...`.
pub fn url_parts(url: &str) -> Result<(String, String), String> {
    let (scheme, rest) = url.split_once("://").ok_or("is not a URL")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err("must not contain credentials".into());
    }
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    if host.is_empty() || url.chars().any(|c| c.is_control() || c == ' ') {
        return Err("is not a valid URL".into());
    }
    Ok((scheme.to_ascii_lowercase(), host.to_ascii_lowercase()))
}

pub fn is_loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "::1" | "localhost")
}

/// Plain http to this machine is for tests only: always allowed in unit
/// tests, otherwise only with CFORGE_ALLOW_LOOPBACK_HTTP=1 in the environment.
/// A downloaded-from-the-internet manifest must not be able to probe local services.
fn loopback_http_allowed() -> bool {
    cfg!(test) || std::env::var("CFORGE_ALLOW_LOOPBACK_HTTP").is_ok_and(|v| v == "1")
}

/// https, or (when allowed) http to this machine only.
pub fn check_transport(url: &str) -> Result<(), String> {
    check_transport_with(url, loopback_http_allowed())
}

pub fn check_transport_with(url: &str, allow_loopback_http: bool) -> Result<(), String> {
    let (scheme, host) = url_parts(url)?;
    match scheme.as_str() {
        "https" => Ok(()),
        "http" if allow_loopback_http && is_loopback(&host) => Ok(()),
        _ => Err("must use https".into()),
    }
}

/// Addresses that are this machine, a private or link-local network, shared
/// or reserved space, or multicast; also when an IPv6 address merely wraps one.
pub fn is_internal_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || v.is_multicast()
                || (o[0] == 100 && o[1] & 0xc0 == 64) // 100.64.0.0/10 shared address space
                || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0.0/24
                || (o[0] == 198 && o[1] & 0xfe == 18) // 198.18.0.0/15 benchmarking
                || o[0] >= 240 // reserved
        }
        IpAddr::V6(v) => {
            if v.is_loopback() || v.is_unspecified() {
                return true;
            }
            if let Some(v4) = v.to_ipv4() {
                return is_internal_ip(IpAddr::V4(v4)); // ::ffff:a.b.c.d and ::a.b.c.d
            }
            let s = v.segments();
            let embedded =
                |hi: u16, lo: u16| std::net::Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8);
            if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0, 0, 0, 0] {
                return is_internal_ip(IpAddr::V4(embedded(s[6], s[7]))); // NAT64
            }
            if s[0] == 0x2002 {
                return is_internal_ip(IpAddr::V4(embedded(s[1], s[2]))); // 6to4
            }
            v.is_loopback()
                || v.is_unspecified()
                || s[0] & 0xfe00 == 0xfc00
                || s[0] & 0xffc0 == 0xfe80
                || s[0] & 0xff00 == 0xff00
        }
    }
}

/// Hosts a public download must never reach: this machine and private
/// networks. Anything the system resolver might read as an address in an
/// unusual spelling (`127.1`, `2130706433`, `0x7f.0.0.1`) counts as internal.
pub fn is_internal_host(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    if h.is_empty() || h.contains('%') {
        return true;
    }
    if h == "localhost"
        || ["localhost", "local", "internal", "localdomain", "lan", "home", "corp"]
            .iter()
            .any(|t| h.ends_with(&format!(".{t}")))
    {
        return true;
    }
    if let Ok(ip) = h.parse::<std::net::IpAddr>() {
        return is_internal_ip(ip);
    }
    // looks numeric but is not a plain address: the resolver may still accept it
    h.chars().all(|c| c.is_ascii_hexdigit() || matches!(c, '.' | 'x'))
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn glob_ok(g: &str) -> bool {
    !g.is_empty()
        && !g.starts_with('-')
        && !g.contains('\\')
        && !g.chars().any(char::is_control)
        && Path::new(g)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir))
}

/// `NAME` or `NAME=value`, nothing the compiler could read as another option or a shell word.
fn define_ok(d: &str) -> bool {
    let (name, value) = d.split_once('=').unwrap_or((d, ""));
    let mut c = name.chars();
    c.next().is_some_and(|f| f.is_ascii_alphabetic() || f == '_')
        && c.all(|x| x.is_ascii_alphanumeric() || x == '_')
        && value.chars().all(|x| x.is_ascii_alphanumeric() || matches!(x, '_' | '.' | '+' | '-'))
}

fn strings(v: Option<&toml::Value>, what: &str) -> Result<Vec<String>, String> {
    let Some(v) = v else { return Ok(Vec::new()) };
    let arr = v.as_array().ok_or(format!("{what} must be a list of strings"))?;
    arr.iter().map(|x| x.as_str().map(String::from).ok_or(format!("{what} must be a list of strings"))).collect()
}

fn link_name_ok(lib: &str) -> bool {
    !lib.is_empty()
        && !lib.starts_with('-')
        && lib.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '.' | '-'))
}

/// `copy = { "scripts/x.h.prebuilt" = "x.h" }`: both paths stay inside the library's folder.
fn copies(v: Option<&toml::Value>) -> Result<Vec<(String, String)>, String> {
    let Some(v) = v else { return Ok(Vec::new()) };
    let t = v.as_table().ok_or("build.copy must be a table of \"from\" = \"to\" paths")?;
    let mut out = Vec::new();
    for (from, to) in t {
        let to = to.as_str().ok_or(format!("build.copy.{from:?} must be a path string"))?;
        if !glob_ok(from) || !glob_ok(to) || from.contains('*') {
            return Err(format!("build.copy {from:?} -> {to:?}: both must be plain paths inside the library's folder"));
        }
        out.push((from.clone(), to.to_string()));
    }
    Ok(out)
}

/// `patch = [{ file = "include/x.h", find = "old text", replace = "new text" }]`.
fn patches(v: Option<&toml::Value>) -> Result<Vec<(String, String, String)>, String> {
    let Some(v) = v else { return Ok(Vec::new()) };
    let list = v.as_array().ok_or("build.patch must be a list of { file, find, replace } tables")?;
    let mut out = Vec::new();
    for item in list {
        let t = item.as_table().ok_or("build.patch must be a list of { file, find, replace } tables")?;
        if let Some(k) = t.keys().find(|k| !["file", "find", "replace"].contains(&k.as_str())) {
            return Err(format!("build.patch has an unknown key {k:?} (known: file, find, replace)"));
        }
        let get = |k: &str| t.get(k).and_then(|x| x.as_str()).ok_or(format!("build.patch needs {k} = \"...\""));
        let (file, find, replace) = (get("file")?, get("find")?, get("replace")?);
        if !glob_ok(file) || file.contains('*') {
            return Err(format!("build.patch file {file:?} must be a plain path inside the library's folder"));
        }
        if find.is_empty() || find == replace {
            return Err(format!("build.patch for {file:?}: find must be text that differs from replace"));
        }
        out.push((file.to_string(), find.to_string(), replace.to_string()));
    }
    Ok(out)
}

/// `config = { HAVE_ZLIB = true, NAME = "text", N = 3 }`: values a generated header is filled with,
/// kept as text (`true` is "1", `false` is "0").
fn config(v: Option<&toml::Value>, key: &str) -> Result<Vec<(String, String)>, String> {
    let Some(v) = v else { return Ok(Vec::new()) };
    let t = v.as_table().ok_or(format!("build.{key} must be a table of NAME = value"))?;
    let mut out = Vec::new();
    for (name, val) in t {
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("build.{key} name {name:?} may only contain letters, digits and '_'"));
        }
        let text = match val {
            toml::Value::Boolean(b) => if *b { "1" } else { "0" }.to_string(),
            toml::Value::Integer(i) => i.to_string(),
            toml::Value::String(s) if !s.chars().any(char::is_control) => s.clone(),
            _ => return Err(format!("build.{key}.{name} must be true, false, a number or a one-line string")),
        };
        out.push((name.clone(), text));
    }
    Ok(out)
}

/// `requires = { fmt = "^11" }`: names of index libraries and their version requirements.
fn requires(v: Option<&toml::Value>) -> Result<Vec<(String, String)>, String> {
    let Some(v) = v else { return Ok(Vec::new()) };
    let t = v.as_table().ok_or("build.requires must be a table of name = \"version requirement\"")?;
    let mut out = Vec::new();
    for (name, req) in t {
        if !valid_name(name) {
            return Err(format!("build.requires name {name:?} may only contain letters, digits, '_', '-' and '.'"));
        }
        let req = req.as_str().ok_or(format!("build.requires.{name} must be a version requirement string"))?;
        crate::deps::index::Req::parse(req).map_err(|e| format!("build.requires.{name}: {e}"))?;
        out.push((name.clone(), req.to_string()));
    }
    Ok(out)
}

pub(crate) fn parse_dependency(name: &str, v: &toml::Value) -> Result<Dependency, String> {
    let bad = |msg: &str| format!("dependency {name:?}: {msg}");
    if !valid_name(name) {
        return Err(format!("dependency name {name:?} may only contain letters, digits, '_', '-' and '.'"));
    }
    // `fmt = "^11"` is short for `fmt = { version = "^11" }`.
    let short;
    let v = match v.as_str() {
        Some(req) => {
            short = toml::Value::Table(toml::Table::from_iter([("version".to_string(), req.into())]));
            &short
        }
        None => v,
    };
    let t = v
        .as_table()
        .ok_or_else(|| bad("must be a table such as { git = ..., tag = ... } or a version such as \"^1.2\""))?;
    let get =
        |k: &str| t.get(k).map(|x| x.as_str().map(String::from).ok_or_else(|| bad(&format!("{k} must be a string"))));
    let (git, url, sha, tag, rev) = (
        get("git").transpose()?,
        get("url").transpose()?,
        get("sha256").transpose()?,
        get("tag").transpose()?,
        get("rev").transpose()?,
    );
    let system = t
        .get("system")
        .map(|x| x.as_bool().ok_or_else(|| bad("system must be true or false")))
        .transpose()?
        .unwrap_or(false);
    let version = get("version").transpose()?;
    let kinds = [git.is_some(), url.is_some(), system, version.is_some()].iter().filter(|b| **b).count();
    if kinds != 1 {
        return Err(bad("needs exactly one of version, git, url or system = true"));
    }
    let source = if let Some(g) = git {
        let (scheme, host) = url_parts(&g).map_err(|e| bad(&format!("git url {e}")))?;
        let path = g.split_once("://").map_or("", |x| x.1).split_once('/').map_or("", |x| x.1);
        let parts: Vec<&str> = path.trim_end_matches('/').trim_end_matches(".git").split('/').collect();
        if scheme != "https" || host != "github.com" || parts.len() != 2 || parts.iter().any(|p| !valid_name(p)) {
            return Err(bad(
                "git sources must look like https://github.com/<owner>/<repo>; use url = ... for other hosts",
            ));
        }
        match (&tag, &rev) {
            (Some(tg), None)
                if !tg.is_empty()
                    && !tg.starts_with('-')
                    && tg.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '/'))
                    && !tg.contains("..") => {}
            (None, Some(r)) if is_hex(r, 40) => {}
            _ => {
                return Err(bad(
                    "git needs either tag = \"...\" or a full 40-character rev, not both, and no branch names",
                ))
            }
        }
        Source::Git { url: g, tag, rev }
    } else if let Some(u) = url {
        check_transport(&u).map_err(|e| bad(&format!("url {e}")))?;
        let h = sha.ok_or_else(|| bad("url dependencies need sha256 = \"<64 hex>\""))?;
        if !is_hex(&h, 64) {
            return Err(bad("sha256 must be 64 hex characters"));
        }
        Source::Url { url: u, sha256: h.to_ascii_lowercase() }
    } else if let Some(req) = version {
        crate::deps::index::Req::parse(&req).map_err(|e| bad(&e))?;
        Source::Index { req }
    } else {
        Source::System
    };
    let build = match t.get("build") {
        None => None,
        Some(b) => {
            let bt = b.as_table().ok_or_else(|| bad("build must be a table"))?;
            const KEYS: &[&str] = &[
                "sources",
                "include",
                "defines",
                "public_defines",
                "defines_windows",
                "public_defines_windows",
                "requires",
                "link",
                "link_windows",
                "copy",
                "generate",
                "patch",
                "config",
                "config_windows",
                "std",
            ];
            // A key this cforge does not know would otherwise do nothing; say so (a recipe
            // written for a newer cforge, or a typo, must not build quietly without it).
            if let Some(k) = bt.keys().find(|k| !KEYS.contains(&k.as_str())) {
                return Err(bad(&format!(
                    "unknown build key {k:?} (known: {}); a newer cforge may know it, try `cforge self-update`",
                    KEYS.join(", ")
                )));
            }
            let spec = BuildSpec {
                sources: strings(bt.get("sources"), "build.sources").map_err(|e| bad(&e))?,
                include: strings(bt.get("include"), "build.include").map_err(|e| bad(&e))?,
                defines: strings(bt.get("defines"), "build.defines").map_err(|e| bad(&e))?,
                public_defines: strings(bt.get("public_defines"), "build.public_defines").map_err(|e| bad(&e))?,
                defines_windows: strings(bt.get("defines_windows"), "build.defines_windows").map_err(|e| bad(&e))?,
                public_defines_windows: strings(bt.get("public_defines_windows"), "build.public_defines_windows")
                    .map_err(|e| bad(&e))?,
                requires: requires(bt.get("requires")).map_err(|e| bad(&e))?,
                copy: copies(bt.get("copy")).map_err(|e| bad(&e))?,
                generate: copies(bt.get("generate")).map_err(|e| bad(&e.replace("build.copy", "build.generate")))?,
                patch: patches(bt.get("patch")).map_err(|e| bad(&e))?,
                config: config(bt.get("config"), "config").map_err(|e| bad(&e))?,
                config_windows: config(bt.get("config_windows"), "config_windows").map_err(|e| bad(&e))?,
                link: strings(bt.get("link"), "build.link").map_err(|e| bad(&e))?,
                link_windows: strings(bt.get("link_windows"), "build.link_windows").map_err(|e| bad(&e))?,
                std: bt.get("std").and_then(|x| x.as_str()).map(String::from),
            };
            if let Some(l) = spec.link.iter().chain(&spec.link_windows).find(|l| !link_name_ok(l)) {
                return Err(bad(&format!(
                    "build link library {l:?} may only contain letters, digits, '_', '+', '.' and '-'"
                )));
            }
            let all_defines =
                [&spec.defines, &spec.public_defines, &spec.defines_windows, &spec.public_defines_windows];
            if let Some(d) = all_defines.into_iter().flatten().find(|d| !define_ok(d)) {
                return Err(bad(&format!(
                    "build define {d:?} must look like NAME or NAME=value (letters, digits, _ . + -)"
                )));
            }
            if let Some(g) = spec.sources.iter().chain(&spec.include).find(|g| !glob_ok(g)) {
                return Err(bad(&format!("build path {g:?} must stay inside the library's folder")));
            }
            Some(spec)
        }
    };
    Ok(Dependency { name: name.to_string(), source, build })
}

fn parse_table(t: &toml::Table) -> Result<Vec<Dependency>, String> {
    t.iter().map(|(k, v)| parse_dependency(k, v)).collect()
}

fn to_value(d: &Dependency) -> toml::Value {
    let mut t = toml::Table::new();
    match &d.source {
        Source::Git { url, tag, rev } => {
            t.insert("git".into(), url.clone().into());
            if let Some(x) = tag {
                t.insert("tag".into(), x.clone().into());
            }
            if let Some(x) = rev {
                t.insert("rev".into(), x.clone().into());
            }
        }
        Source::Url { url, sha256 } => {
            t.insert("url".into(), url.clone().into());
            t.insert("sha256".into(), sha256.clone().into());
        }
        Source::Index { req } => {
            t.insert("version".into(), req.clone().into());
        }
        Source::System => {
            t.insert("system".into(), true.into());
        }
    }
    if let Some(b) = &d.build {
        let mut bt = toml::Table::new();
        let list = |v: &[String]| toml::Value::Array(v.iter().cloned().map(toml::Value::String).collect());
        if !b.sources.is_empty() {
            bt.insert("sources".into(), list(&b.sources));
        }
        if !b.include.is_empty() {
            bt.insert("include".into(), list(&b.include));
        }
        if !b.defines.is_empty() {
            bt.insert("defines".into(), list(&b.defines));
        }
        if !b.public_defines.is_empty() {
            bt.insert("public_defines".into(), list(&b.public_defines));
        }
        if !b.defines_windows.is_empty() {
            bt.insert("defines_windows".into(), list(&b.defines_windows));
        }
        if !b.public_defines_windows.is_empty() {
            bt.insert("public_defines_windows".into(), list(&b.public_defines_windows));
        }
        if !b.copy.is_empty() {
            let c = b.copy.iter().map(|(f, t)| (f.clone(), toml::Value::String(t.clone())));
            bt.insert("copy".into(), toml::Value::Table(c.collect()));
        }
        if !b.patch.is_empty() {
            let items = b.patch.iter().map(|(f, a, r)| {
                let t = [("file", f), ("find", a), ("replace", r)];
                toml::Value::Table(t.iter().map(|(k, v)| (k.to_string(), toml::Value::String((*v).clone()))).collect())
            });
            bt.insert("patch".into(), toml::Value::Array(items.collect()));
        }
        for (key, pairs) in [("generate", &b.generate), ("config", &b.config), ("config_windows", &b.config_windows)] {
            if !pairs.is_empty() {
                let c = pairs.iter().map(|(f, t)| (f.clone(), toml::Value::String(t.clone())));
                bt.insert(key.into(), toml::Value::Table(c.collect()));
            }
        }
        if !b.link.is_empty() {
            bt.insert("link".into(), list(&b.link));
        }
        if !b.link_windows.is_empty() {
            bt.insert("link_windows".into(), list(&b.link_windows));
        }
        if !b.requires.is_empty() {
            let r = b.requires.iter().map(|(n, v)| (n.clone(), toml::Value::String(v.clone())));
            bt.insert("requires".into(), toml::Value::Table(r.collect()));
        }
        if let Some(s) = &b.std {
            bt.insert("std".into(), s.clone().into());
        }
        t.insert("build".into(), bt.into());
    }
    t.into()
}

impl Manifest {
    pub fn dependencies(&self) -> Result<Vec<Dependency>, String> {
        parse_table(&self.dependencies)
    }
    pub fn dev_dependencies(&self) -> Result<Vec<Dependency>, String> {
        parse_table(&self.dev_dependencies)
    }
    pub fn add_dependency(&mut self, dev: bool, d: &Dependency) {
        let table = if dev { &mut self.dev_dependencies } else { &mut self.dependencies };
        table.insert(d.name.clone(), to_value(d));
    }
    pub fn remove_dependency(&mut self, name: &str) -> bool {
        let a = self.dependencies.remove(name).is_some();
        let b = self.dev_dependencies.remove(name).is_some();
        a || b
    }

    pub fn new(name: &str, lang: Lang, kind: Kind, standard: Option<&str>) -> Manifest {
        Manifest {
            project: Project {
                name: name.to_string(),
                version: default_version(),
                language: lang,
                standard: standard.unwrap_or(default_standard(lang)).to_string(),
                kind,
                description: None,
                maintainer: None,
                license: None,
            },
            toolchain: Toolchain::default(),
            paths: default_paths(),
            link: Link::default(),
            build: Build::default(),
            dependencies: toml::Table::new(),
            dev_dependencies: toml::Table::new(),
        }
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let text = toml::to_string_pretty(self).map_err(|e| format!("{FILE}: {e}"))?;
        std::fs::write(dir.join(FILE), text).map_err(|e| format!("{FILE}: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest_with(deps: &str) -> Result<Manifest, String> {
        let d = temp(&format!("deps{}", deps.len()));
        std::fs::write(
            d.join("cforge.toml"),
            format!("[project]\nname = \"demo\"\nlanguage = \"c\"\nkind = \"bin\"\n\n[dependencies]\n{deps}\n"),
        )
        .unwrap();
        load(&d)
    }

    const H64: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn dependency_entries_parse_all_three_kinds() {
        let m = manifest_with(&format!(
            "fmt = {{ git = \"https://github.com/fmtlib/fmt\", tag = \"10.2.1\" }}\nzlib = {{ url = \"https://x.test/z.tar.gz\", sha256 = \"{H64}\" }}\nsqlite3 = {{ system = true }}\n"
        ))
        .unwrap();
        let deps = m.dependencies().unwrap();
        let get = |n: &str| deps.iter().find(|d| d.name == n).unwrap().source.clone();
        assert!(matches!(get("fmt"), Source::Git { tag: Some(t), .. } if t == "10.2.1"));
        assert!(matches!(get("zlib"), Source::Url { sha256, .. } if sha256 == H64));
        assert_eq!(get("sqlite3"), Source::System);
    }

    #[test]
    fn dependency_needs_exactly_one_source() {
        for bad in [
            "a = {}",
            "a = { git = \"https://github.com/o/r\", tag = \"1\", url = \"https://x.test/a\", sha256 = \"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\" }",
            "a = { system = true, git = \"https://github.com/o/r\", tag = \"1\" }",
        ] {
            assert!(manifest_with(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn git_dependency_needs_a_tag_or_a_40_hex_rev_and_a_github_url() {
        let rev = "0123456789abcdef0123456789abcdef01234567";
        for bad in [
            "a = { git = \"https://github.com/o/r\" }".to_string(),
            format!("a = {{ git = \"https://github.com/o/r\", tag = \"1\", rev = \"{rev}\" }}"),
            "a = { git = \"https://github.com/o/r\", rev = \"main\" }".to_string(),
            "a = { git = \"https://example.com/o/r\", tag = \"1\" }".to_string(),
            "a = { git = \"https://github.com/o/r\", tag = \"-x\" }".to_string(),
        ] {
            assert!(manifest_with(&bad).is_err(), "{bad}");
        }
        assert!(manifest_with(&format!("a = {{ git = \"https://github.com/o/r.git\", rev = \"{rev}\" }}")).is_ok());
    }

    #[test]
    fn url_dependency_needs_https_and_a_64_hex_sha256() {
        for bad in [
            format!("a = {{ url = \"http://example.com/a.tgz\", sha256 = \"{H64}\" }}"),
            "a = { url = \"https://example.com/a.tgz\", sha256 = \"abc\" }".to_string(),
            format!("a = {{ url = \"https://u:p@example.com/a.tgz\", sha256 = \"{H64}\" }}"),
            "a = { url = \"https://example.com/a.tgz\" }".to_string(),
        ] {
            assert!(manifest_with(&bad).is_err(), "{bad}");
        }
        assert!(manifest_with(&format!("a = {{ url = \"http://127.0.0.1:8080/a.tgz\", sha256 = \"{H64}\" }}")).is_ok());
    }

    #[test]
    fn loopback_http_needs_the_opt_in_and_internal_hosts_are_recognised() {
        assert!(check_transport_with("http://127.0.0.1:9/a", true).is_ok());
        assert!(check_transport_with("http://127.0.0.1:9/a", false).is_err());
        assert!(check_transport_with("https://example.com/a", false).is_ok());
        for internal in [
            "127.0.0.1",
            "localhost",
            "foo.localhost",
            "10.1.2.3",
            "192.168.0.9",
            "172.16.5.5",
            "169.254.169.254",
            "::1",
            "fd00::1",
            "fe80::1",
            "0.0.0.0",
            "printer.local",
        ] {
            assert!(is_internal_host(internal), "{internal}");
        }
        for public in ["github.com", "8.8.8.8", "2606:4700::1111", "172.32.0.1"] {
            assert!(!is_internal_host(public), "{public}");
        }
    }

    #[test]
    fn internal_hosts_are_recognised_in_every_spelling_the_system_resolver_accepts() {
        for sneaky in [
            "127.1",
            "2130706433",
            "0x7f.0.0.1",
            "0177.0.0.1",
            "localhost.",
            "LOCALHOST",
            "::ffff:127.0.0.1",
            "::ffff:7f00:1",
            "::127.0.0.1",
            "100.64.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "198.18.0.1",
            "192.0.0.5",
            "240.0.0.1",
            "ff02::1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::1",
            "fe80::1%en0",
            "metadata.google.internal",
            "box.localdomain",
        ] {
            assert!(is_internal_host(sneaky), "{sneaky}");
        }
        for fine in
            ["github.com", "objects.githubusercontent.com", "1.1.1.1", "2606:4700:4700::1111", "a1b2.example.org"]
        {
            assert!(!is_internal_host(fine), "{fine}");
        }
    }

    #[test]
    fn dependency_names_and_build_globs_are_validated() {
        for bad in [
            "\"-x\" = { system = true }",
            "\"a b\" = { system = true }",
            "\"../x\" = { system = true }",
            "demo = { system = true }",
        ] {
            assert!(manifest_with(bad).is_err(), "{bad}");
        }
        for bad in ["sources = [\"../x.c\"]", "sources = [\"/etc/x.c\"]", "include = [\"..\"]", "sources = [\"-x.c\"]"]
        {
            let text = format!("z = {{ url = \"https://x.test/z\", sha256 = \"{H64}\", build = {{ {bad} }} }}");
            assert!(manifest_with(&text).is_err(), "{bad}");
        }
        let ok = format!("z = {{ url = \"https://x.test/z\", sha256 = \"{H64}\", build = {{ sources = [\"src/*.c\"], include = [\".\"] }} }}");
        assert!(manifest_with(&ok).is_ok());
    }

    #[test]
    fn add_and_remove_round_trip_through_the_file() {
        let d = temp("addrem");
        let mut m = Manifest::new("demo", Lang::C, Kind::Bin, None);
        let dep = Dependency {
            name: "zlib".into(),
            source: Source::Url { url: "https://x.test/z.tar.gz".into(), sha256: H64.into() },
            build: Some(BuildSpec { sources: vec!["*.c".into()], include: vec![".".into()], ..Default::default() }),
        };
        m.add_dependency(false, &dep);
        m.save(&d).unwrap();
        let back = load(&d).unwrap();
        assert_eq!(back.dependencies().unwrap(), vec![dep]);
        let mut back = back;
        assert!(back.remove_dependency("zlib"));
        assert!(!back.remove_dependency("zlib"));
    }

    fn with_toolchain(label: &str, toolchain: &str) -> Result<Manifest, String> {
        let d = temp(label);
        std::fs::write(
            d.join("cforge.toml"),
            format!("[project]\nname = \"demo\"\nlanguage = \"c\"\nkind = \"bin\"\n[toolchain]\n{toolchain}\n"),
        )
        .unwrap();
        load(&d)
    }

    #[test]
    fn a_managed_compiler_names_zig_and_a_scope_and_round_trips() {
        let m = with_toolchain("managed", "managed = \"zig@0.17.1\"\nscope = \"isolated\"").unwrap();
        assert_eq!(m.toolchain.managed.as_deref(), Some("zig@0.17.1"));
        let d = temp("managedsave");
        m.save(&d).unwrap();
        assert_eq!(load(&d).unwrap().toolchain.scope.as_deref(), Some("isolated"));
        assert!(with_toolchain("managed-default", "managed = \"zig\"").is_ok());
    }

    #[test]
    fn a_bad_managed_setting_is_refused_with_the_reason() {
        for (toml, why) in [
            ("managed = \"gcc\"", "not a managed compiler"),
            ("managed = \"zig@9.9\"", "must look like"),
            ("managed = \"zig@../x\"", "must look like"),
            ("managed = \"zig\"\nscope = \"global\"", "shared"),
            ("managed = \"zig\"\nscope = \"/tmp/x\"", "shared"),
            ("scope = \"shared\"", "only applies together with managed"),
            ("managed = \"zig\"\nc = \"gcc\"", "cannot be combined"),
        ] {
            let e = with_toolchain("badmanaged", toml).unwrap_err();
            assert!(e.contains(why), "{toml}: {e}");
        }
    }

    #[test]
    fn same_name_in_dependencies_and_dev_dependencies_is_an_error() {
        let d = temp("dup");
        std::fs::write(
            d.join("cforge.toml"),
            "[project]\nname = \"demo\"\nlanguage = \"c\"\nkind = \"bin\"\n[dependencies]\nm = { system = true }\n[dev-dependencies]\nm = { system = true }\n",
        )
        .unwrap();
        assert!(load(&d).is_err());
    }

    #[test]
    fn dependency_error_does_not_echo_control_characters() {
        let e = manifest_with("a = { url = \"https://x.test/\\u001b[31m\", sha256 = \"zz\" }").unwrap_err();
        assert!(!e.chars().any(char::is_control), "{e:?}");
    }

    #[test]
    fn link_libraries_must_be_plain_names() {
        for bad in ["-Wl,-e,x", "a b", "", "x\u{1b}", "../x"] {
            let mut m = Manifest::new("demo", Lang::C, Kind::Bin, None);
            m.link.libs = vec![bad.to_string()];
            assert!(validate_names(&m).is_err(), "{bad:?}");
        }
        let mut m = Manifest::new("demo", Lang::C, Kind::Bin, None);
        m.link.libs = vec!["m".into(), "stdc++".into()];
        assert!(validate_names(&m).is_ok());
    }

    #[test]
    fn folder_error_does_not_echo_control_characters() {
        let mut m = Manifest::new("demo", Lang::C, Kind::Bin, None);
        m.paths.src = "a\u{1b}[31mb".to_string();
        let e = validate_names(&m).unwrap_err();
        assert!(!e.chars().any(char::is_control), "{e:?}");
    }

    fn temp(label: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("cforge_manifest_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_version_that_could_climb_out_of_an_archive_or_print_escapes_is_refused() {
        for bad in ["1/../../x", "1\\2", "1\u{1b}[31m", "", "..", "1 2", "a\nb"] {
            let d = temp("version");
            let body = format!("[project]\nname = \"hi\"\nversion = {bad:?}\nlanguage = \"c\"\nkind = \"bin\"\n");
            std::fs::write(d.join("cforge.toml"), body).unwrap();
            let e = load(&d).unwrap_err();
            assert!(e.contains("version"), "{bad:?}: {e}");
        }
        let d = temp("version_ok");
        std::fs::write(
            d.join("cforge.toml"),
            "[project]\nname = \"hi\"\nversion = \"1.2.3-rc.1+build_5\"\nlanguage = \"c\"\nkind = \"bin\"\n",
        )
        .unwrap();
        assert!(load(&d).is_ok());
    }

    #[test]
    fn load_reads_minimal_manifest() {
        let d = temp("min");
        std::fs::write(d.join("cforge.toml"), "[project]\nname = \"hi\"\nlanguage = \"cpp\"\nkind = \"bin\"\n")
            .unwrap();
        let m = load(&d).unwrap();
        assert_eq!(m.project.name, "hi");
        assert_eq!(m.project.standard, "c++17");
        assert_eq!(m.paths.src, "src");
        assert_eq!(m.paths.tests, "tests");
    }

    #[test]
    fn build_table_reads_and_rejects_bad_values() {
        let head = "[project]\nname = \"hi\"\nlanguage = \"cpp\"\nkind = \"bin\"\n";
        let load_with = |tag: &str, build: &str| {
            let d = temp(tag);
            std::fs::write(d.join("cforge.toml"), format!("{head}[build]\n{build}")).unwrap();
            load(&d)
        };
        let m =
            load_with("b-ok", "include = [\"src\", \"third/party\"]\ndefines = [\"A\", \"V=\\\"2.0\\\"\"]\n").unwrap();
        assert_eq!(m.build.include, ["src", "third/party"]);
        assert_eq!(m.build.defines, ["A", "V=\"2.0\""]);
        for bad in [
            "include = [\"../x\"]",
            "include = [\"/abs\"]",
            "include = [\"-Ox\"]",
            "defines = [\"-DX\"]",
            "defines = [\"\"]",
            "defines = [\"A B\"]",
            "incldue = [\"src\"]",
        ] {
            assert!(load_with("b-bad", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn save_then_load_round_trips() {
        let d = temp("rt");
        let m = Manifest::new("lib1", Lang::C, Kind::HeaderOnly, Some("c11"));
        m.save(&d).unwrap();
        let back = load(&d).unwrap();
        assert_eq!(back.project.name, "lib1");
        assert_eq!(back.project.kind, Kind::HeaderOnly);
        assert_eq!(back.project.standard, "c11");
        assert_eq!(back.project.language, Lang::C);
    }

    #[test]
    fn validate_standard_rejects_cpp99_listing_valid_ones() {
        let e = validate_standard(Lang::Cpp, "c++99").unwrap_err();
        assert!(e.contains("c++17") && e.contains("c++99"), "{e}");
    }

    #[test]
    fn c_standards_do_not_accept_cpp_values() {
        assert!(validate_standard(Lang::C, "c++17").is_err());
        assert!(validate_standard(Lang::C, "c23").is_ok());
        assert!(validate_standard(Lang::Cpp, "c17").is_err());
    }

    #[test]
    fn load_error_names_file_and_problem() {
        let d = temp("bad");
        std::fs::write(d.join("cforge.toml"), "this is = = not toml").unwrap();
        let e = load(&d).unwrap_err();
        assert!(e.starts_with("cforge.toml"), "{e}");
    }

    #[test]
    fn load_rejects_invalid_standard_in_file() {
        let d = temp("badstd");
        std::fs::write(
            d.join("cforge.toml"),
            "[project]\nname = \"x\"\nlanguage = \"cpp\"\nkind = \"bin\"\nstandard = \"c++99\"\n",
        )
        .unwrap();
        assert!(load(&d).unwrap_err().contains("c++99"));
    }

    #[test]
    fn unknown_dependencies_table_is_preserved_on_save() {
        let d = temp("deps");
        std::fs::write(
            d.join("cforge.toml"),
            "[project]\nname = \"x\"\nlanguage = \"c\"\nkind = \"bin\"\n[dependencies]\nzlib = { url = \"https://x.test/z.tgz\", sha256 = \"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\" }\n",
        )
        .unwrap();
        let m = load(&d).unwrap();
        m.save(&d).unwrap();
        let text = std::fs::read_to_string(d.join("cforge.toml")).unwrap();
        assert!(text.contains("zlib") && text.contains("sha256"), "{text}");
    }

    #[test]
    fn load_rejects_unsafe_paths_and_names() {
        for (field, value) in [
            ("build", "../outside"),
            ("build", "/abs/path"),
            ("build", ""),
            ("include", "-Ievil"),
            ("src", "a/../../b"),
            ("build", "./build"),
            ("build", "a\\nb"),
            ("tests", "/etc"),
        ] {
            let d = temp(&format!("path_{}", value.len() + field.len()));
            let text = "[project]\nname = \"x\"\nlanguage = \"c\"\nkind = \"bin\"\n[paths]\nsrc = \"src\"\ninclude = \"include\"\ntests = \"tests\"\nbuild = \"build\"\n"
            .to_string()
            .replace(&format!("{field} = \""), &format!("{field} = \"{value}\"\n#"));
            std::fs::write(d.join("cforge.toml"), text).unwrap();
            let e = load(&d).unwrap_err();
            assert!(e.contains("paths") && e.contains(field), "{field}={value:?}: {e}");
        }
        for bad in ["../x", "a/b", "-rf", "", ".", "..", "a b"] {
            let d = temp(&format!("name_{}", bad.len()));
            std::fs::write(
                d.join("cforge.toml"),
                format!("[project]\nname = \"{bad}\"\nlanguage = \"c\"\nkind = \"bin\"\n"),
            )
            .unwrap();
            assert!(load(&d).unwrap_err().contains("name"), "{bad:?} accepted");
        }
    }

    #[test]
    fn requires_and_public_defines_are_read_written_and_checked() {
        let t: toml::Table = toml::from_str(
            "log = { version = \"1\", build = { sources = [\"*.c\"], public_defines = [\"LOG_X\", \"LOG_V=2\"], defines_windows = [\"W=1\"], public_defines_windows = [\"WP\"], copy = { \"a.in\" = \"a.h\" }, link = [\"m\"], link_windows = [\"ws2_32\"], requires = { fmt = \">=10, <13\" } } }",
        )
        .unwrap();
        let d = parse_table(&t).unwrap();
        let b = d[0].build.as_ref().unwrap();
        assert_eq!(b.copy, [("a.in".to_string(), "a.h".to_string())]);
        assert_eq!(b.public_defines, ["LOG_X", "LOG_V=2"]);
        assert_eq!(
            (&b.defines_windows[..], &b.public_defines_windows[..]),
            (&["W=1".to_string()][..], &["WP".to_string()][..])
        );
        assert_eq!((&b.link[..], &b.link_windows[..]), (&["m".to_string()][..], &["ws2_32".to_string()][..]));
        assert_eq!(b.requires, [("fmt".to_string(), ">=10, <13".to_string())]);
        assert_eq!(&parse_dependency("log", &to_value(&d[0])).unwrap(), &d[0], "it survives a round trip");
        for (bad, why) in [
            ("requires = { fmt = 11 }", "requires"),
            ("requires = { \"a/b\" = \"1\" }", "requires"),
            ("requires = { fmt = \"^x\" }", "requires"),
            ("requires = [\"fmt\"]", "requires"),
            ("public_defines = [\"-DX\"]", "define"),
            ("sorces = [\"*.c\"]", "unknown build key"),
            ("defines_windows = [\"-DX\"]", "define"),
            ("public_defines_windows = [\"X=a b\"]", "define"),
            ("copy = { \"../a\" = \"b\" }", "copy"),
            ("copy = { a = \"/etc/b\" }", "copy"),
            ("copy = { a = 1 }", "copy"),
            ("link = [\"-lm\"]", "link"),
            ("link_windows = [\"a b\"]", "link"),
        ] {
            let t: toml::Table = toml::from_str(&format!("a = {{ version = \"1\", build = {{ {bad} }} }}")).unwrap();
            let e = parse_table(&t).unwrap_err();
            assert!(e.contains(why), "{bad}: {e}");
        }
    }

    #[test]
    fn generate_and_config_are_read_written_and_checked() {
        let t: toml::Table = toml::from_str(
            "g = { version = \"1\", build = { sources = [\"*.c\"], generate = { \"c.h.in\" = \"c.h\" }, config = { HAVE_Z = true, OFF_ONE = false, N = 3, DIR = \"/t\" }, config_windows = { W = true } } }",
        )
        .unwrap();
        let d = parse_table(&t).unwrap();
        let b = d[0].build.as_ref().unwrap();
        assert_eq!(b.generate, [("c.h.in".to_string(), "c.h".to_string())]);
        let cfg: std::collections::HashMap<_, _> = b.config.iter().cloned().collect();
        assert_eq!(
            (cfg["HAVE_Z"].as_str(), cfg["OFF_ONE"].as_str(), cfg["N"].as_str(), cfg["DIR"].as_str()),
            ("1", "0", "3", "/t")
        );
        assert_eq!(b.config_windows, [("W".to_string(), "1".to_string())]);
        assert_eq!(&parse_dependency("g", &to_value(&d[0])).unwrap(), &d[0], "it survives a round trip");
        for (bad, why) in [
            ("generate = { \"../a\" = \"b\" }", "generate"),
            ("generate = { a = \"/etc/b\" }", "generate"),
            ("generate = [\"a\"]", "generate"),
            ("config = { \"A B\" = true }", "config"),
            ("config = { A = 1.5 }", "config"),
            ("config = { A = [1] }", "config"),
            ("config_windows = { A = \"x\\ny\" }", "config_windows"),
            ("config = [\"A\"]", "config"),
        ] {
            let t: toml::Table = toml::from_str(&format!("a = {{ version = \"1\", build = {{ {bad} }} }}")).unwrap();
            let e = parse_table(&t).unwrap_err();
            assert!(e.contains(why), "{bad}: {e}");
        }
    }

    #[test]
    fn patch_is_read_written_and_checked() {
        let t: toml::Table = toml::from_str(
            "p = { version = \"1\", build = { patch = [{ file = \"inc/a.h\", find = \"x = 1;\", replace = \"x = 2;\" }, { file = \"b.h\", find = \"#include <a>\", replace = \"#include <a>\\n#include <b>\" }] } }",
        )
        .unwrap();
        let d = parse_table(&t).unwrap();
        let b = d[0].build.as_ref().unwrap();
        assert_eq!(b.patch[0], ("inc/a.h".to_string(), "x = 1;".to_string(), "x = 2;".to_string()));
        assert_eq!(b.patch.len(), 2);
        assert_eq!(&parse_dependency("p", &to_value(&d[0])).unwrap(), &d[0], "it survives a round trip");
        for bad in [
            "patch = [\"a\"]",
            "patch = { file = \"a\" }",
            "patch = [{ file = \"a.h\", find = \"x\" }]",
            "patch = [{ file = \"../a.h\", find = \"x\", replace = \"y\" }]",
            "patch = [{ file = \"*.h\", find = \"x\", replace = \"y\" }]",
            "patch = [{ file = \"a.h\", find = \"\", replace = \"y\" }]",
            "patch = [{ file = \"a.h\", find = \"x\", replace = \"x\" }]",
            "patch = [{ file = \"a.h\", find = \"x\", replace = \"y\", more = 1 }]",
        ] {
            let t: toml::Table = toml::from_str(&format!("a = {{ version = \"1\", build = {{ {bad} }} }}")).unwrap();
            let e = parse_table(&t).unwrap_err();
            assert!(e.contains("patch"), "{bad}: {e}");
        }
    }

    #[test]
    fn a_version_string_is_a_library_from_the_index() {
        let t: toml::Table =
            toml::from_str("fmt = \"^11\"\nzlib = { version = \">=1.2, <2\", build = { defines = [\"A\", \"B=1\"] } }")
                .unwrap();
        let d = parse_table(&t).unwrap();
        let fmt = d.iter().find(|d| d.name == "fmt").unwrap();
        assert_eq!(fmt.source, Source::Index { req: "^11".into() });
        let z = d.iter().find(|d| d.name == "zlib").unwrap();
        assert_eq!(z.build.as_ref().unwrap().defines, ["A", "B=1"]);
        let back = parse_dependency("zlib", &to_value(z)).unwrap();
        assert_eq!(&back, z, "it survives being written and read again");
    }

    #[test]
    fn bad_versions_and_defines_are_refused() {
        for (text, why) in [
            ("a = \"nonsense\"", "version requirement"),
            ("a = { version = \"1\", git = \"https://github.com/o/a\", tag = \"1\" }", "exactly one"),
            ("a = { version = \"1\", build = { defines = [\"-DX\"] } }", "define"),
            ("a = { version = \"1\", build = { defines = [\"X=a b\"] } }", "define"),
            ("a = { version = \"1\", build = { defines = [\"X=$(y)\"] } }", "define"),
        ] {
            let t: toml::Table = toml::from_str(text).unwrap();
            let e = parse_table(&t).unwrap_err();
            assert!(e.contains(why), "{text}: {e}");
        }
    }
}
