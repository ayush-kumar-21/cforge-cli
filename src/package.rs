//! `cforge package`: one archive of what the project builds.
use crate::engine::plan::Plan;
use crate::flags::Profile;
use crate::manifest::{Kind, Manifest};
use std::io::Write;
use std::path::{Path, PathBuf};

/// What a project ships: files on disk and where they go in the archive.
pub struct Shipped {
    pub name: String,
    pub version: String,
    /// (file on disk, path under `<name>-<version>/` with `/`, executable)
    pub files: Vec<(PathBuf, String, bool)>,
}

fn first_existing(root: &Path, names: &[&str]) -> Option<(PathBuf, String)> {
    names.iter().find_map(|n| {
        let p = root.join(n);
        let meta = std::fs::symlink_metadata(&p).ok()?;
        meta.is_file().then(|| (p, (*n).to_string()))
    })
}

/// Regular, non-hidden files under `dir`, as (disk path, `/` path relative to `dir`).
fn headers(dir: &Path, rel: &str, out: &mut Vec<(PathBuf, String)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(meta) = std::fs::symlink_metadata(e.path()) else { continue };
        if name.starts_with('.') || meta.file_type().is_symlink() {
            continue;
        }
        let r = if rel.is_empty() { name } else { format!("{rel}/{name}") };
        if meta.is_dir() {
            headers(&e.path(), &r, out);
        } else if meta.is_file() {
            out.push((e.path(), r));
        }
    }
}

/// The files a package or install carries. `plan` is the one that was built.
pub fn shipped(root: &Path, m: &Manifest, mode: Profile, plan: &Plan) -> Result<Shipped, String> {
    let _ = mode;
    let mut files: Vec<(PathBuf, String, bool)> = Vec::new();
    for t in plan.targets.iter().filter(|t| t.is_bin && !t.is_test) {
        let file = t.output.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        files.push((root.join(&t.output), format!("bin/{file}"), true));
    }
    if matches!(m.project.kind, Kind::Lib | Kind::Shared) {
        for t in plan.targets.iter().filter(|t| !t.is_bin && !t.is_test) {
            let file = t.output.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            // Windows looks for a DLL next to the programs that use it.
            let folder = if file.ends_with(".dll") { "bin" } else { "lib" };
            files.push((root.join(&t.output), format!("{folder}/{file}"), file.ends_with(".dll")));
        }
    }
    if m.project.kind != Kind::Bin {
        let mut found = Vec::new();
        headers(&root.join(&m.paths.include), "", &mut found);
        files.extend(found.into_iter().map(|(p, r)| (p, format!("include/{r}"), false)));
    }
    if files.is_empty() {
        return Err("nothing to ship: no program, library or public header in this project".into());
    }
    for names in [&["LICENSE", "LICENSE.md", "LICENSE.txt", "COPYING"][..], &["README.md", "README", "README.txt"]] {
        if let Some((p, n)) = first_existing(root, names) {
            files.push((p, n, false));
        }
    }
    files.sort_by(|a, b| a.1.cmp(&b.1));
    files.dedup_by(|a, b| a.1 == b.1);
    Ok(Shipped { name: m.project.name.clone(), version: m.project.version.clone(), files })
}

/// `<name>-<version>-<os>-<arch>`, safe as a file name.
pub fn archive_name(m: &Manifest) -> String {
    format!(
        "{}-{}-{}-{}",
        clean(&m.project.name),
        clean(&m.project.version),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+') { c } else { '_' }).collect()
}

fn top_folder(s: &Shipped) -> String {
    format!("{}-{}", clean(&s.name), clean(&s.version))
}

fn tar_gz(s: &Shipped) -> Result<Vec<u8>, String> {
    let top = top_folder(s);
    let mut tar = tar::Builder::new(Vec::new());
    for (disk, rel, exec) in &s.files {
        let data = read(disk)?;
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(if *exec { 0o755 } else { 0o644 });
        h.set_mtime(0);
        h.set_uid(0);
        h.set_gid(0);
        h.set_entry_type(tar::EntryType::Regular);
        tar.append_data(&mut h, format!("{top}/{rel}"), data.as_slice()).map_err(|e| e.to_string())?;
    }
    let raw = tar.into_inner().map_err(|e| e.to_string())?;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&raw).map_err(|e| e.to_string())?;
    gz.finish().map_err(|e| e.to_string())
}

fn zip(s: &Shipped) -> Result<Vec<u8>, String> {
    let top = top_folder(s);
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (disk, rel, exec) in &s.files {
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(zip::DateTime::default())
            .unix_permissions(if *exec { 0o755 } else { 0o644 });
        z.start_file(format!("{top}/{rel}"), opts).map_err(|e| e.to_string())?;
        z.write_all(&read(disk)?).map_err(|e| e.to_string())?;
    }
    Ok(z.finish().map_err(|e| e.to_string())?.into_inner())
}

