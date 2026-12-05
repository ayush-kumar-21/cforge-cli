//! What the last successful build looked like, so unchanged steps are skipped.
//!
//! Deciding that nothing changed has to be far cheaper than building, so it
//! never reads a file it can vouch for from its size and modified time (the
//! trick git's index uses): each file's SHA-256 is kept in the state file
//! with the stat it was taken at, and reused while the stat still matches.
//! A file modified within [`SLACK`] of being hashed is always read again,
//! because a later edit could leave the same size and timestamp.
use super::depfile;
use super::plan::Step;
use crate::sha256;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Nanoseconds: a stat is only trusted if the file was already this old when hashed.
const SLACK: u128 = 2_000_000_000;

/// Lines in the state file that hold a file's hash rather than a step's.
const FILE_TAG: &str = "#file\t";

struct FileRec {
    size: u64,
    mtime: u128,
    hashed_at: u128,
    hash: String,
    /// Checked or hashed during this run, so safe to reuse without a re-check.
    used: bool,
}

pub struct State {
    root: PathBuf,
    entries: Mutex<BTreeMap<String, String>>,
    files: Mutex<HashMap<String, FileRec>>,
    tools: Mutex<HashMap<String, String>>,
}

/// `<64 hex>.<64 hex>`: anything else in the state file is dropped.
fn is_entry(s: &str) -> bool {
    s.split_once('.').is_some_and(|(a, b)| is_hex(a) && is_hex(b))
}

fn is_hex(p: &str) -> bool {
    p.len() == 64 && p.bytes().all(|b| b.is_ascii_hexdigit())
}

fn nanos(t: SystemTime) -> Option<u128> {
    t.duration_since(UNIX_EPOCH).ok().map(|d| d.as_nanos())
}

fn parse_file_line(rest: &str) -> Option<(String, FileRec)> {
    let mut f = rest.split('\t');
    let path = f.next()?.to_string();
    let size = f.next()?.parse().ok()?;
    let mtime = f.next()?.parse().ok()?;
    let hashed_at = f.next()?.parse().ok()?;
    let hash = f.next()?.to_string();
    (f.next().is_none() && is_hex(&hash)).then_some((path, FileRec { size, mtime, hashed_at, hash, used: false }))
}

