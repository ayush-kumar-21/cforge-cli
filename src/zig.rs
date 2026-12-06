//! The managed compiler: zig, which cforge downloads itself.
//!
//! `zig cc` and `zig c++` are complete C and C++ compilers that bring their
//! own C library, C++ library and linker, so a machine needs nothing else: no
//! `sudo`, no OS package manager, no Xcode. A project opts in with
//! `[toolchain] managed = "zig@0.17.1"`; where the copy lives is its `scope`:
//!
//! - `shared` (the default): one copy in cforge's cache, used by every project
//!   that names that version, like `uv python install`.
//! - `isolated`: a private copy for this project, also kept in cforge's cache
//!   (keyed by the project's location). Nothing inside a project folder is
//!   ever executed, so a checkout cannot ship its own "compiler".
//!
//! No `managed` setting means the system compiler (the global choice).
//!
//! What gets installed is fixed by the table below: version, platform and the
//! SHA-256 of the archive, all compiled into cforge. The address is always
//! `https://ziglang.org/...`; nothing about it comes from a project.
use crate::manifest::{Lang, Toolchain};
use crate::zig_table::TABLE;
use std::path::{Path, PathBuf};

pub const DEFAULT_VERSION: &str = "0.17.1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Shared,
    Isolated,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Shared => "shared",
            Scope::Isolated => "isolated",
        }
    }
}

/// The scope a manifest asks for; shared when it names none.
pub fn scope_of(t: &Toolchain) -> Scope {
    if t.scope.as_deref() == Some("isolated") {
        Scope::Isolated
    } else {
        Scope::Shared
    }
}

/// `zig` or `zig@<major.minor.patch>`, as the version it names. Any version
/// is accepted here; whether cforge can install it is `want_hash`'s question.
pub fn parse_spec(spec: &str) -> Result<String, String> {
    let version = match spec.split_once('@') {
        None if spec == "zig" => DEFAULT_VERSION,
        Some(("zig", v)) => v,
        _ => return Err(format!("{spec:?} is not a managed compiler; write zig or zig@<major.minor.patch>")),
    };
    let parts: Vec<&str> = version.split('.').collect();
    let plain = parts.len() == 3
        && parts.iter().all(|p| !p.is_empty() && p.len() <= 4 && p.bytes().all(|b| b.is_ascii_digit()));
    if !plain {
        return Err(format!("{spec:?} is not a managed compiler; the version must look like 0.17.1"));
    }
    Ok(version.to_string())
}

/// The SHA-256 an archive must have: the one built into cforge, or for a
/// version it does not list, the one the person gave with `--sha256` (their
/// own decision to trust it, taken from ziglang.org's download index).
fn want_hash(version: &str, platform: &str, given: Option<&str>) -> Result<String, String> {
    let known = TABLE.iter().find(|(v, p, _)| *v == version && *p == platform).map(|(_, _, h)| *h);
    let given = match given {
        None => None,
        Some(h) if h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()) => Some(h.to_ascii_lowercase()),
        Some(_) => return Err("--sha256 must be 64 hex characters".into()),
    };
    match (known, given) {
        (Some(k), Some(g)) if k != g => Err(format!(
            "--sha256 does not match the checksum built into cforge for zig {version} on {platform}; a release never changes, so one of them is wrong (cforge's comes from ziglang.org's index)"
        )),
        (Some(k), _) => Ok(k.to_string()),
        (None, Some(g)) => Ok(g),
        (None, None) => Err(format!(
            "zig {version} is not one this cforge lists. To install it anyway, give the SHA-256 of the {platform} archive from https://ziglang.org/download/index.json: cforge toolchain install zig@{version} --sha256 <hex>"
        )),
    }
}

/// The platform part of a zig download name, such as `aarch64-macos`.
pub fn platform_key() -> Result<String, String> {
    let os = match std::env::consts::OS {
        "macos" => "macos",
        "linux" => "linux",
        "windows" => "windows",
        other => return Err(format!("there is no managed compiler for {other}; use the system compiler")),
    };
    match std::env::consts::ARCH {
        a @ ("x86_64" | "aarch64") => Ok(format!("{a}-{os}")),
        other => Err(format!("there is no managed compiler for {other} processors; use the system compiler")),
    }
}

