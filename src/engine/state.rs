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

impl State {
    /// A missing or unreadable state file is an empty state: everything rebuilds.
    pub fn load(path: &Path, root: &Path) -> State {
        let mut entries = BTreeMap::new();
        if let Ok(text) = std::fs::read_to_string(path) {
            for line in text.lines() {
                if let Some((out, hash)) = line.split_once('\t') {
                    entries.insert(out.to_string(), hash.to_string());
                }
            }
        }
        State { root: root.to_path_buf(), entries }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text: String = self.entries.iter().map(|(o, h)| format!("{o}\t{h}\n")).collect();
        std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Fresh only if the output exists, was recorded, and nothing it was
    /// built from (command line, inputs, headers the compiler listed) changed.
    pub fn is_fresh(&self, step: &Step) -> bool {
        let key = step.output.to_string_lossy();
        self.root.join(&step.output).exists()
            && self.entries.get(key.as_ref()).is_some_and(|h| *h == self.fingerprint(step))
    }

    pub fn record(&mut self, step: &Step) {
        let h = self.fingerprint(step);
        self.entries.insert(step.output.to_string_lossy().into_owned(), h);
    }

    pub fn forget(&mut self, step: &Step) {
        self.entries.remove(step.output.to_string_lossy().as_ref());
    }

    // ponytail: hashes file contents every build; switch to mtime+size when projects reach thousands of files
    fn fingerprint(&self, step: &Step) -> String {
        let mut buf: Vec<u8> = Vec::new();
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
}
