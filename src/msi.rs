//! A Windows Installer package (`.msi`), written byte for byte: no WiX, no
//! Windows SDK. An `.msi` is a compound file (the OLE "structured storage"
//! format) holding a small relational database, one stream per table, plus the
//! files themselves in an embedded cabinet.
//!
//! Files go to `C:\Program Files\<name>\` as `bin\`, `lib\`, `include\` and
//! `doc\`, per machine. Output is reproducible: every id and GUID is derived
//! from the project's name, version and files, and every time is fixed.
use crate::sysinstall::Meta;
use std::collections::BTreeMap;

// ---------------------------------------------------------------- compound file

const SECTOR: usize = 512;
const MINI: usize = 64;
const CUTOFF: usize = 4096;
const FREE: u32 = 0xFFFF_FFFF;
const END: u32 = 0xFFFF_FFFE;
const FATSECT: u32 = 0xFFFF_FFFD;
const DIFSECT: u32 = 0xFFFF_FFFC;

/// A stream in the root storage. `name` is the real (already encoded) name.
pub struct Stream {
    pub name: String,
    pub data: Vec<u8>,
}

fn u16s(name: &str) -> Vec<u16> {
    name.encode_utf16().collect()
}

/// The directory order of a compound file: shorter names first, then by upper-cased characters.
fn name_order(a: &str, b: &str) -> std::cmp::Ordering {
    let (a, b) = (u16s(a), u16s(b));
    let up = |v: &[u16]| {
        v.iter().map(|c| char::from_u32(*c as u32).map_or(*c, |c| c.to_ascii_uppercase() as u16)).collect::<Vec<_>>()
    };
    a.len().cmp(&b.len()).then_with(|| up(&a).cmp(&up(&b)))
}

struct Ent<'a> {
    name: &'a str,
    kind: u8,
    left: u32,
    right: u32,
    child: u32,
    start: u32,
    size: u32,
    clsid: &'a [u8; 16],
}

