//! System installers: `.deb` and `.rpm`, written here byte for byte (no dpkg,
//! no rpmbuild), from the same list of files `cforge package` archives.
//!
//! Files land under `/usr`: programs in `/usr/bin`, libraries in `/usr/lib`,
//! headers in `/usr/include`, LICENSE and README in `/usr/share/doc/<name>`.
//! Everything is owned by root, has time 0 and is sorted, so the same inputs
//! give the same bytes, like the archive.
use crate::package::Shipped;
use std::io::Write;

/// What the package says about itself.
pub struct Meta {
    pub name: String,
    pub version: String,
    pub description: String,
    pub maintainer: String,
    pub license: String,
}

/// One file as the installed system sees it.
pub struct Entry {
    pub dest: String,
    pub mode: u32,
    pub data: Vec<u8>,
}

/// `x86_64` and `aarch64` are the machines a Linux package can be for.
pub fn arch(deb: bool) -> Result<&'static str, String> {
    match (std::env::consts::ARCH, deb) {
        ("x86_64", true) => Ok("amd64"),
        ("aarch64", true) => Ok("arm64"),
        ("x86_64", false) => Ok("x86_64"),
        ("aarch64", false) => Ok("aarch64"),
        (other, _) => Err(format!("no .deb or .rpm for {other} processors")),
    }
}

/// Where a shipped file goes on the installed system.
fn destination(name: &str, rel: &str) -> String {
    match rel.split_once('/') {
        Some(("bin", rest)) => format!("/usr/bin/{rest}"),
        Some(("lib", rest)) => format!("/usr/lib/{rest}"),
        Some(("include", rest)) => format!("/usr/include/{rest}"),
        _ => format!("/usr/share/doc/{name}/{rel}"),
    }
}

pub fn entries(s: &Shipped) -> Result<Vec<Entry>, String> {
    let mut out = Vec::new();
    for (disk, rel, exec) in &s.files {
        let data = std::fs::read(disk).map_err(|e| format!("{}: {e}", disk.display()))?;
        out.push(Entry { dest: destination(&s.name, rel), mode: if *exec { 0o755 } else { 0o644 }, data });
    }
    out.sort_by(|a, b| a.dest.cmp(&b.dest));
    out.dedup_by(|a, b| a.dest == b.dest);
    Ok(out)
}

/// Fields that end up in a control file or header must be one plain line.
pub fn plain_line(what: &str, v: &str) -> Result<(), String> {
    if v.is_empty() || v.len() > 200 || v.chars().any(|c| c.is_control()) {
        return Err(format!("{what} must be one line of at most 200 characters"));
    }
    Ok(())
}

// ---------------------------------------------------------------- .deb

/// A Debian package name: lower case letters, digits, `+`, `-`, `.`, at least two characters.
pub fn deb_name(name: &str) -> Result<String, String> {
    let n: String = name.to_ascii_lowercase().replace('_', "-");
    let ok = n.len() >= 2
        && n.starts_with(|c: char| c.is_ascii_alphanumeric())
        && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '+' | '-' | '.'));
    if ok {
        Ok(n)
    } else {
        Err(format!("{name:?} cannot be a Debian package name (letters, digits, + - . and at least two characters)"))
    }
}

fn ar_member(out: &mut Vec<u8>, name: &str, data: &[u8]) {
    out.extend(format!("{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", 0, 0, 0, "100644", data.len()).as_bytes());
    out.extend(data);
    if data.len() & 1 == 1 {
        out.push(b'\n');
    }
}

