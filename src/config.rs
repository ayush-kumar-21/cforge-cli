//! `.cforge.toml` configuration — allows flexible source directory layouts.
//! Every language defaults to `src/` — a project is exactly one language
//! (see project.rs's `lang_capability`), so there's no longer a reason to
//! name the directory after the language the way `C/`/`CPP/`/`Obj_C/`/
//! `Obj_CPP/` used to. Each is independently overridable per-project.
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

const CONFIG_FILE: &str = ".cforge.toml";

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Config {
    #[serde(default = "default_paths")]
    pub paths: Paths,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Paths {
    #[serde(default = "default_c_src")]
    pub c_src: String,
    #[serde(default = "default_cpp_src")]
    pub cpp_src: String,
    #[serde(default = "default_obj_c_src")]
    pub obj_c_src: String,
    #[serde(default = "default_obj_cpp_src")]
    pub obj_cpp_src: String,
    #[serde(default = "default_headers")]
    pub headers: String,
    #[serde(default = "default_tests")]
    pub tests: String,
    #[serde(default = "default_build")]
    pub build: String,
}

fn default_c_src() -> String {
    "src".to_string()
}
fn default_cpp_src() -> String {
    "src".to_string()
}
fn default_obj_c_src() -> String {
    "src".to_string()
}
fn default_obj_cpp_src() -> String {
    "src".to_string()
}
fn default_headers() -> String {
    "include".to_string()
}
fn default_tests() -> String {
    "tests".to_string()
}
fn default_build() -> String {
    "build".to_string()
}

fn default_paths() -> Paths {
    Paths {
        c_src: default_c_src(),
        cpp_src: default_cpp_src(),
        obj_c_src: default_obj_c_src(),
        obj_cpp_src: default_obj_cpp_src(),
        headers: default_headers(),
        tests: default_tests(),
        build: default_build(),
    }
}

impl Config {
    /// Load .cforge.toml from the current directory, otherwise defaults.
    pub fn load() -> Config {
        Config::load_from(Path::new("."))
    }

    /// Load the .cforge.toml belonging to `dir`. Callers that already work
    /// against an explicit project root (`build::resolve_target_in`) must
    /// use this rather than `load()`: reading the config from the process
    /// working directory while resolving paths under a different root is
    /// how a function documented as cwd-independent quietly stops being
    /// cwd-independent.
    pub fn load_from(dir: &Path) -> Config {
        let path = dir.join(CONFIG_FILE);
        if !path.exists() {
            return Config::default();
        }
        match fs::read_to_string(&path) {
            Ok(content) => match toml::from_str(&content) {
                Ok(cfg) => cfg,
                Err(e) => {
                    eprintln!("Warning: failed to parse {}: {}", path.display(), e);
                    Config::default()
                }
            },
            Err(e) => {
                eprintln!("Warning: failed to read {}: {}", path.display(), e);
                Config::default()
            }
        }
    }

    /// Write .cforge.toml with current settings.
    pub fn save(&self) {
        let content = toml::to_string_pretty(self).unwrap_or_default();
        crate::platform::write_file(Path::new(CONFIG_FILE), &(content + "\n"));
    }

    /// The configured build directory. `paths.build` was settable via
    /// `cforge config set build <dir>` and honored by `init`/`clean`, but
    /// every command that actually *uses* the directory hardcoded
    /// "build" — so setting it produced a project whose artifacts landed
    /// somewhere `clean` then wiped and `package` couldn't find.
    pub fn build_dir(&self) -> &str {
        &self.paths.build
    }

    /// Where `mode`'s CMake cache and build output live.
    pub fn mode_dir(&self, mode: crate::flags::Profile) -> std::path::PathBuf {
        Path::new(self.build_dir()).join(mode.dir_name())
    }

    /// Get the source directory for a language.
    pub fn src_dir(&self, lang: &str) -> &str {
        match lang {
            "c" => &self.paths.c_src,
            "cpp" => &self.paths.cpp_src,
            "obj_c" => &self.paths.obj_c_src,
            "obj_cpp" => &self.paths.obj_cpp_src,
            _ => "src",
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Config { paths: default_paths() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flags::Profile;

    #[test]
    fn default_config_has_standard_paths() {
        let cfg = Config::default();
        assert_eq!(cfg.paths.tests, "tests");
        assert_eq!(cfg.src_dir("c"), "src");
        assert_eq!(cfg.src_dir("cpp"), "src");
        assert_eq!(cfg.src_dir("obj_c"), "src");
        assert_eq!(cfg.src_dir("obj_cpp"), "src");
    }

    #[test]
    fn build_dir_follows_config() {
        let mut cfg = Config::default();
        assert_eq!(cfg.build_dir(), "build");
        cfg.paths.build = "out".to_string();
        assert_eq!(cfg.build_dir(), "out");
    }

    #[test]
    fn each_mode_gets_its_own_folder() {
        let cfg = Config::default();
        assert_eq!(cfg.mode_dir(Profile::Release), Path::new("build").join("release"));
        assert_eq!(cfg.mode_dir(Profile::Debug), Path::new("build").join("debug"));
    }

    #[test]
    fn custom_paths_can_be_set() {
        let mut cfg = Config::default();
        cfg.paths.c_src = "source".to_string();
        cfg.paths.cpp_src = "code".to_string();
        assert_eq!(cfg.src_dir("c"), "source");
        assert_eq!(cfg.src_dir("cpp"), "code");
    }
}