fn put_entry(out: &mut Vec<u8>, e: Ent) {
    let Ent { name, kind, left, right, child, start, size, clsid } = e;

    let mut n = u16s(name);
    n.truncate(31);
    let mut field = [0u8; 64];
    for (i, c) in n.iter().enumerate() {
        field[i * 2..i * 2 + 2].copy_from_slice(&c.to_le_bytes());
    }
    out.extend(field);
    out.extend(((n.len() as u16 + 1) * 2).to_le_bytes());
    out.push(kind);
    out.push(1); // black: every node, which is a valid tree for readers that only walk it
    for v in [left, right, child] {
        out.extend(v.to_le_bytes());
    }
    out.extend(clsid);
    out.extend([0u8; 4]); // state bits
    out.extend([0u8; 16]); // created, modified
    out.extend(start.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend([0u8; 4]); // size, high half
}

/// Builds a balanced search tree over `order` (indexes into the entries, sorted) and
/// returns (root, left, right) per entry.
fn tree(sorted: &[usize], left: &mut [u32], right: &mut [u32]) -> u32 {
    if sorted.is_empty() {
        return FREE;
    }
    let mid = sorted.len() / 2;
    let node = sorted[mid];
    left[node] = tree(&sorted[..mid], left, right);
    right[node] = tree(&sorted[mid + 1..], left, right);
    node as u32
}

/// Writes a version 3 compound file whose root holds `streams`.
pub fn compound_file(streams: &[Stream], root_clsid: &[u8; 16]) -> Vec<u8> {
    let sectors = |n: usize| n.div_ceil(SECTOR);
    let big: Vec<usize> = (0..streams.len()).filter(|&i| streams[i].data.len() >= CUTOFF).collect();
    // Small streams share one "mini stream", cut into 64-byte pieces with their own chain table.
    let mut mini_data: Vec<u8> = Vec::new();
    let mut mini_fat: Vec<u32> = Vec::new();
    let mut mini_start = vec![FREE; streams.len()];
    for (i, s) in streams.iter().enumerate() {
        if s.data.is_empty() || s.data.len() >= CUTOFF {
            continue;
        }
        let pieces = s.data.len().div_ceil(MINI);
        mini_start[i] = mini_fat.len() as u32;
        for p in 0..pieces {
            mini_fat.push(if p + 1 == pieces { END } else { mini_fat.len() as u32 + 1 });
        }
        mini_data.extend(&s.data);
        mini_data.resize(mini_fat.len() * MINI, 0);
    }
    let mini_fat_sectors = sectors(mini_fat.len() * 4);
    let mini_data_sectors = sectors(mini_data.len());
    let dir_entries = streams.len() + 1;
    let dir_sectors = dir_entries.div_ceil(4);
    let data_sectors: usize = big.iter().map(|&i| sectors(streams[i].data.len())).sum();
    let body = data_sectors + mini_data_sectors + mini_fat_sectors + dir_sectors;
    // Sectors that describe the others: the FAT, and the extra DIFAT list past 109 FAT sectors.
    let (mut fat, mut difat) = (1usize, 0usize);
    loop {
        let need_fat = (body + fat + difat).div_ceil(128);
        let need_difat = need_fat.saturating_sub(109).div_ceil(127);
        if need_fat == fat && need_difat == difat {
            break;
        }
        (fat, difat) = (need_fat, need_difat);
    }

    // Lay the sectors out: file data, mini stream, mini FAT, directory, FAT, DIFAT.
    let mut next = 0u32;
    let mut chain: Vec<u32> = vec![FREE; (body + fat + difat).div_ceil(128) * 128];
    let mut claim = |count: usize, chain: &mut Vec<u32>| -> u32 {
        let start = next;
        for k in 0..count {
            chain[(next as usize) + k] = if k + 1 == count { END } else { next + k as u32 + 1 };
        }
        next += count as u32;
        if count == 0 {
            FREE
        } else {
            start
        }
    };
    let mut start_of = vec![FREE; streams.len()];
    for &i in &big {
        start_of[i] = claim(sectors(streams[i].data.len()), &mut chain);
    }
    let mini_stream_start = claim(mini_data_sectors, &mut chain);
    let mini_fat_start = claim(mini_fat_sectors, &mut chain);
    let dir_start = claim(dir_sectors, &mut chain);
    let fat_start = next;
    for k in 0..fat {
        chain[(next as usize) + k] = FATSECT;
    }
    next += fat as u32;
    let difat_start = next;
    for k in 0..difat {
        chain[(next as usize) + k] = DIFSECT;
    }

    // Directory: root, then streams; the tree is balanced over the sorted names.
    let mut order: Vec<usize> = (0..streams.len()).collect();
    order.sort_by(|&a, &b| name_order(&streams[a].name, &streams[b].name));
    let (mut left, mut right) = (vec![FREE; dir_entries], vec![FREE; dir_entries]);
    let mut sorted_ids: Vec<usize> = order.iter().map(|i| i + 1).collect();
    sorted_ids.sort_by(|&a, &b| name_order(&streams[a - 1].name, &streams[b - 1].name));
    let top = tree(&sorted_ids, &mut left, &mut right);
    let mut dir = Vec::new();
    put_entry(
        &mut dir,
        Ent {
            name: "Root Entry",
            kind: 5,
            left: FREE,
            right: FREE,
            child: top,
            start: if mini_data.is_empty() { END } else { mini_stream_start },
            size: mini_data.len() as u32,
            clsid: root_clsid,
        },
    );
    for (i, s) in streams.iter().enumerate() {
        let start = if s.data.is_empty() {
            END
        } else if s.data.len() >= CUTOFF {
            start_of[i]
        } else {
            mini_start[i]
        };
        let (left, right) = (left[i + 1], right[i + 1]);
        let ent =
            Ent { name: &s.name, kind: 2, left, right, child: FREE, start, size: s.data.len() as u32, clsid: &[0; 16] };
        put_entry(&mut dir, ent);
    }
    dir.resize(dir_sectors * SECTOR, 0);
    for pad in dir[dir_entries * 128..].chunks_mut(128) {
        pad.fill(0);
        pad[68..80].fill(0xFF); // an unused entry has no neighbours
    }

    let fat_ids: Vec<u32> = (0..fat as u32).map(|k| fat_start + k).collect();
    let mut head = Vec::new();
    head.extend([0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    head.extend([0u8; 16]);
    head.extend(0x003Eu16.to_le_bytes());
    head.extend(3u16.to_le_bytes());
    head.extend(0xFFFEu16.to_le_bytes());
    head.extend(9u16.to_le_bytes());
    head.extend(6u16.to_le_bytes());
    head.extend([0u8; 6]);
    head.extend(0u32.to_le_bytes()); // directory sector count: 0 in version 3
    head.extend((fat as u32).to_le_bytes());
    head.extend(dir_start.to_le_bytes());
    head.extend(0u32.to_le_bytes());
    head.extend((CUTOFF as u32).to_le_bytes());
    head.extend(if mini_fat_sectors == 0 { END } else { mini_fat_start }.to_le_bytes());
    head.extend((mini_fat_sectors as u32).to_le_bytes());
    head.extend(if difat == 0 { END } else { difat_start }.to_le_bytes());
    head.extend((difat as u32).to_le_bytes());
    for k in 0..109 {
        head.extend(fat_ids.get(k).copied().unwrap_or(FREE).to_le_bytes());
    }
    head.resize(SECTOR, 0);

    let mut out = head;
    for &i in &big {
        out.extend(&streams[i].data);
        out.resize(out.len().div_ceil(SECTOR) * SECTOR, 0);
    }
    out.extend(&mini_data);
    out.resize(out.len().div_ceil(SECTOR) * SECTOR, 0);
    let mut mf: Vec<u8> = mini_fat.iter().flat_map(|v| v.to_le_bytes()).collect();
    mf.resize(mini_fat_sectors * SECTOR, 0xFF);
    out.extend(mf);
    out.extend(dir);
    for v in chain.iter().take(fat * 128) {
        out.extend(v.to_le_bytes());
    }
    // The part of the FAT past 109 sectors is listed in DIFAT sectors, 127 ids and a link each.
    for d in 0..difat {
        for k in 0..127 {
            let id = fat_ids.get(109 + d * 127 + k).copied().unwrap_or(FREE);
            out.extend(id.to_le_bytes());
        }
        out.extend(if d + 1 == difat { END } else { difat_start + d as u32 + 1 }.to_le_bytes());
    }
    out
}

// ---------------------------------------------------------------- cabinet

/// One cabinet folder holding `files` uncompressed, named by their `File` table keys, in order.
pub fn cabinet(files: &[(String, &[u8])]) -> Vec<u8> {
    let mut data: Vec<u8> = Vec::new();
    let mut entries: Vec<u8> = Vec::new();
    for (name, bytes) in files {
        entries.extend((bytes.len() as u32).to_le_bytes());
        entries.extend((data.len() as u32).to_le_bytes());
        entries.extend(0u16.to_le_bytes()); // folder 0
        entries.extend(0x5A21u16.to_le_bytes()); // date 2025-01-01
        entries.extend(0u16.to_le_bytes()); // time
        entries.extend(0x20u16.to_le_bytes()); // archive
        entries.extend(name.as_bytes());
        entries.push(0);
        data.extend(*bytes);
    }
    let blocks: Vec<&[u8]> = if data.is_empty() { vec![&[][..]] } else { data.chunks(32768).collect() };
    let folder_at = 36u32;
    let files_at = folder_at + 8;
    let data_at = files_at + entries.len() as u32;
    let total = data_at + blocks.iter().map(|b| 8 + b.len() as u32).sum::<u32>();
    let mut out = b"MSCF".to_vec();
    out.extend(0u32.to_le_bytes());
    out.extend(total.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(files_at.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend([3, 1]); // version 1.3
    out.extend(1u16.to_le_bytes()); // folders
    out.extend((files.len() as u16).to_le_bytes());
    out.extend(0u16.to_le_bytes()); // flags
    out.extend(1u16.to_le_bytes()); // set id
    out.extend(0u16.to_le_bytes()); // cabinet number
    out.extend(data_at.to_le_bytes()); // folder: first data block
    out.extend((blocks.len() as u16).to_le_bytes());
    out.extend(0u16.to_le_bytes()); // stored, not compressed
    out.extend(entries);
    for b in blocks {
        out.extend(0u32.to_le_bytes()); // no checksum
        out.extend((b.len() as u16).to_le_bytes());
        out.extend((b.len() as u16).to_le_bytes());
        out.extend(b);
    }
    out
}

// ---------------------------------------------------------------- the database

/// Names of tables and streams are stored 6 bits to a letter, two letters to a character.
pub fn encode_name(name: &str, table: bool) -> String {
    fn six(c: char) -> Option<u32> {
        match c {
            '0'..='9' => Some(c as u32 - '0' as u32),
            'A'..='Z' => Some(c as u32 - 'A' as u32 + 10),
            'a'..='z' => Some(c as u32 - 'a' as u32 + 36),
            '.' => Some(62),
            '_' => Some(63),
            _ => None,
        }
    }
    // Two letters make one character in 0x3800..0x4800; a lone letter is 0x4800 + it; 0x4840 marks a table.
    let mut out: Vec<u16> = if table { vec![0x4840] } else { Vec::new() };
    let mut it = name.chars().peekable();
    while let Some(c) = it.next() {
        match six(c) {
            Some(a) => match it.peek().and_then(|n| six(*n)) {
                Some(b) => {
                    out.push((0x3800 + a + (b << 6)) as u16);
                    it.next();
                }
                None => out.push((0x4800 + a) as u16),
            },
            None => out.push(c as u16),
        }
    }
    String::from_utf16_lossy(&out)
}

/// Column kinds as the installer stores them in `_Columns`.
#[derive(Clone, Copy)]
enum Col {
    /// string, `key`, `null`able, `loc`alizable, width
    S {
        key: bool,
        null: bool,
        loc: bool,
        width: u16,
    },
    I16 {
        key: bool,
        null: bool,
    },
    I32,
    /// A 32-bit number that is part of the table's primary key.
    I32Key,
}

impl Col {
    fn code(self) -> u16 {
        match self {
            Col::S { key, null, loc, width } => {
                0x0D00
                    | if key { 0x2000 } else { 0 }
                    | if null { 0x1000 } else { 0 }
                    | if loc { 0x0200 } else { 0 }
                    | width
            }
            Col::I16 { key, null } => 0x0502 | if key { 0x2000 } else { 0 } | if null { 0x1000 } else { 0 },
            Col::I32 => 0x0104,
            Col::I32Key => 0x2104,
        }
    }
}

const fn sk(width: u16) -> Col {
    Col::S { key: true, null: false, loc: false, width }
}
const fn s(width: u16) -> Col {
    Col::S { key: false, null: false, loc: false, width }
}
const fn sn(width: u16) -> Col {
    Col::S { key: false, null: true, loc: false, width }
}
const fn l(width: u16) -> Col {
    Col::S { key: false, null: false, loc: true, width }
}
const fn ln(width: u16) -> Col {
    Col::S { key: false, null: true, loc: true, width }
}

#[derive(Clone)]
enum Cell {
    S(String),
    N(i32),
    Null,
}

fn text(v: &str) -> Cell {
    Cell::S(v.to_string())
}

struct Table {
    name: &'static str,
    cols: Vec<(&'static str, Col)>,
    rows: Vec<Vec<Cell>>,
}

/// The string pool: every distinct string once, numbered from 1, counted by use.
#[derive(Default)]
struct Pool {
    list: Vec<String>,
    refs: Vec<u16>,
    at: BTreeMap<String, u16>,
}

impl Pool {
    fn id(&mut self, v: &str) -> u16 {
        if v.is_empty() {
            return 0;
        }
        let i = *self.at.entry(v.to_string()).or_insert_with(|| {
            self.list.push(v.to_string());
            self.refs.push(0);
            self.list.len() as u16
        });
        self.refs[i as usize - 1] = self.refs[i as usize - 1].saturating_add(1);
        i
    }
}

/// One table's rows, a column at a time.
fn table_bytes(t: &Table, pool: &mut Pool) -> Vec<u8> {
    let mut out = Vec::new();
    for (c, (_, col)) in t.cols.iter().enumerate() {
        for row in &t.rows {
            match (col, &row[c]) {
                (Col::S { .. }, Cell::S(v)) => out.extend(pool.id(v).to_le_bytes()),
                (Col::S { .. }, _) => out.extend(0u16.to_le_bytes()),
                (Col::I16 { .. }, Cell::N(n)) => out.extend(((*n as u16).wrapping_add(0x8000)).to_le_bytes()),
                (Col::I16 { .. }, _) => out.extend(0u16.to_le_bytes()),
                (Col::I32 | Col::I32Key, Cell::N(n)) => {
                    out.extend(((*n as u32).wrapping_add(0x8000_0000)).to_le_bytes())
                }
                (Col::I32 | Col::I32Key, _) => out.extend(0u32.to_le_bytes()),
            }
        }
    }
    out
}

/// A GUID made from what identifies it, so the same project gives the same package.
fn guid(parts: &[&str]) -> String {
    let h = crate::sha256::hex(parts.join("\0").as_bytes());
    let h = h.to_ascii_uppercase();
    format!("{{{}-{}-4{}-A{}-{}}}", &h[0..8], &h[8..12], &h[13..16], &h[17..20], &h[20..32])
}

/// `name.ext` as the installer wants it when the long name is not a legal 8.3 name: `SHORT.EXT|long.name`.
fn file_name(long: &str, n: usize) -> String {
    let (base, ext) = long.rsplit_once('.').unwrap_or((long, ""));
    let legal = |s: &str, max: usize| {
        !s.is_empty()
            && s.len() <= max
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !s.chars().any(|c| c.is_ascii_lowercase())
    };
    if legal(base, 8) && (ext.is_empty() || legal(ext, 3)) {
        return long.to_string();
    }
    let ext: String = ext.chars().filter(char::is_ascii_alphanumeric).take(3).collect::<String>().to_ascii_uppercase();
    let short = format!("F{n:05}");
    format!("{}|{long}", if ext.is_empty() { short } else { format!("{short}.{ext}") })
}

/// `1.2.3` style versions only: the installer compares them as three numbers.
pub fn msi_version(v: &str) -> Result<(), String> {
    let parts: Vec<&str> = v.split('.').collect();
    let ok = (1..=3).contains(&parts.len())
        && parts.iter().all(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()))
        && parts[0].parse::<u32>().is_ok_and(|n| n <= 255)
        && parts.get(1).is_none_or(|p| p.parse::<u32>().is_ok_and(|n| n <= 255))
        && parts.get(2).is_none_or(|p| p.parse::<u32>().is_ok_and(|n| n <= 65535));
    if ok {
        Ok(())
    } else {
        Err(format!("an .msi version must be 1 to 3 numbers like 1.2.3 (at most 255.255.65535); {v:?} is not"))
    }
}

fn ascii(what: &str, v: &str) -> Result<(), String> {
    crate::sysinstall::plain_line(what, v)?;
    if !v.is_ascii() {
        return Err(format!("{what} must be plain ASCII for an .msi"));
    }
    Ok(())
}

/// The summary information stream: who made the package and what it needs.
fn summary(meta: &Meta, package_code: &str, x64: bool) -> Vec<u8> {
    let template = if x64 { "x64;1033" } else { "Arm64;1033" };
    let mut props: Vec<(u32, Vec<u8>)> = Vec::new();
    let str_prop = |v: &str| {
        let mut b = 30u32.to_le_bytes().to_vec();
        b.extend((v.len() as u32 + 1).to_le_bytes());
        b.extend(v.as_bytes());
        b.push(0);
        while b.len() & 3 != 0 {
            b.push(0);
        }
        b
    };
    let int_prop = |v: u32| [3u32.to_le_bytes(), v.to_le_bytes()].concat();
    props.push((1, [2u32.to_le_bytes().to_vec(), 1252u32.to_le_bytes().to_vec()].concat())); // code page
    props.push((2, str_prop("Installation Database")));
    props.push((3, str_prop(&meta.name)));
    props.push((4, str_prop(&meta.maintainer)));
    props.push((6, str_prop(&meta.description)));
    props.push((7, str_prop(template)));
    props.push((9, str_prop(package_code)));
    props.push((14, int_prop(200)));
    props.push((15, int_prop(2)));
    props.push((18, str_prop("cforge")));
    props.push((19, int_prop(2)));
    let header = 8 + 8 * props.len() as u32; // size, count, then (id, offset) per property
    let mut index = Vec::new();
    let mut values: Vec<u8> = Vec::new();
    for (id, v) in &props {
        index.extend(id.to_le_bytes());
        index.extend((header + values.len() as u32).to_le_bytes());
        values.extend(v);
    }
    let mut section = (header + values.len() as u32).to_le_bytes().to_vec();
    section.extend((props.len() as u32).to_le_bytes());
    section.extend(index);
    section.extend(values);
    let mut out = vec![0xFE, 0xFF, 0, 0]; // byte order, version
    out.extend(0x0002_0006u32.to_le_bytes()); // written on Windows
    out.extend([0u8; 16]);
    out.extend(1u32.to_le_bytes()); // one property set
                                    // FMTID_SummaryInformation {F29F85E0-4FF9-1068-AB91-08002B27B3D9}
    out.extend([0xE0, 0x85, 0x9F, 0xF2, 0xF9, 0x4F, 0x68, 0x10, 0xAB, 0x91, 0x08, 0x00, 0x2B, 0x27, 0xB3, 0xD9]);
    out.extend(48u32.to_le_bytes());
    out.extend(section);
    out
}

/// Builds the package. `files` are (path on the installed system relative to the
/// install folder with `/` — `bin/x.exe` —, bytes).
pub fn msi(files: &[(String, Vec<u8>)], meta: &Meta) -> Result<Vec<u8>, String> {
    ascii("description", &meta.description)?;
    ascii("maintainer", &meta.maintainer)?;
    ascii("name", &meta.name)?;
    msi_version(&meta.version)?;
    let x64 = match std::env::consts::ARCH {
        "x86_64" => true,
        "aarch64" => false,
        other => return Err(format!("no .msi for {other} processors")),
    };
    let mut sorted: Vec<&(String, Vec<u8>)> = files.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    sorted.dedup_by(|a, b| a.0 == b.0);

    // Folders: every distinct parent path gets an id; the install folder is the first.
    let mut dirs: Vec<(String, String, String)> = Vec::new(); // (id, parent id, name)
    let mut dir_id: BTreeMap<String, String> = BTreeMap::new();
    dir_id.insert(String::new(), "INSTALLDIR".into());
    for (path, _) in &sorted {
        let mut so_far = String::new();
        for part in path.split('/').take(path.split('/').count() - 1) {
            let parent = dir_id[&so_far].clone();
            so_far = if so_far.is_empty() { part.to_string() } else { format!("{so_far}/{part}") };
            if !dir_id.contains_key(&so_far) {
                let id = format!("D{}", dir_id.len());
                dirs.push((id.clone(), parent, part.to_string()));
                dir_id.insert(so_far.clone(), id);
            }
        }
    }

    let product_code = guid(&["product", &meta.name, &meta.version]);
    let upgrade_code = guid(&["upgrade", &meta.name]);
    let content: String =
        sorted.iter().map(|(p, d)| format!("{p}:{}", crate::sha256::hex(d))).collect::<Vec<_>>().join("\n");
    let package_code = guid(&["package", &meta.name, &meta.version, &content]);
    let root_folder = if x64 { "ProgramFiles64Folder" } else { "ProgramFilesFolder" };

    let mut property = Table { name: "Property", cols: vec![("Property", sk(72)), ("Value", l(0))], rows: vec![] };
    for (k, v) in [
        ("ProductCode", product_code.as_str()),
        ("ProductName", meta.name.as_str()),
        ("ProductVersion", meta.version.as_str()),
        ("Manufacturer", meta.maintainer.as_str()),
        ("ProductLanguage", "1033"),
        ("UpgradeCode", upgrade_code.as_str()),
        ("ALLUSERS", "1"),
    ] {
        property.rows.push(vec![text(k), text(v)]);
    }
    let mut directory = Table {
        name: "Directory",
        cols: vec![("Directory", sk(72)), ("Directory_Parent", sn(72)), ("DefaultDir", l(255))],
        rows: vec![
            vec![text("TARGETDIR"), Cell::Null, text("SourceDir")],
            vec![text(root_folder), text("TARGETDIR"), text(".")],
            vec![text("INSTALLDIR"), text(root_folder), text(&meta.name)],
        ],
    };
    for (id, parent, name) in &dirs {
        directory.rows.push(vec![text(id), text(parent), text(&file_name(name, directory.rows.len()))]);
    }
    let mut component = Table {
        name: "Component",
        cols: vec![
            ("Component", sk(72)),
            ("ComponentId", sn(38)),
            ("Directory_", s(72)),
            ("Attributes", Col::I16 { key: false, null: false }),
            ("Condition", sn(255)),
            ("KeyPath", sn(72)),
        ],
        rows: vec![],
    };
    let mut feature_components =
        Table { name: "FeatureComponents", cols: vec![("Feature_", sk(38)), ("Component_", sk(72))], rows: vec![] };
    let mut file_table = Table {
        name: "File",
        cols: vec![
            ("File", sk(72)),
            ("Component_", s(72)),
            ("FileName", l(255)),
            ("FileSize", Col::I32),
            ("Version", sn(72)),
            ("Language", sn(20)),
            ("Attributes", Col::I16 { key: false, null: true }),
            ("Sequence", Col::I16 { key: false, null: false }),
        ],
        rows: vec![],
    };
    let mut cab_files: Vec<(String, &[u8])> = Vec::new();
    for (i, (path, data)) in sorted.iter().enumerate() {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let id = format!("f{}", i + 1);
        let comp = format!("c{}", i + 1);
        component.rows.push(vec![
            text(&comp),
            text(&guid(&["component", &meta.name, path])),
            text(&dir_id[folder]),
            Cell::N(if x64 { 256 } else { 0 }),
            Cell::Null,
            text(&id),
        ]);
        feature_components.rows.push(vec![text("Main"), text(&comp)]);
        file_table.rows.push(vec![
            text(&id),
            text(&comp),
            text(&file_name(name, i + 1)),
            Cell::N(data.len() as i32),
            Cell::Null,
            Cell::Null,
            Cell::Null,
            Cell::N(i as i32 + 1),
        ]);
        cab_files.push((id, data.as_slice()));
    }
    let feature = Table {
        name: "Feature",
        cols: vec![
            ("Feature", sk(38)),
            ("Feature_Parent", sn(38)),
            ("Title", ln(64)),
            ("Description", ln(255)),
            ("Display", Col::I16 { key: false, null: true }),
            ("Level", Col::I16 { key: false, null: false }),
            ("Directory_", sn(72)),
            ("Attributes", Col::I16 { key: false, null: false }),
        ],
        rows: vec![vec![
            text("Main"),
            Cell::Null,
            text(&meta.name),
            text(&meta.description),
            Cell::N(1),
            Cell::N(1),
            text("INSTALLDIR"),
            Cell::N(0),
        ]],
    };
    let media = Table {
        name: "Media",
        cols: vec![
            ("DiskId", Col::I16 { key: true, null: false }),
            ("LastSequence", Col::I16 { key: false, null: false }),
            ("DiskPrompt", ln(64)),
            ("Cabinet", sn(255)),
            ("VolumeLabel", sn(32)),
            ("Source", sn(72)),
        ],
        rows: vec![vec![
            Cell::N(1),
            Cell::N(sorted.len() as i32),
            Cell::Null,
            text("#cab1.cab"),
            Cell::Null,
            Cell::Null,
        ]],
    };
    // A newer package of the same project replaces an older one; an older one never replaces a newer one.
    let key_text = |width: u16| Col::S { key: true, null: true, loc: false, width };
    let upgrade = Table {
        name: "Upgrade",
        cols: vec![
            ("UpgradeCode", sk(38)),
            ("VersionMin", key_text(20)),
            ("VersionMax", key_text(20)),
            ("Language", key_text(255)),
            ("Attributes", Col::I32Key),
            ("Remove", ln(255)),
            ("ActionProperty", s(72)),
        ],
        rows: vec![
            // 0 <= older < this one: remove it (version minimum inclusive = 256).
            vec![
                text(&upgrade_code),
                text("0.0.0"),
                text(&meta.version),
                Cell::Null,
                Cell::N(256),
                Cell::Null,
                text("PREVIOUSVERSIONSINSTALLED"),
            ],
            // newer than this one: only detect it (only detect = 2).
            vec![
                text(&upgrade_code),
                text(&meta.version),
                Cell::Null,
                Cell::Null,
                Cell::N(2),
                Cell::Null,
                text("NEWERPRODUCTFOUND"),
            ],
        ],
    };
    let launch = Table {
        name: "LaunchCondition",
        cols: vec![("Condition", sk(255)), ("Description", l(255))],
        rows: vec![vec![
            text("NOT NEWERPRODUCTFOUND"),
            text(&format!("A newer version of {} is already installed.", meta.name)),
        ]],
    };
    // The folder with the programs goes on the machine's PATH, and comes off it again on uninstall.
    let env_component = sorted.iter().any(|(p, _)| p.starts_with("bin/")).then(|| {
        component.rows.push(vec![
            text("cPath"),
            text(&guid(&["component", &meta.name, "path"])),
            text("INSTALLDIR"),
            Cell::N(if x64 { 256 } else { 0 }),
            Cell::Null,
            Cell::Null,
        ]);
        feature_components.rows.push(vec![text("Main"), text("cPath")]);
    });
    let environment = Table {
        name: "Environment",
        cols: vec![("Environment", sk(72)), ("Name", l(255)), ("Value", ln(255)), ("Component_", s(72))],
        rows: if env_component.is_some() {
            // `=` set, `-` remove again on uninstall, `*` the machine's variable; `[~];` adds to what is there.
            vec![vec![text("PathEntry"), text("=-*Path"), text("[~];[INSTALLDIR]bin"), text("cPath")]]
        } else {
            vec![]
        },
    };
    let sequence = Table {
        name: "InstallExecuteSequence",
        cols: vec![("Action", sk(72)), ("Condition", sn(255)), ("Sequence", Col::I16 { key: false, null: true })],
        rows: [
            ("FindRelatedProducts", 200),
            ("LaunchConditions", 410),
            ("CostInitialize", 800),
            ("FileCost", 900),
            ("CostFinalize", 1000),
            ("InstallValidate", 1400),
            ("RemoveExistingProducts", 1450),
            ("InstallInitialize", 1500),
            ("ProcessComponents", 1600),
            ("UnpublishFeatures", 1800),
            ("RemoveEnvironmentStrings", 3300),
            ("RemoveFiles", 3500),
            ("InstallFiles", 4000),
            ("WriteEnvironmentStrings", 5200),
            ("RegisterProduct", 6100),
            ("PublishFeatures", 6300),
            ("PublishProduct", 6400),
            ("InstallFinalize", 6600),
        ]
        .iter()
        .map(|(a, n)| vec![text(a), Cell::Null, Cell::N(*n)])
        .collect(),
    };
    let mut tables =
        vec![property, directory, component, feature, feature_components, file_table, media, upgrade, launch];
    if !environment.rows.is_empty() {
        tables.push(environment);
    }
    tables.push(sequence);

    // The catalog tables describe the others; every table is written a column at a time.
    let mut pool = Pool::default();
    let mut streams: Vec<Stream> = Vec::new();
    let mut tables_catalog = Table { name: "_Tables", cols: vec![("Name", sk(64))], rows: vec![] };
    let mut columns = Table {
        name: "_Columns",
        cols: vec![
            ("Table", sk(64)),
            ("Number", Col::I16 { key: true, null: false }),
            ("Name", sk(64)),
            ("Type", Col::I16 { key: false, null: false }),
        ],
        rows: vec![],
    };
    for t in &tables {
        tables_catalog.rows.push(vec![text(t.name)]);
        for (n, (name, col)) in t.cols.iter().enumerate() {
            columns.rows.push(vec![text(t.name), Cell::N(n as i32 + 1), text(name), Cell::N(col.code() as i32)]);
        }
    }
    for t in tables.iter().chain([&tables_catalog, &columns]) {
        let data = table_bytes(t, &mut pool);
        streams.push(Stream { name: encode_name(t.name, true), data });
    }
    // The pool: a header, then each string's length and use count; the characters are a separate stream.
    let mut pool_stream = vec![0u8; 4]; // code page 0 (neutral), 2-byte string numbers
    let mut chars = Vec::new();
    for (v, refs) in pool.list.iter().zip(&pool.refs) {
        pool_stream.extend((v.len() as u16).to_le_bytes());
        pool_stream.extend(refs.to_le_bytes());
        chars.extend(v.as_bytes());
    }
    streams.push(Stream { name: encode_name("_StringPool", true), data: pool_stream });
    streams.push(Stream { name: encode_name("_StringData", true), data: chars });
    streams.push(Stream { name: "\u{5}SummaryInformation".into(), data: summary(meta, &package_code, x64) });
    streams.push(Stream { name: encode_name("cab1.cab", false), data: cabinet(&cab_files) });
    // {000C1084-0000-0000-C000-000000000046}: an Installer Package
    let clsid = [0x84, 0x10, 0x0C, 0x00, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46];
    Ok(compound_file(&streams, &clsid))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn le32(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    /// Reads a compound file back: (name, bytes) for every stream in the root.
    fn read_compound(b: &[u8]) -> Vec<(String, Vec<u8>)> {
        assert_eq!(&b[..8], &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
        let sector = |n: u32| &b[(n as usize + 1) * SECTOR..(n as usize + 2) * SECTOR];
        let mut fat_ids: Vec<u32> = (0..109).map(|k| le32(b, 76 + k * 4)).filter(|&v| v != FREE).collect();
        let mut dif = le32(b, 68);
        while dif != END && dif != FREE {
            let s = sector(dif);
            fat_ids.extend((0..127).map(|k| le32(s, k * 4)).filter(|&v| v != FREE));
            dif = le32(s, 508);
        }
        assert_eq!(fat_ids.len() as u32, le32(b, 44), "FAT sector count");
        let fat: Vec<u32> = fat_ids.iter().flat_map(|&f| (0..128).map(move |k| le32(sector(f), k * 4))).collect();
        let chain = |start: u32| {
            let mut out = Vec::new();
            let mut at = start;
            while at != END {
                out.extend(sector(at));
                at = fat[at as usize];
            }
            out
        };
        let dir = chain(le32(b, 48));
        let mini_fat: Vec<u32> = if le32(b, 60) == END {
            vec![]
        } else {
            chain(le32(b, 60)).chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect()
        };
        let entry = |i: usize| &dir[i * 128..(i + 1) * 128];
        let mini_stream = if le32(entry(0), 116) == END { vec![] } else { chain(le32(entry(0), 116)) };
        let mut out = Vec::new();
        let mut stack = vec![le32(entry(0), 76)];
        while let Some(i) = stack.pop() {
            if i == FREE {
                continue;
            }
            let e = entry(i as usize);
            let len = u16::from_le_bytes([e[64], e[65]]) as usize / 2 - 1;
            let name =
                String::from_utf16(&(0..len).map(|k| u16::from_le_bytes([e[k * 2], e[k * 2 + 1]])).collect::<Vec<_>>())
                    .unwrap();
            let (start, size) = (le32(e, 116), le32(e, 120) as usize);
            let data = if size == 0 {
                vec![]
            } else if size >= CUTOFF {
                chain(start)[..size].to_vec()
            } else {
                let mut d = Vec::new();
                let mut at = start;
                while at != END {
                    d.extend(&mini_stream[at as usize * MINI..(at as usize + 1) * MINI]);
                    at = mini_fat[at as usize];
                }
                d[..size].to_vec()
            };
            out.push((name, data));
            stack.push(le32(e, 68));
            stack.push(le32(e, 72));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    #[test]
    fn a_compound_file_returns_every_stream_small_big_and_empty() {
        let streams: Vec<Stream> = [
            ("tiny", 10usize),
            ("mid", 4095),
            ("edge", 4096),
            ("big", 100_000),
            ("empty", 0),
            ("zz", 64),
            ("Alpha", 65),
        ]
        .iter()
        .map(|(n, len)| Stream { name: n.to_string(), data: (0..*len).map(|i| (i * 7 + n.len()) as u8).collect() })
        .collect();
        let back = read_compound(&compound_file(&streams, &[0; 16]));
        let mut want: Vec<(String, Vec<u8>)> = streams.into_iter().map(|s| (s.name, s.data)).collect();
        want.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(back, want);
    }

    #[test]
    fn a_file_past_what_109_fat_sectors_cover_still_reads_back() {
        // 109 FAT sectors map about 7 MB; this is 9 MB, which needs the DIFAT chain.
        let data: Vec<u8> = (0..9_000_000u32).map(|i| (i % 251) as u8).collect();
        let back = read_compound(&compound_file(&[Stream { name: "cab".into(), data: data.clone() }], &[0; 16]));
        assert!(back[0].1 == data);
    }

    #[test]
    fn names_are_packed_six_bits_to_a_letter() {
        // "ab": a=36, b=37 -> 0x3800 + 36 + (37 << 6); a table name starts with 0x4840.
        assert_eq!(encode_name("ab", false), char::from_u32(0x3800 + 36 + (37 << 6)).unwrap().to_string());
        assert_eq!(encode_name("a", false), char::from_u32(0x4800 + 36).unwrap().to_string());
        assert_eq!(encode_name("a", true).chars().next(), char::from_u32(0x4840));
        assert_eq!(encode_name("\u{5}Sum", false).chars().next(), Some('\u{5}'));
    }

    #[test]
    fn a_cabinet_lists_its_files_in_order_with_their_bytes() {
        let cab = cabinet(&[("f1".into(), b"hello"), ("f2".into(), &[9u8; 70_000])]);
        assert_eq!(&cab[..4], b"MSCF");
        assert_eq!(le32(&cab, 8) as usize, cab.len());
        assert_eq!(u16::from_le_bytes([cab[28], cab[29]]), 2, "files");
        let files_at = le32(&cab, 16) as usize;
        assert_eq!(le32(&cab, files_at), 5);
        let data_at = le32(&cab, 36) as usize;
        let blocks = u16::from_le_bytes([cab[40], cab[41]]);
        assert_eq!(blocks, 3, "70005 bytes in blocks of 32768");
        assert_eq!(&cab[data_at + 8..data_at + 13], b"hello");
    }

    #[test]
    fn versions_and_names_follow_what_the_installer_accepts() {
        for ok in ["1", "1.2", "1.2.3", "255.255.65535"] {
            assert!(msi_version(ok).is_ok(), "{ok}");
        }
        for bad in ["", "1.2.3.4", "1.x", "256.0", "1.2.65536", "1-beta", "01234567"] {
            assert!(msi_version(bad).is_err(), "{bad}");
        }
        assert_eq!(file_name("README.MD", 2), "README.MD");
        assert_eq!(file_name("hello.exe", 1), "F00001.EXE|hello.exe");
        assert_eq!(file_name("libdemo.dll", 3), "F00003.DLL|libdemo.dll");
    }

    #[test]
    fn the_same_inputs_give_the_same_package_and_a_new_version_a_new_product() {
        let meta = |v: &str| Meta {
            name: "demo".into(),
            version: v.into(),
            description: "A demo".into(),
            maintainer: "Dev".into(),
            license: "MIT".into(),
        };
        let files = vec![("bin/demo.exe".to_string(), vec![1u8; 9000]), ("doc/README.md".to_string(), b"hi".to_vec())];
        if !matches!(std::env::consts::ARCH, "x86_64" | "aarch64") {
            return;
        }
        let a = msi(&files, &meta("1.0.0")).unwrap();
        assert_eq!(a, msi(&files, &meta("1.0.0")).unwrap());
        assert_ne!(a, msi(&files, &meta("1.0.1")).unwrap());
        let streams = read_compound(&a);
        let names: Vec<&str> = streams.iter().map(|s| s.0.as_str()).collect();
        assert!(
            names.contains(&"\u{5}SummaryInformation") && names.contains(&encode_name("cab1.cab", false).as_str()),
            "{names:?}"
        );
        let cab = &streams.iter().find(|s| s.0 == encode_name("cab1.cab", false)).unwrap().1;
        assert_eq!(&cab[..4], b"MSCF");
        assert_eq!(guid(&["a"]).len(), 38);
    }

    #[test]
    fn a_package_upgrades_older_ones_and_puts_its_programs_on_the_path() {
        if !matches!(std::env::consts::ARCH, "x86_64" | "aarch64") {
            return;
        }
        let meta = Meta {
            name: "demo".into(),
            version: "1.0.0".into(),
            description: "A demo".into(),
            maintainer: "Dev".into(),
            license: "MIT".into(),
        };
        let has = |pkg: &[u8], table: &str| read_compound(pkg).iter().any(|s| s.0 == encode_name(table, true));
        let with_bin = msi(&[("bin/demo.exe".to_string(), vec![1u8; 100])], &meta).unwrap();
        for t in ["Upgrade", "LaunchCondition", "Environment"] {
            assert!(has(&with_bin, t), "{t} missing");
        }
        // A package with no programs has nothing to put on the path.
        let lib_only = msi(&[("lib/demo.dll".to_string(), vec![1u8; 100])], &meta).unwrap();
        assert!(has(&lib_only, "Upgrade") && !has(&lib_only, "Environment"));
    }

    #[test]
    fn the_summary_stream_lists_each_property_where_its_index_says() {
        let meta = Meta {
            name: "demo".into(),
            version: "1.0.0".into(),
            description: "A demo".into(),
            maintainer: "Dev".into(),
            license: "MIT".into(),
        };
        let b = summary(&meta, "{GUID}", true);
        let section = le32(&b, 44) as usize; // where the property section starts
        let (size, count) = (le32(&b, section) as usize, le32(&b, section + 4) as usize);
        assert_eq!(size, b.len() - section, "the section runs to the end of the stream");
        let mut seen = std::collections::BTreeMap::new();
        for k in 0..count {
            let (id, off) = (le32(&b, section + 8 + k * 8), le32(&b, section + 8 + k * 8 + 4) as usize);
            assert!(off >= 8 + count * 8 && off < size, "property {id} points into the values");
            let at = section + off;
            let kind = le32(&b, at);
            let val = if kind == 30 {
                String::from_utf8_lossy(&b[at + 8..at + 8 + le32(&b, at + 4) as usize - 1]).into_owned()
            } else {
                le32(&b, at + 4).to_string()
            };
            seen.insert(id, val);
        }
        assert_eq!(seen[&2], "Installation Database");
        assert_eq!(seen[&7], "x64;1033");
        assert_eq!(seen[&9], "{GUID}");
        assert_eq!(seen[&14], "200");
        assert_eq!(seen[&1], "1252");
    }
}
