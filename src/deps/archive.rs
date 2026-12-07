//! Safe extraction of `.tar.gz`, `.tar.xz` and `.zip` archives. An archive comes from the
//! network, so every entry name and size is checked before anything is written.
use std::io::Read;
use std::path::Path;

pub struct Limits {
    pub max_bytes: u64,
    pub max_entries: usize,
    /// Whether an `.xz` file is accepted. Off for libraries: only the compiler
    /// download, which is checked against a built-in hash before anything is
    /// decoded, may reach the xz decoder.
    pub allow_xz: bool,
}

pub const LIMITS: Limits = Limits { max_bytes: 1 << 30, max_entries: 100_000, allow_xz: false };

/// For the managed compiler's archive.
pub const TOOLCHAIN_LIMITS: Limits = Limits { max_bytes: 1 << 30, max_entries: 100_000, allow_xz: true };

/// Extracts into `dest`, which must not exist yet. On any error `dest` is removed again.
pub fn extract(bytes: &[u8], dest: &Path) -> Result<(), String> {
    extract_with(bytes, dest, &LIMITS)
}

pub fn extract_with(bytes: &[u8], dest: &Path, limits: &Limits) -> Result<(), String> {
    if dest.exists() {
        return Err(format!("{} already exists", dest.display()));
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    // An .xz file is unpacked to a plain tar on disk once (not into memory: it
    // is hundreds of MB), then read twice like the rest. Done before `dest`
    // exists, so a refusal leaves nothing behind.
    let tar_file = if bytes.starts_with(&XZ_MAGIC) {
        if !limits.allow_xz {
            return Err("this archive is .tar.xz, which is only accepted for cforge's own compiler download".into());
        }
        Some(unxz_to_file(bytes, dest, limits.max_bytes.saturating_add(limits.max_entries as u64 * 1024))?)
    } else {
        None
    };
    let source = tar_file.as_deref().map_or(Source::Mem(bytes), Source::TarFile);
    let result = std::fs::create_dir(dest)
        .map_err(|e| format!("{}: {e}", dest.display()))
        .and_then(|()| extract_into(source, dest, limits));
    if let Some(f) = &tar_file {
        let _ = std::fs::remove_file(f);
    }
    if result.is_err() {
        let _ = std::fs::remove_dir_all(dest);
    }
    result
}

/// Where the archive's entries are read from.
#[derive(Clone, Copy)]
enum Source<'a> {
    Mem(&'a [u8]),
    /// A plain tar written by `unxz_to_file`.
    TarFile(&'a Path),
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    File,
    Dir,
    /// Symlinks, hard links, devices: never extracted.
    Other,
    /// Metadata entries (tar extended headers): ignored.
    Skip,
}

type Visit<'a> = &'a mut dyn FnMut(&str, Kind, bool, &mut dyn Read) -> Result<(), String>;

const XZ_MAGIC: [u8; 6] = [0xFD, b'7', b'z', b'X', b'Z', 0];

/// A writer that refuses to take more than `left` bytes: a small .xz file can
/// expand without limit, so what comes out is bounded as it is written.
struct Capped<W: std::io::Write> {
    out: W,
    left: u64,
}

impl<W: std::io::Write> std::io::Write for Capped<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.len() as u64 > self.left {
            return Err(std::io::Error::other("the archive expands to more than the allowed size"));
        }
        self.left -= buf.len() as u64;
        self.out.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// Decodes `bytes` into a new file beside `dest`; returns its path. The file
/// is removed again if decoding fails.
fn unxz_to_file(bytes: &[u8], dest: &Path, cap: u64) -> Result<std::path::PathBuf, String> {
    let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let path = dest.with_file_name(format!("{name}.tar-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mut out = Capped { out: std::io::BufWriter::with_capacity(1 << 20, file), left: cap };
    let done = lzma_rs::xz_decompress(&mut &bytes[..], &mut out)
        .map_err(|e| format!("bad archive: {e}"))
        .and_then(|()| std::io::Write::flush(&mut out).map_err(|e| format!("{}: {e}", path.display())));
    if let Err(e) = done {
        let _ = std::fs::remove_file(&path);
        return Err(e);
    }
    Ok(path)
}

fn walk(source: Source, limits: &Limits, visit: Visit) -> Result<(), String> {
    // Everything that comes out of a decompressor is bounded, including data
    // that is skipped rather than extracted (headers, padding, ignored entries).
    let cap = limits.max_bytes.saturating_add(limits.max_entries as u64 * 1024).saturating_add(1 << 20);
    match source {
        Source::TarFile(path) => {
            let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
            walk_tar(std::io::BufReader::new(f).take(cap), visit)
        }
        Source::Mem(bytes) if bytes.starts_with(&[0x1f, 0x8b]) => {
            walk_tar(flate2::read::GzDecoder::new(bytes).take(cap), visit)
        }
        Source::Mem(bytes) if bytes.starts_with(b"PK") => walk_zip(bytes, visit),
        Source::Mem(_) => Err("the download is not a .tar.gz or .zip archive".into()),
    }
}

fn walk_tar<R: Read>(reader: R, visit: Visit) -> Result<(), String> {
    let mut archive = tar::Archive::new(reader);
    for entry in archive.entries().map_err(|e| format!("bad archive: {e}"))? {
        let mut entry = entry.map_err(|e| format!("bad archive: {e}"))?;
        let ty = entry.header().entry_type();
        let kind = match ty {
            tar::EntryType::Regular | tar::EntryType::Continuous => Kind::File,
            tar::EntryType::Directory => Kind::Dir,
            tar::EntryType::XHeader | tar::EntryType::XGlobalHeader => Kind::Skip,
            _ => Kind::Other,
        };
        let name = String::from_utf8(entry.path_bytes().into_owned()).map_err(|_| "an entry name is not UTF-8")?;
        let exec = entry.header().mode().unwrap_or(0) & 0o111 != 0;
        visit(&name, kind, exec, &mut entry)?;
    }
    Ok(())
}

fn walk_zip(bytes: &[u8], visit: Visit) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("bad archive: {e}"))?;
    for i in 0..archive.len() {
        let mut f = archive.by_index(i).map_err(|e| format!("bad archive: {e}"))?;
        // Windows tools sometimes write backslashes; treat them as separators.
        let name = f.name().map_err(|e| format!("bad archive: {e}"))?.replace('\\', "/");
        let mode = f.unix_mode().unwrap_or(0o644);
        let kind = if mode & 0o170000 == 0o120000 {
            Kind::Other
        } else if f.is_dir() {
            Kind::Dir
        } else {
            Kind::File
        };
        visit(&name, kind, mode & 0o111 != 0, &mut f)?;
    }
    Ok(())
}

const RESERVED: &[&str] = &["CON", "PRN", "AUX", "NUL"];

/// The path components of an entry name, or why the name is refused.
fn clean(name: &str) -> Result<Vec<String>, String> {
    let bad = |why: &str| Err(format!("unsafe entry name {name:?}: {why}"));
    if name.starts_with('/') {
        return bad("absolute path");
    }
    let mut out = Vec::new();
    for c in name.split('/') {
        if c.is_empty() || c == "." {
            continue;
        }
        if c == ".." {
            return bad("leads out of the folder");
        }
        if c.chars().any(|ch| ch.is_control() || matches!(ch, ':' | '\\' | '<' | '>' | '"' | '|' | '?' | '*')) {
            return bad("characters that are not allowed");
        }
        if c.ends_with('.') || c.ends_with(' ') {
            return bad("ends with a dot or space");
        }
        let stem = c.split('.').next().unwrap_or("").to_ascii_uppercase();
        let numbered = (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0';
        if RESERVED.contains(&stem.as_str()) || numbered {
            return bad("a reserved device name");
        }
        out.push(c.to_string());
    }
    Ok(out)
}

fn extract_into(source: Source, dest: &Path, limits: &Limits) -> Result<(), String> {
    // Pass 1: look at every name before writing anything.
    let mut firsts: Vec<String> = Vec::new();
    let mut deeper = false;
    let mut seen = std::collections::HashSet::new();
    let mut count = 0usize;
    walk(source, limits, &mut |name, kind, _, _| {
        // Every entry counts, metadata included.
        count += 1;
        if count > limits.max_entries {
            return Err(format!("the archive has more than {} entries", limits.max_entries));
        }
        match kind {
            // Links and special files are never created (so nothing can point
            // out of the folder), but they do not fail the archive either:
            // real repositories carry symlinks in test folders (zstd does).
            Kind::Skip | Kind::Other => return Ok(()),
            _ => {}
        }
        let comps = clean(name)?;
        if comps.is_empty() {
            return Ok(());
        }
        if !seen.insert(comps.join("/").to_lowercase()) {
            return Err(format!("entry {name:?} collides with another entry once case is ignored"));
        }
        deeper |= comps.len() > 1;
        firsts.push(comps[0].clone());
        Ok(())
    })?;
    let strip = usize::from(deeper && firsts.windows(2).all(|w| w[0] == w[1]) && !firsts.is_empty());

    // Pass 2: write, counting the bytes that really come out.
    let mut written = 0u64;
    walk(source, limits, &mut |name, kind, exec, reader| {
        if matches!(kind, Kind::Skip | Kind::Other) {
            return Ok(());
        }
        let comps = clean(name)?;
        if comps.len() <= strip {
            return Ok(());
        }
        let target = comps[strip..].iter().fold(dest.to_path_buf(), |p, c| p.join(c));
        if kind == Kind::Dir {
            return std::fs::create_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()));
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .map_err(|e| format!("{}: {e}", target.display()))?;
        let room = limits.max_bytes.saturating_sub(written);
        let n =
            std::io::copy(&mut reader.take(room + 1), &mut file).map_err(|e| format!("{}: {e}", target.display()))?;
        written += n;
        if written > limits.max_bytes {
            return Err(format!("the archive expands to more than {} bytes", limits.max_bytes));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if exec { 0o755 } else { 0o644 };
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(mode))
                .map_err(|e| format!("{}: {e}", target.display()))?;
        }
        #[cfg(not(unix))]
        let _ = exec;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp(label: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("cforge_archive_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_tar_xz_is_extracted_with_its_top_folder_stripped() {
        let d = temp("xz").join("out");
        extract_with(include_bytes!("testdata/small.tar.xz"), &d, &TOOLCHAIN_LIMITS).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("lib/a.txt")).unwrap(), "hello xz");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(d.join("tool")).unwrap().permissions().mode() & 0o111, 0o111);
        }
    }

    #[test]
    fn xz_is_refused_unless_the_caller_is_the_compiler_download() {
        let d = temp("xzoff").join("out");
        let e = extract(include_bytes!("testdata/small.tar.xz"), &d).unwrap_err();
        assert!(e.contains("only accepted for cforge's own compiler"), "{e}");
        assert!(!d.exists());
    }

    #[test]
    fn a_small_xz_that_expands_hugely_is_refused_and_leaves_nothing() {
        // 1.4 KB on disk, 8 MB of zeros once unpacked.
        let d = temp("xzbomb").join("out");
        let tight = Limits { max_bytes: 1 << 20, max_entries: 100, allow_xz: true };
        let e = extract_with(include_bytes!("testdata/bomb.tar.xz"), &d, &tight).unwrap_err();
        assert!(e.contains("expands to more than") || e.contains("bad archive"), "{e}");
        assert!(!d.exists());
        let left: Vec<_> = std::fs::read_dir(d.parent().unwrap()).unwrap().flatten().collect();
        assert!(left.is_empty(), "the temporary decoded file must be removed: {left:?}");
    }

    #[test]
    fn a_damaged_xz_is_an_error_not_a_panic() {
        let mut bad = include_bytes!("testdata/small.tar.xz").to_vec();
        let n = bad.len();
        bad[n / 2] ^= 0xff;
        assert!(extract_with(&bad, &temp("xzbad").join("out"), &TOOLCHAIN_LIMITS).is_err());
    }

    enum E<'a> {
        File(&'a str, &'a [u8]),
        #[cfg(unix)]
        Exec(&'a str, &'a [u8]),
        Dir(&'a str),
        Symlink(&'a str, &'a str),
        Hardlink(&'a str, &'a str),
    }

    /// A tar.gz whose entry names are written as raw bytes, so names such as
    /// "../x" that the tar crate's own builder refuses can be made.
    fn tar_gz(entries: &[E]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut b = tar::Builder::new(&mut out);
            for e in entries {
                let mut h = tar::Header::new_gnu();
                let (name, ty, data, mode, link): (&str, tar::EntryType, &[u8], u32, Option<&str>) = match e {
                    E::File(n, d) => (n, tar::EntryType::Regular, d, 0o644, None),
                    #[cfg(unix)]
                    E::Exec(n, d) => (n, tar::EntryType::Regular, d, 0o4755, None),
                    E::Dir(n) => (n, tar::EntryType::Directory, &[], 0o755, None),
                    E::Symlink(n, t) => (n, tar::EntryType::Symlink, &[], 0o777, Some(t)),
                    E::Hardlink(n, t) => (n, tar::EntryType::Link, &[], 0o644, Some(t)),
                };
                h.set_entry_type(ty);
                h.set_mode(mode);
                h.set_size(data.len() as u64);
                h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
                if let Some(t) = link {
                    h.as_old_mut().linkname[..t.len()].copy_from_slice(t.as_bytes());
                }
                h.set_cksum();
                b.append(&h, data).unwrap();
            }
            b.finish().unwrap();
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&out).unwrap();
        gz.finish().unwrap()
    }

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (n, d) in entries {
            w.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(d).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    fn refused(label: &str, bytes: &[u8]) {
        let base = temp(label);
        let dest = base.join("out");
        assert!(extract(bytes, &dest).is_err(), "{label} must be refused");
        assert!(!dest.exists(), "{label}: dest must be removed");
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 0, "{label}: nothing may be left beside dest");
    }

    #[test]
    fn extracts_tar_gz_and_strips_the_single_top_folder() {
        let dest = temp("tar").join("out");
        let a = tar_gz(&[
            E::Dir("lib-1.0/"),
            E::File("lib-1.0/a.c", b"int a;"),
            E::File("lib-1.0/inc/a.h", b"#define A 1"),
        ]);
        extract(&a, &dest).unwrap();
        assert_eq!(std::fs::read(dest.join("a.c")).unwrap(), b"int a;");
        assert_eq!(std::fs::read(dest.join("inc/a.h")).unwrap(), b"#define A 1");
    }

    #[test]
    fn keeps_folders_when_there_is_no_single_top_folder() {
        let dest = temp("two").join("out");
        extract(&tar_gz(&[E::File("a.c", b"1"), E::File("src/b.c", b"2")]), &dest).unwrap();
        assert!(dest.join("a.c").is_file() && dest.join("src/b.c").is_file());
    }

    #[test]
    fn extracts_zip() {
        let dest = temp("zip").join("out");
        extract(&zip_of(&[("lib/a.c", b"int a;"), ("lib/inc/a.h", b"x")]), &dest).unwrap();
        assert_eq!(std::fs::read(dest.join("a.c")).unwrap(), b"int a;");
    }

    #[test]
    fn refuses_parent_directory_and_absolute_entries() {
        refused("dotdot", &tar_gz(&[E::File("../evil", b"x")]));
        refused("dotdot2", &tar_gz(&[E::File("lib/../../evil", b"x")]));
        refused("abs", &tar_gz(&[E::File("/etc/evil", b"x")]));
        refused("zipdotdot", &zip_of(&[("../evil", b"x")]));
        refused("zipbackslash", &zip_of(&[("..\\evil", b"x")]));
    }

    #[test]
    fn skips_symlink_and_hard_link_entries_without_creating_them() {
        for (label, link) in [
            ("sym", E::Symlink("lib/link", "/etc/passwd")),
            ("hard", E::Hardlink("lib/hard", "/etc/passwd")),
        ] {
            let dest = temp(label).join("out");
            extract(&tar_gz(&[E::File("lib/a.c", b"x"), link]), &dest).unwrap();
            assert_eq!(std::fs::read(dest.join("a.c")).unwrap(), b"x", "{label}: regular files still extract");
            assert!(!dest.join("link").exists() && !dest.join("hard").exists(), "{label}: no link may be created");
            assert!(std::fs::symlink_metadata(dest.join("link")).is_err(), "{label}: not even a dangling link");
        }
    }

    #[test]
    fn refuses_colon_reserved_names_trailing_dots_and_case_collisions() {
        refused("colon", &tar_gz(&[E::File("lib/a:stream", b"x")]));
        refused("drive", &tar_gz(&[E::File("C:evil", b"x")]));
        refused("reserved", &tar_gz(&[E::File("lib/NUL.txt", b"x")]));
        refused("reserved2", &tar_gz(&[E::File("lib/com1", b"x")]));
        refused("dot", &tar_gz(&[E::File("lib/a.", b"x")]));
        refused("space", &tar_gz(&[E::File("lib/a ", b"x")]));
        refused("ctrl", &tar_gz(&[E::File("lib/a\u{1b}b", b"x")]));
        refused("case", &tar_gz(&[E::File("lib/Readme", b"x"), E::File("lib/README", b"y")]));
    }

    #[test]
    fn refuses_more_than_the_entry_and_size_limits() {
        let a = tar_gz(&[E::File("a", b"1"), E::File("b", b"2"), E::File("c", b"3")]);
        let base = temp("limits");
        let e = extract_with(&a, &base.join("o1"), &Limits { max_bytes: 1 << 20, max_entries: 2, allow_xz: false });
        assert!(e.is_err() && !base.join("o1").exists());
        let big = tar_gz(&[E::File("a", &[b'x'; 5000])]);
        let e = extract_with(&big, &base.join("o2"), &Limits { max_bytes: 1000, max_entries: 10, allow_xz: false });
        assert!(e.is_err() && !base.join("o2").exists());
    }

    /// A tar.gz of `n` pax global-header entries, each carrying `payload` bytes.
    fn global_headers(n: usize, payload: usize) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut b = tar::Builder::new(&mut out);
            for _ in 0..n {
                let mut h = tar::Header::new_gnu();
                h.set_entry_type(tar::EntryType::XGlobalHeader);
                h.set_size(payload as u64);
                h.as_old_mut().name[..4].copy_from_slice(b"pax_");
                h.set_cksum();
                b.append(&h, vec![0u8; payload].as_slice()).unwrap();
            }
            b.finish().unwrap();
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&out).unwrap();
        gz.finish().unwrap()
    }

    #[test]
    fn metadata_entries_count_toward_the_entry_limit() {
        let base = temp("meta");
        let a = global_headers(5, 0);
        let e = extract_with(&a, &base.join("o"), &Limits { max_bytes: 1 << 20, max_entries: 3, allow_xz: false });
        assert!(e.is_err() && !base.join("o").exists(), "{e:?}");
    }

    #[test]
    fn data_that_is_never_extracted_still_counts_toward_the_size_limit() {
        let base = temp("skipbomb");
        let a = global_headers(1, 2_000_000);
        let e = extract_with(&a, &base.join("o"), &Limits { max_bytes: 1000, max_entries: 10, allow_xz: false });
        assert!(e.is_err() && !base.join("o").exists(), "{e:?}");
    }

    #[test]
    fn refuses_unknown_formats_and_existing_destinations() {
        refused("junk", b"this is not an archive");
        let d = temp("exists");
        assert!(extract(&tar_gz(&[E::File("a", b"1")]), &d).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn strips_setuid_bits_and_sets_modes() {
        use std::os::unix::fs::PermissionsExt;
        let dest = temp("modes").join("out");
        extract(&tar_gz(&[E::File("a.c", b"1"), E::Exec("run.sh", b"2")]), &dest).unwrap();
        let mode = |f: &str| std::fs::metadata(dest.join(f)).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode("a.c"), 0o644);
        assert_eq!(mode("run.sh"), 0o755);
    }
}