fn tar_gz(items: &[(String, u32, Option<&[u8]>)]) -> Result<Vec<u8>, String> {
    let mut tar = tar::Builder::new(Vec::new());
    for (path, mode, data) in items {
        let mut h = tar::Header::new_gnu();
        h.set_mode(*mode);
        h.set_mtime(0);
        h.set_uid(0);
        h.set_gid(0);
        h.set_username("root").map_err(|e| e.to_string())?;
        h.set_groupname("root").map_err(|e| e.to_string())?;
        match data {
            Some(d) => {
                h.set_entry_type(tar::EntryType::Regular);
                h.set_size(d.len() as u64);
                tar.append_data(&mut h, path, *d).map_err(|e| e.to_string())?;
            }
            None => {
                h.set_entry_type(tar::EntryType::Directory);
                h.set_size(0);
                tar.append_data(&mut h, path, std::io::empty()).map_err(|e| e.to_string())?;
            }
        }
    }
    let raw = tar.into_inner().map_err(|e| e.to_string())?;
    let mut gz = flate2::GzBuilder::new().mtime(0).write(Vec::new(), flate2::Compression::default());
    gz.write_all(&raw).map_err(|e| e.to_string())?;
    gz.finish().map_err(|e| e.to_string())
}

pub fn deb(files: &[Entry], m: &Meta) -> Result<Vec<u8>, String> {
    let name = deb_name(&m.name)?;
    if !m.version.starts_with(|c: char| c.is_ascii_digit()) {
        return Err(format!("a .deb version must start with a digit; {:?} does not", m.version));
    }
    plain_line("description", &m.description)?;
    plain_line("maintainer", &m.maintainer)?;
    let size_kb = files.iter().map(|f| f.data.len() as u64).sum::<u64>().div_ceil(1024);
    let control = format!(
        "Package: {name}\nVersion: {}\nArchitecture: {}\nMaintainer: {}\nInstalled-Size: {size_kb}\nSection: misc\nPriority: optional\nDescription: {}\n",
        m.version,
        arch(true)?,
        m.maintainer,
        m.description
    );
    let control_tar = tar_gz(&[("./control".into(), 0o644, Some(control.as_bytes()))])?;

    // Every folder is listed before what is in it, as dpkg-deb does.
    let mut dirs: Vec<String> = Vec::new();
    for f in files {
        let mut path = String::new();
        let parts: Vec<&str> = f.dest.trim_start_matches('/').split('/').collect();
        for part in &parts[..parts.len() - 1] {
            path = format!("{path}{part}/");
            if !dirs.contains(&path) {
                dirs.push(path.clone());
            }
        }
    }
    dirs.sort();
    let mut items: Vec<(String, u32, Option<&[u8]>)> = dirs.iter().map(|d| (format!("./{d}"), 0o755, None)).collect();
    items.extend(files.iter().map(|f| (format!(".{}", f.dest), f.mode, Some(f.data.as_slice()))));
    let data_tar = tar_gz(&items)?;

    let mut out = b"!<arch>\n".to_vec();
    ar_member(&mut out, "debian-binary", b"2.0\n");
    ar_member(&mut out, "control.tar.gz", &control_tar);
    ar_member(&mut out, "data.tar.gz", &data_tar);
    Ok(out)
}

// ---------------------------------------------------------------- .rpm

const T_INT16: u32 = 3;
const T_INT32: u32 = 4;
const T_STRING: u32 = 6;
const T_BIN: u32 = 7;
const T_STRING_ARRAY: u32 = 8;

enum V {
    Str(String),
    Strs(Vec<String>),
    I16(Vec<u16>),
    I32(Vec<u32>),
}