fn url(version: &str, platform: &str) -> String {
    let ext = if platform.ends_with("windows") { "zip" } else { "tar.xz" };
    format!("https://ziglang.org/download/{version}/zig-{platform}-{version}.{ext}")
}

fn root(scope: Scope) -> PathBuf {
    let base = crate::deps::cache_root().join("toolchains");
    match scope {
        Scope::Shared => base,
        Scope::Isolated => {
            let here = std::env::current_dir().unwrap_or_default();
            let here = std::fs::canonicalize(&here).unwrap_or(here);
            base.join("isolated").join(&crate::sha256::hex(here.to_string_lossy().as_bytes())[..16])
        }
    }
}

pub fn dir(version: &str, scope: Scope) -> PathBuf {
    root(scope).join(format!("zig-{version}"))
}

fn program_name() -> &'static str {
    if cfg!(windows) {
        "zig.exe"
    } else {
        "zig"
    }
}

pub fn binary(version: &str, scope: Scope) -> PathBuf {
    dir(version, scope).join(program_name())
}

/// Where zig keeps what it builds for itself (its C++ library, for one), so
/// that stays inside cforge's cache.
pub fn cache_dir() -> PathBuf {
    crate::deps::cache_root().join("zig-cache")
}

/// Whether a step's program is a managed zig, which then needs `cache_dir`.
pub fn is_zig(program: &str) -> bool {
    Path::new(program).file_stem().is_some_and(|s| s == "zig")
        && Path::new(program).starts_with(crate::deps::cache_root())
}

pub fn installed(version: &str, scope: Scope) -> bool {
    binary(version, scope).is_file() && dir(version, scope).join(".cforge-ok").is_file()
}

/// Downloads and installs zig `version` unless it is there already; returns
/// the program. Refuses when the network is forbidden (`--frozen`).
pub fn install(version: &str, scope: Scope, sha256: Option<&str>) -> Result<PathBuf, String> {
    let platform = platform_key()?;
    let want = want_hash(version, &platform, sha256)?;
    if installed(version, scope) {
        return Ok(binary(version, scope));
    }
    if crate::deps::Policy::from_flags() == crate::deps::Policy::Frozen {
        return Err(format!(
            "zig {version} is not installed and --frozen forbids the network; run `cforge toolchain install zig@{version}` first"
        ));
    }
    let base = root(scope);
    std::fs::create_dir_all(&base).map_err(|e| format!("{}: {e}", base.display()))?;
    let _lock = crate::deps::build::BuildLock::acquire(base.join(format!("zig-{version}.lock")))?;
    if installed(version, scope) {
        return Ok(binary(version, scope)); // another cforge finished while this one waited
    }
    // With the lock held, a partial folder for this version belongs to a run that was killed.
    if let Ok(entries) = std::fs::read_dir(&base) {
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().starts_with(&format!("zig-{version}.partial-")) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    crate::platform::status(&format!("Downloading zig {version} for {platform} (about 55-100 MB) from ziglang.org"));
    let bytes = crate::deps::fetch::download(&url(version, &platform), false)?;
    crate::platform::status("Unpacking");
    unpack_verified(&base, &dir(version, scope), version, &want, bytes)?;
    let bin = binary(version, scope);
    let ran = crate::platform::run_capture(&bin.to_string_lossy(), &["version"]);
    if ran.as_deref().map(str::trim) != Some(version) {
        let _ = std::fs::remove_dir_all(dir(version, scope));
        return Err(format!("the installed zig did not report version {version} (it said {ran:?})"));
    }
    crate::platform::status(&format!("Installed zig {version} ({})", scope.as_str()));
    Ok(bin)
}

/// Checks the download against `want`, unpacks it beside `target`, and moves
/// it into place only when it is whole, so a failure leaves nothing that looks
/// installed.
fn unpack_verified(base: &Path, target: &Path, version: &str, want: &str, bytes: Vec<u8>) -> Result<(), String> {
    let got = crate::sha256::hex(&bytes);
    if got != want {
        return Err(format!(
            "the zig {version} download does not match the checksum built into cforge (got {got}, expected {want}); refusing to install it"
        ));
    }
    let partial = base.join(format!("zig-{version}.partial-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&partial);
    crate::deps::archive::extract_with(&bytes, &partial, &crate::deps::archive::TOOLCHAIN_LIMITS)?;
    drop(bytes);
    let finish = || -> Result<(), String> {
        if !partial.join(program_name()).is_file() {
            return Err("the archive has no zig program in it".into());
        }
        std::fs::write(partial.join(".cforge-ok"), want).map_err(|e| e.to_string())?;
        if target.exists() {
            std::fs::remove_dir_all(target).map_err(|e| format!("{}: {e}", target.display()))?;
            // a half-finished earlier try
        }
        std::fs::rename(&partial, target).map_err(|e| format!("{}: {e}", target.display()))
    };
    finish().inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&partial);
    })
}