impl State {
    /// A missing or unreadable state file is an empty state: everything rebuilds.
    pub fn load(path: &Path, root: &Path) -> State {
        let mut entries = BTreeMap::new();
        let mut files = HashMap::new();
        if let Ok(text) = std::fs::read_to_string(path) {
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix(FILE_TAG) {
                    if let Some((p, rec)) = parse_file_line(rest) {
                        files.insert(p, rec);
                    }
                } else if let Some((out, hash)) = line.rsplit_once('\t') {
                    if is_entry(hash) {
                        entries.insert(out.to_string(), hash.to_string());
                    }
                }
            }
        }
        State {
            root: root.to_path_buf(),
            entries: Mutex::new(entries),
            files: Mutex::new(files),
            tools: Mutex::new(HashMap::new()),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let mut text: String = self.entries.lock().unwrap().iter().map(|(o, h)| format!("{o}\t{h}\n")).collect();
        // Only files this run looked at, so the cache cannot grow without bound.
        let files = self.files.lock().unwrap();
        let mut used: Vec<_> = files.iter().filter(|(_, r)| r.used).collect();
        used.sort_by(|a, b| a.0.cmp(b.0));
        for (p, r) in used {
            text.push_str(&format!("{FILE_TAG}{p}\t{}\t{}\t{}\t{}\n", r.size, r.mtime, r.hashed_at, r.hash));
        }
        // Written beside and renamed over, so a link at `path` is replaced, never followed.
        let tmp = path.with_extension("tmp");
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(&tmp, text)
            .and_then(|()| std::fs::rename(&tmp, path))
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Fresh only if the output exists, was recorded, and nothing it was
    /// built from (command line, inputs, headers the compiler listed) changed.
    pub fn is_fresh(&self, step: &Step) -> bool {
        let key = step.output.to_string_lossy();
        let recorded = self.entries.lock().unwrap().get(key.as_ref()).cloned();
        recorded.is_some_and(|h| self.entry(step).is_some_and(|now| h == now))
    }

    pub fn record(&self, step: &Step) {
        // The step just rewrote its output: whatever was known about it is stale.
        self.files.lock().unwrap().remove(step.output.to_string_lossy().as_ref());
        if let Some(h) = self.entry(step) {
            self.entries.lock().unwrap().insert(step.output.to_string_lossy().into_owned(), h);
        }
    }

    pub fn forget(&self, step: &Step) {
        self.entries.lock().unwrap().remove(step.output.to_string_lossy().as_ref());
    }

    /// What is recorded for a step: the hash of everything it was built from,
    /// then the hash of what it produced, so an output a killed build left
    /// half-written never passes as fresh. `None` if the output is not a plain file.
    fn entry(&self, step: &Step) -> Option<String> {
        let out = self.root.join(&step.output);
        if !std::fs::symlink_metadata(&out).ok()?.file_type().is_file() {
            return None;
        }
        Some(format!("{}.{}", self.fingerprint(step), self.file_hash(&step.output)?))
    }

    /// SHA-256 of a file (relative to the root), from the cache when its size
    /// and modified time still match what was hashed.
    fn file_hash(&self, rel: &Path) -> Option<String> {
        let key = rel.to_string_lossy().into_owned();
        let abs = self.root.join(rel);
        let meta = std::fs::metadata(&abs).ok()?;
        let stat = nanos(meta.modified().ok()?).filter(|_| !key.contains(['\t', '\n']));
        if let Some(mtime) = stat {
            if let Some(r) = self.files.lock().unwrap().get_mut(&key) {
                if r.size == meta.len() && r.mtime == mtime && (r.used || mtime + SLACK <= r.hashed_at) {
                    r.used = true;
                    return Some(r.hash.clone());
                }
            }
        }
        let hash = sha256::hex(&std::fs::read(&abs).ok()?);
        if let Some(mtime) = stat {
            let hashed_at = nanos(SystemTime::now()).unwrap_or(0);
            let rec = FileRec { size: meta.len(), mtime, hashed_at, hash: hash.clone(), used: true };
            self.files.lock().unwrap().insert(key, rec);
        }
        Some(hash)
    }

    fn tool(&self, program: &str) -> String {
        if let Some(t) = self.tools.lock().unwrap().get(program) {
            return t.clone();
        }
        let id = tool_identity(program);
        self.tools.lock().unwrap().insert(program.to_string(), id.clone());
        id
    }

    fn fingerprint(&self, step: &Step) -> String {
        let mut buf: Vec<u8> = Vec::new();
        buf.extend(self.tool(step.argv.first().map(String::as_str).unwrap_or("")).as_bytes());
        buf.push(0);
        for a in &step.argv {
            buf.extend(a.as_bytes());
            buf.push(0);
        }
        let mut files: Vec<PathBuf> = step.inputs.clone();
        if let Some(dep) = &step.depfile {
            if let Ok(text) = std::fs::read_to_string(self.root.join(dep)) {
                files.extend(depfile::parse(&text));
            }
        }
        for f in files {
            buf.extend(f.to_string_lossy().as_bytes());
            match self.file_hash(&f) {
                Some(h) => buf.extend(h.as_bytes()),
                None => buf.extend(b"missing"),
            }
            buf.push(0);
        }
        sha256::hex(&buf)
    }
}

/// Which program a step runs: where it was found and its size and modified
/// time, so an upgraded or swapped compiler rebuilds what it built.
// ponytail: looks at argv[0] only; a wrapper such as ccache hides the real compiler's upgrade
pub fn tool_identity(program: &str) -> String {
    let path = if program.contains(['/', '\\']) {
        Some(PathBuf::from(program))
    } else {
        crate::platform::command_path(program)
    };
    let Some(path) = path else { return format!("{program}:unresolved") };
    match std::fs::metadata(&path) {
        Ok(m) => {
            let secs = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            format!("{}:{}:{secs}", path.display(), m.len())
        }
        Err(_) => format!("{}:unreadable", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan::StepKind;

    struct Fx {
        root: PathBuf,
        state_file: PathBuf,
        step: Step,
    }

    fn fixture(label: &str) -> Fx {
        let root = std::env::temp_dir().join(format!("cforge_state_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.c"), "int a;").unwrap();
        std::fs::write(root.join("h.h"), "int h;").unwrap();
        std::fs::write(root.join("a.o"), "obj").unwrap();
        std::fs::write(root.join("a.o.d"), "a.o: a.c h.h\n").unwrap();
        let step = Step {
            kind: StepKind::Compile,
            output: "a.o".into(),
            inputs: vec!["a.c".into()],
            argv: vec!["cc".into(), "-c".into(), "a.c".into()],
            depfile: Some("a.o.d".into()),
        };
        Fx { state_file: root.join("state"), root, step }
    }

    fn set_mtime(path: &Path, t: SystemTime) {
        std::fs::File::options().write(true).open(path).unwrap().set_modified(t).unwrap();
    }

    fn age_everything(f: &Fx) -> SystemTime {
        let old = SystemTime::now() - std::time::Duration::from_secs(3600);
        for n in ["a.c", "h.h", "a.o", "a.o.d"] {
            set_mtime(&f.root.join(n), old);
        }
        old
    }

    #[test]
    fn a_long_unchanged_file_is_vouched_for_by_its_size_and_time() {
        let f = fixture("statcache");
        let old = age_everything(&f);
        let s = State::load(&f.state_file, &f.root);
        s.record(&f.step);
        s.save(&f.state_file).unwrap();
        // Same size, same timestamp: not read again, so not noticed. This is
        // the documented trade of trusting stat, and proves the cache is used.
        std::fs::write(f.root.join("a.c"), "int b;").unwrap();
        set_mtime(&f.root.join("a.c"), old);
        assert!(State::load(&f.state_file, &f.root).is_fresh(&f.step));
        // A different timestamp is noticed.
        set_mtime(&f.root.join("a.c"), old + std::time::Duration::from_secs(5));
        assert!(!State::load(&f.state_file, &f.root).is_fresh(&f.step));
    }

    #[test]
    fn a_file_changed_right_after_it_was_hashed_is_always_read_again() {
        let f = fixture("racy");
        let s = State::load(&f.state_file, &f.root);
        s.record(&f.step); // the files are brand new, so their stat proves nothing
        s.save(&f.state_file).unwrap();
        let when = std::fs::metadata(f.root.join("a.c")).unwrap().modified().unwrap();
        std::fs::write(f.root.join("a.c"), "int b;").unwrap(); // same size
        set_mtime(&f.root.join("a.c"), when);
        assert!(!State::load(&f.state_file, &f.root).is_fresh(&f.step));
    }

    #[test]
    fn unrecorded_step_is_stale() {
        let f = fixture("unrec");
        assert!(!State::load(&f.state_file, &f.root).is_fresh(&f.step));
    }

    #[test]
    fn recorded_step_is_fresh_until_input_changes() {
        let f = fixture("rec");
        let s = State::load(&f.state_file, &f.root);
        s.record(&f.step);
        assert!(s.is_fresh(&f.step));
        std::fs::write(f.root.join("a.c"), "int changed;").unwrap();
        assert!(!s.is_fresh(&f.step));
    }

    #[test]
    fn header_change_from_depfile_makes_step_stale() {
        let f = fixture("hdr");
        let s = State::load(&f.state_file, &f.root);
        s.record(&f.step);
        std::fs::write(f.root.join("h.h"), "int h2;").unwrap();
        assert!(!s.is_fresh(&f.step));
    }

    #[test]
    fn argv_change_makes_step_stale() {
        let f = fixture("argv");
        let s = State::load(&f.state_file, &f.root);
        s.record(&f.step);
        let mut other = f.step.clone();
        other.argv.push("-O2".into());
        assert!(!s.is_fresh(&other));
    }

    #[test]
    fn replacing_the_compiler_makes_step_stale() {
        let f = fixture("tool");
        let tool = f.root.join("fakecc");
        std::fs::write(&tool, "version 1").unwrap();
        let mut step = f.step.clone();
        step.argv[0] = tool.to_string_lossy().into_owned();
        let s = State::load(&f.state_file, &f.root);
        s.record(&step);
        assert!(s.is_fresh(&step));
        s.save(&f.state_file).unwrap();
        std::fs::write(&tool, "version 2, upgraded").unwrap();
        // A new run (the compiler's identity is looked up once per run).
        assert!(!State::load(&f.state_file, &f.root).is_fresh(&step));
    }

    #[test]
    fn missing_output_is_stale() {
        let f = fixture("out");
        let s = State::load(&f.state_file, &f.root);
        s.record(&f.step);
        std::fs::remove_file(f.root.join("a.o")).unwrap();
        assert!(!s.is_fresh(&f.step));
    }

    #[test]
    fn truncated_object_without_entry_is_stale() {
        let f = fixture("trunc");
        std::fs::write(f.root.join("a.o"), "").unwrap(); // left behind by a killed build
        assert!(!State::load(&f.state_file, &f.root).is_fresh(&f.step));
    }

    #[test]
    fn forget_makes_step_stale_again() {
        let f = fixture("forget");
        let s = State::load(&f.state_file, &f.root);
        s.record(&f.step);
        s.forget(&f.step);
        assert!(!s.is_fresh(&f.step));
    }

    #[test]
    fn save_and_reload_keeps_entries() {
        let f = fixture("save");
        let s = State::load(&f.state_file, &f.root);
        s.record(&f.step);
        s.save(&f.state_file).unwrap();
        assert!(State::load(&f.state_file, &f.root).is_fresh(&f.step));
    }

    #[test]
    fn corrupt_state_file_loads_empty() {
        let f = fixture("corrupt");
        std::fs::write(&f.state_file, [0xff, 0xfe, 0x00, b'\n', b'x']).unwrap();
        assert!(!State::load(&f.state_file, &f.root).is_fresh(&f.step));
    }

    #[test]
    fn output_modified_after_record_is_stale() {
        // A killed build can leave a half-written object whose inputs are unchanged.
        let f = fixture("tamper");
        let s = State::load(&f.state_file, &f.root);
        s.record(&f.step);
        std::fs::write(f.root.join("a.o"), "ob").unwrap();
        assert!(!s.is_fresh(&f.step));
    }

    #[test]
    fn malformed_state_lines_are_ignored() {
        let f = fixture("malformed");
        let s = State::load(&f.state_file, &f.root);
        s.record(&f.step);
        s.save(&f.state_file).unwrap();
        let good = std::fs::read_to_string(&f.state_file).unwrap();
        let (key, _) = good.lines().next().unwrap().rsplit_once('\t').unwrap();
        std::fs::write(&f.state_file, format!("{key}\tnot-a-hash\n")).unwrap();
        assert!(!State::load(&f.state_file, &f.root).is_fresh(&f.step));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_output_is_stale() {
        let f = fixture("symlink");
        let s = State::load(&f.state_file, &f.root);
        s.record(&f.step);
        std::fs::rename(f.root.join("a.o"), f.root.join("real.o")).unwrap();
        std::os::unix::fs::symlink(f.root.join("real.o"), f.root.join("a.o")).unwrap();
        assert!(!s.is_fresh(&f.step));
    }
}