/// Writes the archive to `dest` (and `<dest>.sha256`), returning its SHA-256.
/// Same inputs give the same bytes.
pub fn write_archive(s: &Shipped, dest: &Path, as_zip: bool) -> Result<String, String> {
    write_bytes(if as_zip { zip(s)? } else { tar_gz(s)? }, dest)
}

/// Writes `bytes` to `dest` and `<dest>.sha256`, returning the SHA-256.
pub fn write_bytes(bytes: Vec<u8>, dest: &Path) -> Result<String, String> {
    let hash = crate::sha256::hex(&bytes);
    let dir = dest.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let file = dest.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let put = |path: &Path, data: &[u8]| -> Result<(), String> { crate::install::write_atomic(path, data, false) };
    put(dest, &bytes)?;
    put(&dest.with_file_name(format!("{file}.sha256")), format!("{hash}  {file}\n").as_bytes())?;
    Ok(hash)
}

/// What `cforge package` writes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    /// `.tar.gz` (`.zip` on Windows).
    Archive,
    Deb,
    Rpm,
    /// A Windows Installer package.
    Msi,
}

/// `cforge package [--format archive|deb|rpm]`: build (release unless
/// `--profile` says otherwise) and package.
pub fn cmd(args: &[String]) -> Result<(), String> {
    let format = match args {
        [] => Format::Archive,
        [f, v] if f == "--format" => match v.as_str() {
            "archive" | "tar" | "zip" => Format::Archive,
            "deb" => Format::Deb,
            "rpm" => Format::Rpm,
            "msi" => Format::Msi,
            other => return Err(format!("unknown --format {other:?} (expected archive|deb|rpm|msi)")),
        },
        _ => return Err("usage: cforge package [--format archive|deb|rpm|msi]".into()),
    };
    package_as(format).map(|_| ())
}

/// Builds and archives the project in the current folder; the archive's path,
/// or `None` under `--dry-run`, which only lists what would go in.
pub fn package_project() -> Result<Option<PathBuf>, String> {
    package_as(Format::Archive)
}

fn package_as(format: Format) -> Result<Option<PathBuf>, String> {
    let root = std::env::current_dir().map_err(|e| e.to_string())?;
    let m = crate::manifest::load(&root)?;
    let f = crate::flags::get();
    let mode = f.profile.unwrap_or(Profile::Release);
    let opts = crate::engine::plan::Options {
        mode,
        standard: f.std.clone(),
        tests: false,
        benches: false,
        compile_only: false,
    };
    if f.dry_run {
        let plan = crate::engine::plan::plan(&m, &root, &opts)?;
        for (_, rel, _) in shipped(&root, &m, mode, &plan)?.files {
            println!("+ {rel}");
        }
        return Ok(None);
    }
    let host = crate::platform::os();
    if matches!(format, Format::Deb | Format::Rpm) && host != crate::platform::Os::Linux {
        return Err("a .deb or .rpm holds Linux programs: run `cforge package` on Linux (a container works)".into());
    }
    if format == Format::Msi && host != crate::platform::Os::Windows {
        return Err("an .msi holds Windows programs: run `cforge package --format msi` on Windows".into());
    }
    crate::toolchain::ensure_compiler_selected();
    let (plan, _) = crate::engine::exec::build(&root, &opts, None)?;
    let s = shipped(&root, &m, mode, &plan)?;
    if format != Format::Archive {
        return system_package(&root, &m, &s, format).map(Some);
    }
    let as_zip = crate::platform::os() == crate::platform::Os::Windows;
    let name = format!("{}.{}", archive_name(&m), if as_zip { "zip" } else { "tar.gz" });
    let dest = root.join(&m.paths.build).join("package").join(name);
    let hash = write_archive(&s, &dest, as_zip)?;
    crate::platform::status(&format!("Packaged {} (sha256 {hash})", dest.display()));
    Ok(Some(dest))
}