/// The compiler command for `lang` from the managed zig: the program in
/// quotes (its path may hold spaces) and the zig subcommand.
pub fn compiler_command(lang: Lang, version: &str, scope: Scope) -> Result<String, String> {
    if !installed(version, scope) {
        return Err(format!(
            "zig {version} ({}) is not installed; run `cforge toolchain install zig@{version}{}`",
            scope.as_str(),
            if scope == Scope::Isolated { " --scope isolated" } else { "" }
        ));
    }
    let sub = if lang == Lang::C { "cc" } else { "c++" };
    Ok(format!("\"{}\" {sub}", binary(version, scope).display()))
}

/// The default managed compiler (shared copy) for a machine with no compiler of its own.
pub fn default_command(lang: Lang) -> Option<String> {
    compiler_command(lang, DEFAULT_VERSION, Scope::Shared).ok()
}

/// The managed compiler a manifest asks for, if it asks for one: the command,
/// or why it cannot be had yet (not installed).
pub fn command_for(m: &crate::manifest::Manifest) -> Option<Result<String, String>> {
    let spec = m.toolchain.managed.as_ref()?;
    Some(parse_spec(spec).and_then(|v| compiler_command(m.project.language, &v, scope_of(&m.toolchain))))
}

/// Why a link under the managed zig failed, when it is the usual reason: zig's
/// C++ library is libc++, and a library built with the GNU one (libstdc++)
/// has symbols libc++ does not provide.
pub fn link_hint(linker_output: &str) -> Option<&'static str> {
    let gnu = ["__cxx11", "GLIBCXX", "libstdc++"].iter().any(|m| linker_output.contains(m));
    gnu.then_some(
        "that library was built with libstdc++, but the managed compiler (zig) uses libc++. Libraries cforge \
         builds itself (cforge add) use the same compiler and are fine; for a prebuilt one, run \
         `cforge toolchain use zig --scope global` to build with the compiler on this machine",
    )
}

/// A note for a C++ project on the managed compiler that links a system
/// library: those are built by someone else, usually with libstdc++.
pub fn system_library_warning(m: &crate::manifest::Manifest) -> Option<String> {
    if m.toolchain.managed.is_none() || m.project.language != Lang::Cpp {
        return None;
    }
    let deps = m.dependencies().unwrap_or_default().into_iter().chain(m.dev_dependencies().unwrap_or_default());
    let system: Vec<String> = deps.filter(|d| d.source == crate::manifest::Source::System).map(|d| d.name).collect();
    (!system.is_empty()).then(|| {
        format!(
            "{} come(s) from the system, built by someone else with another C++ library (usually libstdc++), while the managed compiler (zig) uses libc++. C libraries are fine; if a C++ one fails to link, use `cforge toolchain use zig --scope global`",
            system.join(", ")
        )
    })
}

/// Removes an installed copy; false if there was none.
pub fn remove(version: &str, scope: Scope) -> Result<bool, String> {
    let d = dir(version, scope);
    if !d.exists() {
        return Ok(false);
    }
    std::fs::remove_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    Ok(true)
}