/// One rpm header: sorted tags, then the data they point to, all big-endian.
/// `region` is the "this whole header is immutable" tag real packages carry (63 or 62).
fn header(tags: &mut [(u32, V)], region: u32) -> Vec<u8> {
    tags.sort_by_key(|t| t.0);
    let mut store: Vec<u8> = Vec::new();
    let mut index: Vec<(u32, u32, u32, u32)> = Vec::new();
    for (tag, v) in tags.iter() {
        let (ty, count, bytes, align): (u32, u32, Vec<u8>, usize) = match v {
            V::Str(s) => (T_STRING, 1, [s.as_bytes(), &[0]].concat(), 1),
            V::Strs(list) => (
                T_STRING_ARRAY,
                list.len() as u32,
                list.iter().flat_map(|s| [s.as_bytes(), &[0]].concat()).collect(),
                1,
            ),
            V::I16(list) => (T_INT16, list.len() as u32, list.iter().flat_map(|n| n.to_be_bytes()).collect(), 2),
            V::I32(list) => (T_INT32, list.len() as u32, list.iter().flat_map(|n| n.to_be_bytes()).collect(), 4),
        };
        while store.len() & (align - 1) != 0 {
            store.push(0);
        }
        index.push((*tag, ty, store.len() as u32, count));
        store.extend(bytes);
    }
    // The region trailer sits at the end of the data and is what the region tag points to.
    let n_index = index.len() as u32 + 1;
    let trailer_at = store.len() as u32;
    store.extend(region.to_be_bytes());
    store.extend(T_BIN.to_be_bytes());
    store.extend((-((n_index * 16) as i32)).to_be_bytes());
    store.extend(16u32.to_be_bytes());
    let mut out = vec![0x8e, 0xad, 0xe8, 0x01, 0, 0, 0, 0];
    out.extend(n_index.to_be_bytes());
    out.extend((store.len() as u32).to_be_bytes());
    for (tag, ty, off, count) in std::iter::once((region, T_BIN, trailer_at, 16)).chain(index) {
        for n in [tag, ty, off, count] {
            out.extend(n.to_be_bytes());
        }
    }
    out.extend(store);
    out
}

/// A cpio "newc" archive, which is what an rpm carries its files in.
fn cpio(files: &[Entry]) -> Vec<u8> {
    let mut out = Vec::new();
    let pad = |out: &mut Vec<u8>| {
        while out.len() & 3 != 0 {
            out.push(0);
        }
    };
    let put = |out: &mut Vec<u8>, ino: u32, mode: u32, name: &str, data: &[u8]| {
        let fields = [ino, mode, 0, 0, 1, 0, data.len() as u32, 0, 0, 0, 0, name.len() as u32 + 1, 0];
        out.extend(b"070701");
        for f in fields {
            out.extend(format!("{f:08X}").as_bytes());
        }
        out.extend(name.as_bytes());
        out.push(0);
        pad(out);
        out.extend(data);
        pad(out);
    };
    for (i, f) in files.iter().enumerate() {
        put(&mut out, i as u32 + 1, 0o100000 | f.mode, &format!(".{}", f.dest), &f.data);
    }
    put(&mut out, 0, 0, "TRAILER!!!", &[]);
    out
}

pub fn rpm_version(v: &str) -> Result<(), String> {
    if v.contains('-') {
        return Err(format!("an .rpm version cannot contain '-'; {v:?} does"));
    }
    Ok(())
}

