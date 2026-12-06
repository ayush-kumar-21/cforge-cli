use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Profile {
    Debug,
    Release,
    RelWithDebInfo,
}

impl Profile {
    pub fn parse(s: &str) -> Option<Profile> {
        match s {
            "debug" => Some(Profile::Debug),
            "release" => Some(Profile::Release),
            "relwithdebinfo" => Some(Profile::RelWithDebInfo),
            _ => None,
        }
    }

    /// Folder under the build directory that holds this mode's output.
    pub fn dir_name(&self) -> &'static str {
        match self {
            Profile::Debug => "debug",
            Profile::Release => "release",
            Profile::RelWithDebInfo => "relwithdebinfo",
        }
    }
}

#[derive(Clone, Default, Debug)]
pub struct Flags {
    pub help: bool,
    pub version: bool,
    pub verbose: u8,
    pub quiet: bool,
    pub profile: Option<Profile>,
    pub jobs: Option<u32>,
    /// `--std <value>`: language standard for this run (or for `new`/`init`).
    pub std: Option<String>,
    pub no_color: bool,
    pub dry_run: bool,
    /// `--locked`: fail if cforge.lock is out of date; never write it.
    pub locked: bool,
    /// `--frozen`: like `--locked`, and never use the network.
    pub frozen: bool,
    /// `--target <triple>`: build for another system with the managed zig
    /// (`x86_64-linux-gnu`, `aarch64-macos`, `x86_64-windows-gnu`, ...).
    pub target: Option<String>,
}

/// A target is a zig triple: plain words joined by `-`, `_` and `.`, so it can
/// never be an option, a path or a second argument.
pub fn valid_target(t: &str) -> bool {
    !t.is_empty()
        && t.len() <= 64
        && t.starts_with(|c: char| c.is_ascii_alphanumeric())
        && t.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

impl Flags {
    /// The build mode in effect: debug unless asked otherwise.
    pub fn mode(&self) -> Profile {
        self.profile.unwrap_or(Profile::Debug)
    }
}

/// Pulls every recognized global flag out of `args` regardless of where it
/// appears, returning the flags plus whatever tokens remain (the command
/// word and its own arguments), in their original relative order.
pub fn extract(args: &[String]) -> (Flags, Vec<String>) {
    let mut f = Flags::default();
    let mut rest = Vec::new();
    let mut release = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => f.help = true,
            "-V" | "--version" => f.version = true,
            "-v" | "--verbose" => f.verbose = f.verbose.saturating_add(1),
            "-vv" => f.verbose = f.verbose.saturating_add(2),
            "-q" | "--quiet" => f.quiet = true,
            "--release" => release = true,
            "--no-color" => f.no_color = true,
            "--dry-run" => f.dry_run = true,
            "--locked" => f.locked = true,
            "--frozen" => f.frozen = true,
            "--profile" => {
                i += 1;
                let val = args.get(i).map(|s| s.as_str()).unwrap_or("");
                f.profile = Some(Profile::parse(val).unwrap_or_else(|| {
                    crate::usage_error(&format!(
                        "invalid --profile value '{val}' (expected debug|release|relwithdebinfo)"
                    ))
                }));
            }
            "--std" => {
                i += 1;
                match args.get(i) {
                    Some(v) if !v.starts_with('-') => f.std = Some(v.clone()),
                    _ => crate::usage_error("--std needs a value, e.g. --std c++20"),
                }
            }
            "--target" => {
                i += 1;
                match args.get(i) {
                    Some(v) if valid_target(v) => f.target = Some(v.clone()),
                    _ => crate::usage_error(
                        "--target needs a triple such as x86_64-linux-gnu, aarch64-macos or x86_64-windows-gnu",
                    ),
                }
            }
            "--jobs" => {
                i += 1;
                let val = args.get(i).map(|s| s.as_str()).unwrap_or("");
                f.jobs = Some(val.parse().unwrap_or_else(|_| {
                    crate::usage_error(&format!("invalid --jobs value '{val}' (expected a positive integer)"))
                }));
            }
            other => rest.push(other.to_string()),
        }
        i += 1;
    }
    if release {
        if f.profile.is_some_and(|p| p != Profile::Release) {
            crate::usage_error("--release conflicts with --profile; pass only one");
        }
        f.profile = Some(Profile::Release);
    }
    (f, rest)
}

static FLAGS: OnceLock<Flags> = OnceLock::new();

pub fn init(f: Flags) {
    FLAGS.set(f).ok();
}

pub fn get() -> Flags {
    FLAGS.get().cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(strs: &[&str]) -> Vec<String> {
        strs.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn flags_parse_regardless_of_position() {
        let (f1, rest1) = extract(&s(&["-v", "--jobs", "4", "build", "foo"]));
        let (f2, rest2) = extract(&s(&["build", "foo", "-v", "--jobs", "4"]));
        assert_eq!(f1.verbose, f2.verbose);
        assert_eq!(f1.jobs, f2.jobs);
        assert_eq!(rest1, s(&["build", "foo"]));
        assert_eq!(rest2, s(&["build", "foo"]));
    }

    #[test]
    fn vv_counts_as_two() {
        let (f, _) = extract(&s(&["-vv", "build"]));
        assert_eq!(f.verbose, 2);
        let (f, _) = extract(&s(&["-v", "-v", "build"]));
        assert_eq!(f.verbose, 2);
    }

    #[test]
    fn profile_parses_known_values() {
        let (f, _) = extract(&s(&["--profile", "release", "build"]));
        assert_eq!(f.profile, Some(Profile::Release));
    }

    #[test]
    fn mode_is_debug_unless_asked_for_release() {
        let (f, _) = extract(&s(&["build"]));
        assert_eq!(f.mode(), Profile::Debug);
        let (f, _) = extract(&s(&["build", "--release"]));
        assert_eq!(f.mode(), Profile::Release);
        let (f, _) = extract(&s(&["--release", "--profile", "release", "build"]));
        assert_eq!(f.mode(), Profile::Release);
        assert_eq!(Profile::RelWithDebInfo.dir_name(), "relwithdebinfo");
    }

    #[test]
    fn std_flag_parses_anywhere_and_is_removed_from_args() {
        let (f, rest) = extract(&s(&["--std", "c++20", "build", "foo"]));
        assert_eq!(f.std.as_deref(), Some("c++20"));
        assert_eq!(rest, s(&["build", "foo"]));
        let (f, rest) = extract(&s(&["new", "app", "--std", "c11"]));
        assert_eq!(f.std.as_deref(), Some("c11"));
        assert_eq!(rest, s(&["new", "app"]));
        assert_eq!(extract(&s(&["build"])).0.std, None);
    }

    #[test]
    fn target_parses_anywhere_and_only_accepts_plain_triples() {
        let (f, rest) = extract(&s(&["build", "--target", "aarch64-macos"]));
        assert_eq!(f.target.as_deref(), Some("aarch64-macos"));
        assert_eq!(rest, s(&["build"]));
        assert!(valid_target("x86_64-windows-gnu") && valid_target("x86_64-linux-gnu.2.28"));
        for bad in ["", "-x", "a b", "a/b", "../x", "a;b", "a\"b\"", &"a".repeat(65)] {
            assert!(!valid_target(bad), "{bad}");
        }
    }

    #[test]
    fn get_defaults_when_uninitialized() {
        // flags::init() is never called in this test binary's unit-test
        // pass, so get() must not panic.
        let f = get();
        assert!(!f.quiet);
    }
}