/// Every installed copy: the version, the scope, and where it is.
pub fn installed_copies() -> Vec<(String, Scope, PathBuf)> {
    let mut out = Vec::new();
    for scope in [Scope::Shared, Scope::Isolated] {
        let Ok(entries) = std::fs::read_dir(root(scope)) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(v) = name.strip_prefix("zig-").filter(|v| !v.contains("partial") && !v.ends_with(".lock")) {
                if e.path().join(".cforge-ok").is_file() {
                    out.push((v.to_string(), scope, e.path()));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_complete_and_well_formed() {
        for v in ["0.17.1", "0.16.0"] {
            for p in
                ["aarch64-macos", "x86_64-macos", "x86_64-linux", "aarch64-linux", "x86_64-windows", "aarch64-windows"]
            {
                let h = want_hash(v, p, None).unwrap();
                assert!(h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()), "{v} {p}");
            }
        }
        assert!(TABLE.iter().any(|(v, _, _)| *v == DEFAULT_VERSION));
    }

    #[test]
    fn downloads_come_only_from_ziglang_org_with_the_right_archive_kind() {
        assert_eq!(
            url("0.17.1", "aarch64-macos"),
            "https://ziglang.org/download/0.17.1/zig-aarch64-macos-0.17.1.tar.xz"
        );
        assert_eq!(
            url("0.17.1", "x86_64-windows"),
            "https://ziglang.org/download/0.17.1/zig-x86_64-windows-0.17.1.zip"
        );
        crate::deps::fetch::check_url(&url("0.16.0", "x86_64-linux")).unwrap();
    }

    #[test]
    fn specs_name_zig_with_an_optional_known_version() {
        assert_eq!(parse_spec("zig").unwrap(), DEFAULT_VERSION);
        assert_eq!(parse_spec("zig@0.16.0").unwrap(), "0.16.0");
        assert_eq!(parse_spec("zig@0.99.1").unwrap(), "0.99.1", "any version parses; installing is a separate check");
        for bad in [
            "gcc",
            "zig@",
            "zig@1.2",
            "zig@1.2.3.4",
            "zig@a.b.c",
            "zig@../x",
            "zig@0.16.0 --evil",
            "clang@0.16.0",
            "../zig",
            "zig@-1.0.0",
        ] {
            assert!(parse_spec(bad).is_err(), "{bad}");
        }
    }

    fn temp(label: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cforge_zig_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A tar.gz shaped like zig's download: one top folder holding the program.
    fn fake_zig(with_program: bool) -> Vec<u8> {
        use std::io::Write;
        let mut out = Vec::new();
        {
            let enc = flate2::write::GzEncoder::new(&mut out, flate2::Compression::fast());
            let mut b = tar::Builder::new(enc);
            let mut add = |name: &str, data: &[u8], mode: u32| {
                let mut h = tar::Header::new_gnu();
                h.set_size(data.len() as u64);
                h.set_mode(mode);
                h.set_cksum();
                b.append_data(&mut h, name, data).unwrap();
            };
            add("zig-fake-1.0/lib/note.txt", b"library files", 0o644);
            if with_program {
                add(&format!("zig-fake-1.0/{}", program_name()), b"#!/bin/sh\n", 0o755);
            }
            b.into_inner().unwrap().finish().unwrap().flush().unwrap();
        }
        out
    }

    #[test]
    fn a_download_that_does_not_match_the_built_in_checksum_installs_nothing() {
        let base = temp("badhash");
        let target = base.join("zig-9.9.9");
        let bytes = fake_zig(true);
        let e = unpack_verified(&base, &target, "9.9.9", &"0".repeat(64), bytes).unwrap_err();
        assert!(e.contains("does not match the checksum"), "{e}");
        assert!(!target.exists());
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 0, "no partial folder left behind");
    }

    #[test]
    fn an_archive_without_the_zig_program_installs_nothing() {
        let base = temp("noprog");
        let target = base.join("zig-9.9.9");
        let bytes = fake_zig(false);
        let want = crate::sha256::hex(&bytes);
        let e = unpack_verified(&base, &target, "9.9.9", &want, bytes).unwrap_err();
        assert!(e.contains("no zig program"), "{e}");
        assert!(!target.exists());
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 0);
    }

    #[test]
    fn a_good_download_is_moved_into_place_marked_and_replaces_a_half_finished_try() {
        let base = temp("good");
        let target = base.join("zig-9.9.9");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("leftover"), "from a killed install").unwrap();
        let bytes = fake_zig(true);
        let want = crate::sha256::hex(&bytes);
        unpack_verified(&base, &target, "9.9.9", &want, bytes).unwrap();
        assert!(target.join(program_name()).is_file() && target.join(".cforge-ok").is_file());
        assert!(!target.join("leftover").exists() && target.join("lib/note.txt").is_file());
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 1, "only the finished folder remains");
    }

    #[test]
    fn a_libstdcxx_link_failure_gets_an_explanation_and_other_failures_do_not() {
        let gnu = "Undefined symbols: std::__cxx11::basic_string<char>::_M_create(unsigned long&)";
        assert!(link_hint(gnu).unwrap().contains("--scope global"));
        assert!(link_hint("undefined reference to `GLIBCXX_3.4.21'").is_some());
        assert!(link_hint("undefined symbol: my_function").is_none());
        assert!(link_hint("").is_none());
    }

    #[test]
    fn only_a_managed_cpp_project_with_system_libraries_is_warned() {
        use crate::manifest::{Dependency, Kind, Manifest, Source};
        let sys = Dependency { name: "boost".into(), source: Source::System, build: None };
        let mut m = Manifest::new("demo", Lang::Cpp, Kind::Bin, None);
        m.add_dependency(false, &sys);
        assert!(system_library_warning(&m).is_none(), "not managed: nothing to warn about");
        m.toolchain.managed = Some("zig".into());
        let w = system_library_warning(&m).unwrap();
        assert!(w.contains("boost") && w.contains("--scope global"), "{w}");
        let mut c = Manifest::new("demo", Lang::C, Kind::Bin, None);
        c.add_dependency(false, &sys);
        c.toolchain.managed = Some("zig".into());
        assert!(system_library_warning(&c).is_none(), "C libraries have no such problem");
        let mut none = Manifest::new("demo", Lang::Cpp, Kind::Bin, None);
        none.toolchain.managed = Some("zig".into());
        assert!(system_library_warning(&none).is_none());
    }

    #[test]
    fn an_unlisted_version_needs_the_callers_own_hash_and_a_listed_one_cannot_be_overridden() {
        let p = "aarch64-macos";
        let e = want_hash("0.99.0", p, None).unwrap_err();
        assert!(e.contains("--sha256 <hex>") && e.contains("index.json"), "{e}");
        let mine = "AB".repeat(32);
        assert_eq!(want_hash("0.99.0", p, Some(&mine)).unwrap(), mine.to_ascii_lowercase());
        for bad in ["", "abc", &"g".repeat(64), &"a".repeat(63)] {
            assert!(want_hash("0.99.0", p, Some(bad)).is_err(), "{bad}");
        }
        let listed = want_hash("0.17.1", p, None).unwrap();
        assert_eq!(want_hash("0.17.1", p, Some(&listed)).unwrap(), listed);
        let e = want_hash("0.17.1", p, Some(&"0".repeat(64))).unwrap_err();
        assert!(e.contains("does not match the checksum built into cforge"), "{e}");
    }

    #[test]
    fn scope_defaults_to_shared_and_reads_isolated() {
        let mut t = Toolchain::default();
        assert_eq!(scope_of(&t), Scope::Shared);
        t.scope = Some("isolated".into());
        assert_eq!(scope_of(&t), Scope::Isolated);
    }

    #[test]
    fn isolated_copies_are_kept_apart_per_project_and_from_shared_ones() {
        let shared = dir("0.17.1", Scope::Shared);
        let isolated = dir("0.17.1", Scope::Isolated);
        assert_ne!(shared, isolated);
        assert!(isolated.starts_with(crate::deps::cache_root()), "never inside a project");
    }

    #[test]
    fn a_missing_install_is_an_error_that_says_how_to_install_it() {
        let _ = std::fs::remove_dir_all(dir("0.16.0", Scope::Isolated));
        let e = compiler_command(Lang::C, "0.16.0", Scope::Isolated).unwrap_err();
        assert!(e.contains("cforge toolchain install zig@0.16.0 --scope isolated"), "{e}");
    }
}