pub fn rpm(files: &[Entry], m: &Meta) -> Result<Vec<u8>, String> {
    rpm_version(&m.version)?;
    plain_line("description", &m.description)?;
    plain_line("license", &m.license)?;
    let archive = cpio(files);
    let payload_size = archive.len() as u32;
    let mut gz = flate2::GzBuilder::new().mtime(0).write(Vec::new(), flate2::Compression::best());
    gz.write_all(&archive).map_err(|e| e.to_string())?;
    let payload = gz.finish().map_err(|e| e.to_string())?;

    // Files are grouped by folder; the header lists folders once and points each file at its own.
    let mut dirnames: Vec<String> = Vec::new();
    let (mut dirindex, mut basenames) = (Vec::new(), Vec::new());
    for f in files {
        let (dir, base) = f.dest.rsplit_once('/').unwrap_or(("", &f.dest));
        let dir = format!("{dir}/");
        let at = dirnames.iter().position(|d| *d == dir).unwrap_or_else(|| {
            dirnames.push(dir.clone());
            dirnames.len() - 1
        });
        dirindex.push(at as u32);
        basenames.push(base.to_string());
    }
    let n = files.len();
    let total: u32 = files.iter().map(|f| f.data.len() as u32).sum();
    let s = |v: &str| V::Str(v.to_string());
    let same = |v: &str| V::Strs(vec![v.to_string(); n]);
    let mut tags: Vec<(u32, V)> = vec![
        (1000, s(&m.name)),
        (1001, s(&m.version)),
        (1002, s("1")),
        (1004, s(&m.description)),
        (1005, s(&m.description)),
        (1006, V::I32(vec![0])),
        (1009, V::I32(vec![total])),
        (1014, s(&m.license)),
        (1016, s("Unspecified")),
        (1021, s("linux")),
        (1022, s(arch(false)?)),
        (1028, V::I32(files.iter().map(|f| f.data.len() as u32).collect())),
        (1030, V::I16(files.iter().map(|f| (0o100000 | f.mode) as u16).collect())),
        (1033, V::I16(vec![0; n])),
        (1034, V::I32(vec![0; n])),
        (1035, V::Strs(files.iter().map(|f| crate::sha256::hex(&f.data)).collect())),
        (1036, same("")),
        (1037, V::I32(vec![0; n])),
        (1039, same("root")),
        (1040, same("root")),
        (1045, V::I32(vec![u32::MAX; n])),
        (1047, V::Strs(vec![m.name.clone()])),
        (1048, V::I32(vec![0x0100_000A, 0x0100_000A])),
        (1049, V::Strs(vec!["rpmlib(CompressedFileNames)".into(), "rpmlib(PayloadFilesHavePrefix)".into()])),
        (1050, V::Strs(vec!["3.0.4-1".into(), "4.0-1".into()])),
        (1064, s("cforge")),
        (1095, V::I32(vec![1; n])),
        (1096, V::I32((1..=n as u32).collect())),
        (1097, same("")),
        (1112, V::I32(vec![8])),
        (1113, V::Strs(vec![format!("{}-1", m.version)])),
        (1116, V::I32(dirindex)),
        (1117, V::Strs(basenames)),
        (1118, V::Strs(dirnames)),
        (1124, s("cpio")),
        (1125, s("gzip")),
        (1126, s("9")),
        (5011, V::I32(vec![8])),
        // rpm wants to know what the compressed payload should hash to (algorithm 8 is SHA-256).
        (5092, V::Strs(vec![crate::sha256::hex(&payload)])),
        (5093, V::I32(vec![8])),
    ];
    let main = header(&mut tags, 63);

    // The signature header says how big the rest is and what the main header hashes to.
    let mut sig_tags: Vec<(u32, V)> = vec![
        (273, V::Str(crate::sha256::hex(&main))),
        (1000, V::I32(vec![(main.len() + payload.len()) as u32])),
        (1007, V::I32(vec![payload_size])),
    ];
    let mut sig = header(&mut sig_tags, 62);
    while sig.len() & 7 != 0 {
        sig.push(0);
    }

    let mut out = vec![0xed, 0xab, 0xee, 0xdb, 3, 0, 0, 0]; // magic, version 3.0, binary package
    out.extend(if arch(false)? == "x86_64" { 1u16 } else { 12u16 }.to_be_bytes());
    let mut label = format!("{}-{}-1", m.name, m.version).into_bytes();
    label.resize(66, 0);
    out.extend(label);
    out.extend(1u16.to_be_bytes()); // linux
    out.extend(5u16.to_be_bytes()); // signature header follows
    out.extend([0u8; 16]);
    out.extend(sig);
    out.extend(main);
    out.extend(payload);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn meta() -> Meta {
        Meta {
            name: "demo_app".into(),
            version: "1.2.3".into(),
            description: "A demo".into(),
            maintainer: "Dev <dev@example.org>".into(),
            license: "MIT".into(),
        }
    }

    fn files() -> Vec<Entry> {
        let mut v = vec![
            Entry { dest: "/usr/share/doc/demo/README.md".into(), mode: 0o644, data: b"read".to_vec() },
            Entry { dest: "/usr/bin/demo".into(), mode: 0o755, data: vec![7; 5000] },
            Entry { dest: "/usr/include/demo/d.h".into(), mode: 0o644, data: b"h".to_vec() },
        ];
        v.sort_by(|a, b| a.dest.cmp(&b.dest)); // `entries` hands them over sorted
        v
    }

    /// Splits an ar archive into (name, bytes).
    fn ar(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        assert_eq!(&bytes[..8], b"!<arch>\n");
        let (mut at, mut out) = (8, Vec::new());
        while at < bytes.len() {
            let h = &bytes[at..at + 60];
            assert_eq!(&h[58..], b"`\n");
            let size: usize = String::from_utf8_lossy(&h[48..58]).trim().parse().unwrap();
            out.push((String::from_utf8_lossy(&h[..16]).trim().to_string(), bytes[at + 60..at + 60 + size].to_vec()));
            at += 60 + size + (size & 1);
        }
        out
    }

    fn untar(gz: &[u8]) -> Vec<(String, Vec<u8>, u32, bool)> {
        let mut a = tar::Archive::new(flate2::read::GzDecoder::new(gz));
        a.entries()
            .unwrap()
            .map(|e| {
                let mut e = e.unwrap();
                let mut data = Vec::new();
                e.read_to_end(&mut data).unwrap();
                let path = e.path().unwrap().to_string_lossy().into_owned();
                (path, data, e.header().mode().unwrap(), e.header().entry_type().is_dir())
            })
            .collect()
    }

    #[test]
    fn destinations_follow_the_usual_layout() {
        assert_eq!(destination("d", "bin/x"), "/usr/bin/x");
        assert_eq!(destination("d", "lib/libx.so"), "/usr/lib/libx.so");
        assert_eq!(destination("d", "include/a/b.h"), "/usr/include/a/b.h");
        assert_eq!(destination("d", "LICENSE"), "/usr/share/doc/d/LICENSE");
    }

    #[test]
    fn a_deb_has_the_three_members_and_every_file_with_its_mode() {
        let bytes = deb(&files(), &meta()).unwrap();
        let members = ar(&bytes);
        assert_eq!(
            members.iter().map(|m| m.0.as_str()).collect::<Vec<_>>(),
            ["debian-binary", "control.tar.gz", "data.tar.gz"]
        );
        assert_eq!(members[0].1, b"2.0\n");
        let control = untar(&members[1].1);
        let text = String::from_utf8(control[0].1.clone()).unwrap();
        assert_eq!(control[0].0, "control");
        for want in [
            "Package: demo-app\n",
            "Version: 1.2.3\n",
            "Maintainer: Dev <dev@example.org>\n",
            "Installed-Size: 5\n",
            "Description: A demo\n",
        ] {
            assert!(text.contains(want), "{want} in {text}");
        }
        let data = untar(&members[2].1);
        let names: Vec<&str> = data.iter().map(|d| d.0.as_str()).collect();
        assert_eq!(&names[..3], ["usr/", "usr/bin/", "usr/include/"], "folders come first, sorted");
        let bin = data.iter().find(|d| d.0 == "usr/bin/demo").unwrap();
        assert_eq!((bin.1.len(), bin.2), (5000, 0o755));
        assert!(data.iter().find(|d| d.0 == "usr/include/demo/").unwrap().3);
    }

    #[test]
    fn a_deb_is_reproducible_and_refuses_what_dpkg_would() {
        assert_eq!(deb(&files(), &meta()).unwrap(), deb(&files(), &meta()).unwrap());
        let mut bad = meta();
        bad.version = "v1".into();
        assert!(deb(&files(), &bad).unwrap_err().contains("start with a digit"));
        let mut bad = meta();
        bad.description = "two\nlines".into();
        assert!(deb(&files(), &bad).is_err());
        assert!(deb_name("a").is_err() && deb_name("-x").is_err() && deb_name("a b").is_err());
        assert_eq!(deb_name("My_Lib").unwrap(), "my-lib");
    }

    /// (tag, type, count, offset)
    type Tag = (u32, u32, u32, usize);

    fn be32(b: &[u8], at: usize) -> u32 {
        u32::from_be_bytes(b[at..at + 4].try_into().unwrap())
    }

    /// Reads one header at `at`: (tag -> (type, count, data offset)), the data store, and where the header ends.
    fn read_header(b: &[u8], at: usize) -> (Vec<Tag>, Vec<u8>, usize) {
        assert_eq!(&b[at..at + 8], &[0x8e, 0xad, 0xe8, 0x01, 0, 0, 0, 0]);
        let (n, size) = (be32(b, at + 8) as usize, be32(b, at + 12) as usize);
        let entries = (0..n)
            .map(|i| {
                let e = at + 16 + i * 16;
                (be32(b, e), be32(b, e + 4), be32(b, e + 12), be32(b, e + 8) as usize)
            })
            .collect();
        let store_at = at + 16 + n * 16;
        (entries, b[store_at..store_at + size].to_vec(), store_at + size)
    }

    fn strings(store: &[u8], off: usize, count: u32) -> Vec<String> {
        let mut at = off;
        (0..count)
            .map(|_| {
                let end = at + store[at..].iter().position(|&c| c == 0).unwrap();
                let s = String::from_utf8_lossy(&store[at..end]).into_owned();
                at = end + 1;
                s
            })
            .collect()
    }

    #[test]
    fn an_rpm_has_lead_headers_with_sorted_tags_and_a_payload_of_every_file() {
        let bytes = rpm(&files(), &meta()).unwrap();
        assert_eq!(&bytes[..4], &[0xed, 0xab, 0xee, 0xdb]);
        assert_eq!(&bytes[10..10 + 17], b"demo_app-1.2.3-1\0");
        let (sig, _, sig_end) = read_header(&bytes, 96);
        let main_at = (sig_end + 7) & !7;
        let (tags, store, main_end) = read_header(&bytes, main_at);
        let ids: Vec<u32> = tags.iter().map(|t| t.0).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted, "rpm needs the tags in order");
        assert_eq!(ids[0], 63, "the immutable-region tag leads");
        let get = |tag: u32| tags.iter().find(|t| t.0 == tag).unwrap();
        let name = get(1000);
        assert_eq!(strings(&store, name.3, 1), ["demo_app"]);
        let base = get(1117);
        assert_eq!(strings(&store, base.3, base.2), ["demo", "d.h", "README.md"]);
        // The signature's hash is the hash of the main header exactly as written.
        let (sig_tags, sig_store, _) = read_header(&bytes, 96);
        let digest = sig_tags.iter().find(|t| t.0 == 273).unwrap();
        let main_bytes = &bytes[main_at..main_end];
        assert_eq!(strings(&sig_store, digest.3, 1), [crate::sha256::hex(main_bytes)]);
        // The payload is a gzip cpio holding every file under its path.
        let mut cpio = Vec::new();
        flate2::read::GzDecoder::new(&bytes[main_end..]).read_to_end(&mut cpio).unwrap();
        let text = String::from_utf8_lossy(&cpio);
        for want in ["./usr/bin/demo", "./usr/include/demo/d.h", "./usr/share/doc/demo/README.md", "TRAILER!!!"] {
            assert!(text.contains(want), "{want}");
        }
        assert!(sig.iter().any(|t| t.0 == 1000));
    }

    #[test]
    fn an_rpm_is_reproducible_and_refuses_a_dash_in_the_version() {
        assert_eq!(rpm(&files(), &meta()).unwrap(), rpm(&files(), &meta()).unwrap());
        let mut bad = meta();
        bad.version = "1.0-beta".into();
        assert!(rpm(&files(), &bad).unwrap_err().contains("cannot contain '-'"));
    }
}
