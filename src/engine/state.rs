//! What the last successful build looked like, so unchanged steps are skipped.
use super::depfile;
use super::plan::Step;
use crate::sha256;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub struct State {
    root: PathBuf,
    entries: BTreeMap<String, String>,
}

/// `<64 hex>.<64 hex>`: anything else in the state file is dropped.
fn is_entry(s: &str) -> bool {
    let hex = |p: &str| p.len() == 64 && p.bytes().all(|b| b.is_ascii_hexdigit());
    s.split_once('.').is_some_and(|(a, b)| hex(a) && hex(b))
}

impl State {
    /// A missing or unreadable state file is an empty state: everything rebuilds.
    pub fn load(path: &Path, root: &Path) -> State {
        let mut entries = BTreeMap::new();
        if let Ok(text) = std::fs::read_to_string(path) {
            for line in text.lines() {
                if let Some((out, hash)) = line.rsplit_once('\t') {
                    if is_entry(hash) {
                        entries.insert(out.to_string(), hash.to_string());
                    }
                }
            }
        }
        State { root: root.to_path_buf(), entries }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text: String = self.entries.iter().map(|(o, h)| format!("{o}\t{h}\n")).collect();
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
        self.entries.get(key.as_ref()).is_some_and(|h| self.entry(step).is_some_and(|now| *h == now))
    }

    pub fn record(&mut self, step: &Step) {
        if let Some(h) = self.entry(step) {
            self.entries.insert(step.output.to_string_lossy().into_owned(), h);
        }
    }

    pub fn forget(&mut self, step: &Step) {
        self.entries.remove(step.output.to_string_lossy().as_ref());
    }

    /// What is recorded for a step: the hash of everything it was built from,
    /// then the hash of what it produced, so an output a killed build left
    /// half-written never passes as fresh. `None` if the output is not a plain file.
    fn entry(&self, step: &Step) -> Option<String> {
        let out = self.root.join(&step.output);
        if !std::fs::symlink_metadata(&out).ok()?.file_type().is_file() {
            return None;
        }
        Some(format!("{}.{}", self.fingerprint(step), sha256::hex(&std::fs::read(out).ok()?)))
    }

    // ponytail: hashes file contents every build; switch to mtime+size when projects reach thousands of files
    fn fingerprint(&self, step: &Step) -> String {
        let mut buf: Vec<u8> = Vec::new();
        buf.extend(tool_identity(step.argv.first().map(String::as_str).unwrap_or("")).as_bytes());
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
            match std::fs::read(self.root.join(&f)) {
                Ok(c) => buf.extend(sha256::hex(&c).as_bytes()),
                Err(_) => buf.extend(b"missing"),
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

    #[test]
    fn unrecorded_step_is_stale() {
        let f = fixture("unrec");
        assert!(!State::load(&f.state_file, &f.root).is_fresh(&f.step));
    }

    #[test]
    fn recorded_step_is_fresh_until_input_changes() {
        let f = fixture("rec");
        let mut s = State::load(&f.state_file, &f.root);
        s.record(&f.step);
        assert!(s.is_fresh(&f.step));
        std::fs::write(f.root.join("a.c"), "int changed;").unwrap();
        assert!(!s.is_fresh(&f.step));
    }

    #[test]
    fn header_change_from_depfile_makes_step_stale() {
        let f = fixture("hdr");
        let mut s = State::load(&f.state_file, &f.root);
        s.record(&f.step);
        std::fs::write(f.root.join("h.h"), "int h2;").unwrap();
        assert!(!s.is_fresh(&f.step));
    }

    #[test]
    fn argv_change_makes_step_stale() {
        let f = fixture("argv");
        let mut s = State::load(&f.state_file, &f.root);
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
        let mut s = State::load(&f.state_file, &f.root);
        s.record(&step);
        assert!(s.is_fresh(&step));
        std::fs::write(&tool, "version 2, upgraded").unwrap();
        assert!(!s.is_fresh(&step));
    }

    #[test]
    fn missing_output_is_stale() {
        let f = fixture("out");
        let mut s = State::load(&f.state_file, &f.root);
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
        let mut s = State::load(&f.state_file, &f.root);
        s.record(&f.step);
        s.forget(&f.step);
        assert!(!s.is_fresh(&f.step));
    }

    #[test]
    fn save_and_reload_keeps_entries() {
        let f = fixture("save");
        let mut s = State::load(&f.state_file, &f.root);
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
        let mut s = State::load(&f.state_file, &f.root);
        s.record(&f.step);
        std::fs::write(f.root.join("a.o"), "ob").unwrap();
        assert!(!s.is_fresh(&f.step));
    }

    #[test]
    fn malformed_state_lines_are_ignored() {
        let f = fixture("malformed");
        let mut s = State::load(&f.state_file, &f.root);
        s.record(&f.step);
        s.save(&f.state_file).unwrap();
        let good = std::fs::read_to_string(&f.state_file).unwrap();
        let (key, _) = good.trim_end().rsplit_once('\t').unwrap();
        std::fs::write(&f.state_file, format!("{key}\tnot-a-hash\n")).unwrap();
        assert!(!State::load(&f.state_file, &f.root).is_fresh(&f.step));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_output_is_stale() {
        let f = fixture("symlink");
        let mut s = State::load(&f.state_file, &f.root);
        s.record(&f.step);
        std::fs::rename(f.root.join("a.o"), f.root.join("real.o")).unwrap();
        std::os::unix::fs::symlink(f.root.join("real.o"), f.root.join("a.o")).unwrap();
        assert!(!s.is_fresh(&f.step));
    }
}