/// A `.deb` or `.rpm` in `build/package/`, next to its `.sha256`.
fn system_package(root: &Path, m: &Manifest, s: &Shipped, format: Format) -> Result<PathBuf, String> {
    use crate::sysinstall as si;
    let p = &m.project;
    let meta = si::Meta {
        name: p.name.clone(),
        version: p.version.clone(),
        description: p.description.clone().unwrap_or_else(|| format!("{} {}", p.name, p.version)),
        maintainer: p.maintainer.clone().unwrap_or_else(|| "Unknown <unknown@example.invalid>".into()),
        license: p.license.clone().unwrap_or_else(|| "Unspecified".into()),
    };
    if format == Format::Msi {
        let mut files = Vec::new();
        for (disk, rel, _) in &s.files {
            let data = read(disk)?;
            // Programs, libraries and headers keep their folders; LICENSE and README go to doc\.
            let path = if ["bin/", "lib/", "include/"].iter().any(|p| rel.starts_with(p)) {
                rel.clone()
            } else {
                format!("doc/{rel}")
            };
            files.push((path, data));
        }
        let bytes = crate::msi::msi(&files, &meta)?;
        let dest =
            root.join(&m.paths.build).join("package").join(format!("{}-{}.msi", clean(&p.name), clean(&p.version)));
        let hash = write_bytes(bytes, &dest)?;
        crate::platform::status(&format!("Packaged {} (sha256 {hash})", dest.display()));
        return Ok(dest);
    }
    let files = si::entries(s)?;
    let (bytes, file) = if format == Format::Deb {
        let name = si::deb_name(&p.name)?;
        (si::deb(&files, &meta)?, format!("{name}_{}_{}.deb", clean(&p.version), si::arch(true)?))
    } else {
        (si::rpm(&files, &meta)?, format!("{}-{}-1.{}.rpm", clean(&p.name), clean(&p.version), si::arch(false)?))
    };
    let dest = root.join(&m.paths.build).join("package").join(file);
    let hash = write_bytes(bytes, &dest)?;
    crate::platform::status(&format!("Packaged {} (sha256 {hash})", dest.display()));
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan::Target;
    use crate::manifest::Lang;

    fn project(label: &str, kind: Kind) -> (PathBuf, Manifest, Plan) {
        let root = std::env::temp_dir().join(format!("cforge_package_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let w = |p: &str, c: &str| {
            let f = root.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, c).unwrap();
        };
        w("build/release/demo", "exe");
        w("build/release/libdemo.a", "ar");
        w("build/release/tests/t", "test");
        w("include/demo/d.h", "h");
        w("include/.hidden.h", "x");
        w("LICENSE", "mit");
        w("README.md", "read");
        let m = Manifest::new("demo", Lang::C, kind, None);
        let t = |n: &str, o: &str, bin: bool, test: bool| Target {
            name: n.into(),
            output: PathBuf::from(o),
            is_test: test,
            is_bench: false,
            is_bin: bin,
        };
        let targets = match kind {
            Kind::Bin => {
                vec![t("demo", "build/release/demo", true, false), t("t", "build/release/tests/t", true, true)]
            }
            Kind::Lib => vec![t("demo", "build/release/libdemo.a", false, false)],
            Kind::Shared => vec![t("demo", "build/release/libdemo.so", false, false)],
            Kind::HeaderOnly => vec![],
        };
        (root, m, Plan { steps: vec![], targets })
    }

    fn rels(s: &Shipped) -> Vec<&str> {
        s.files.iter().map(|f| f.1.as_str()).collect()
    }

    #[test]
    fn a_shared_library_ships_in_lib_and_a_dll_ships_next_to_programs() {
        let (root, m, plan) = project("shared", Kind::Shared);
        let s = shipped(&root, &m, Profile::Release, &plan).unwrap();
        assert_eq!(rels(&s), ["LICENSE", "README.md", "include/demo/d.h", "lib/libdemo.so"]);
        let mut plan = plan;
        plan.targets[0].output = PathBuf::from("build/release/demo.dll");
        let s = shipped(&root, &m, Profile::Release, &plan).unwrap();
        assert!(s.files.iter().any(|f| f.1 == "bin/demo.dll"), "{:?}", rels(&s));
    }

    #[test]
    fn shipped_lists_programs_library_headers_license_and_readme() {
        let (root, m, plan) = project("lib", Kind::Lib);
        let s = shipped(&root, &m, Profile::Release, &plan).unwrap();
        assert_eq!(rels(&s), ["LICENSE", "README.md", "include/demo/d.h", "lib/libdemo.a"]);
        let (root, m, plan) = project("bin", Kind::Bin);
        let s = shipped(&root, &m, Profile::Release, &plan).unwrap();
        assert_eq!(
            rels(&s),
            ["LICENSE", "README.md", "bin/demo"]
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
        );
        assert!(s.files.iter().any(|f| f.1 == "bin/demo" && f.2), "programs are executable");
    }

    #[test]
    fn shipped_excludes_tests_dotfiles_and_symlinks() {
        let (root, m, plan) = project("excl", Kind::Lib);
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/passwd", root.join("include/link.h")).unwrap();
        let s = shipped(&root, &m, Profile::Release, &plan).unwrap();
        assert!(
            !rels(&s).iter().any(|r| r.contains("hidden") || r.contains("link") || r.contains("tests")),
            "{:?}",
            rels(&s)
        );
        let (root, m, plan) = project("excl2", Kind::Bin);
        let s = shipped(&root, &m, Profile::Release, &plan).unwrap();
        assert!(!rels(&s).iter().any(|r| r.contains("tests/") || r.ends_with("/t")), "{:?}", rels(&s));
    }

    #[test]
    fn nothing_to_ship_is_an_error() {
        let (root, m, plan) = project("none", Kind::HeaderOnly);
        std::fs::remove_dir_all(root.join("include")).unwrap();
        let e = shipped(&root, &m, Profile::Release, &plan).map(|_| ()).unwrap_err();
        assert!(e.contains("nothing to ship"), "{e}");
    }

    #[test]
    fn the_archive_is_byte_identical_for_the_same_inputs() {
        let (root, m, plan) = project("same", Kind::Bin);
        let s = shipped(&root, &m, Profile::Release, &plan).unwrap();
        let (a, b) = (root.join("out/a.tar.gz"), root.join("out/b.tar.gz"));
        let ha = write_archive(&s, &a, false).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        for (p, _, _) in &s.files {
            std::fs::write(p, std::fs::read(p).unwrap()).unwrap(); // new mtimes, same bytes
        }
        let hb = write_archive(&s, &b, false).unwrap();
        assert_eq!(ha, hb);
        assert_eq!(std::fs::read(a).unwrap(), std::fs::read(b).unwrap());
    }

    #[test]
    fn tar_entries_are_sorted_with_zero_mtime_and_normal_modes() {
        let (root, m, plan) = project("tar", Kind::Bin);
        let s = shipped(&root, &m, Profile::Release, &plan).unwrap();
        let dest = root.join("out/p.tar.gz");
        write_archive(&s, &dest, false).unwrap();
        let gz = flate2::read::GzDecoder::new(std::fs::File::open(&dest).unwrap());
        let mut names = Vec::new();
        for e in tar::Archive::new(gz).entries().unwrap() {
            let e = e.unwrap();
            let h = e.header();
            assert_eq!(h.mtime().unwrap(), 0);
            assert_eq!(h.uid().unwrap(), 0);
            let path = e.path().unwrap().to_string_lossy().into_owned();
            let mode = h.mode().unwrap();
            assert_eq!(mode, if path.ends_with("/bin/demo") { 0o755 } else { 0o644 }, "{path}");
            names.push(path);
        }
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
        assert!(names.iter().all(|n| n.starts_with("demo-0.1.0/")), "{names:?}");
    }

    #[test]
    fn zip_is_used_for_windows_and_has_forward_slashes() {
        let (root, m, plan) = project("zip", Kind::Bin);
        let s = shipped(&root, &m, Profile::Release, &plan).unwrap();
        let dest = root.join("out/p.zip");
        write_archive(&s, &dest, true).unwrap();
        let mut z = zip::ZipArchive::new(std::fs::File::open(&dest).unwrap()).unwrap();
        let names: Vec<String> = (0..z.len()).map(|i| z.by_index(i).unwrap().name().unwrap().to_string()).collect();
        assert!(names.contains(&"demo-0.1.0/bin/demo".to_string()), "{names:?}");
        assert!(names.iter().all(|n| !n.contains('\\')), "{names:?}");
    }

    #[test]
    fn sha256_file_matches_the_archive() {
        let (root, m, plan) = project("sha", Kind::Bin);
        let s = shipped(&root, &m, Profile::Release, &plan).unwrap();
        let dest = root.join("out/p.tar.gz");
        let hash = write_archive(&s, &dest, false).unwrap();
        assert_eq!(hash, crate::sha256::hex(&std::fs::read(&dest).unwrap()));
        let sum = std::fs::read_to_string(root.join("out/p.tar.gz.sha256")).unwrap();
        assert_eq!(sum, format!("{hash}  p.tar.gz\n"));
    }

    #[test]
    fn the_top_folder_cannot_climb_even_with_a_hostile_version() {
        let s = Shipped { name: "demo".into(), version: "1/../../../evil".into(), files: vec![] };
        let top = top_folder(&s);
        assert!(!top.contains('/') && !top.contains('\\'), "{top}");
    }

    #[test]
    fn archive_name_has_name_version_os_arch() {
        let mut m = Manifest::new("demo", Lang::C, Kind::Bin, None);
        m.project.version = "1.2.3/../x".into();
        let n = archive_name(&m);
        assert!(n.starts_with("demo-1.2.3_.._x-") && n.ends_with(std::env::consts::ARCH) && !n.contains('/'), "{n}");
    }
}
