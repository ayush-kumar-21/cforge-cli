//! Building a dependency's sources into a cached static library.
use std::path::PathBuf;

/// What a project needs from one built (or found) dependency. Paths are absolute.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Built {
    pub name: String,
    pub include_dirs: Vec<PathBuf>,
    pub archives: Vec<PathBuf>,
    pub libs: Vec<String>,
    pub system_flags: Vec<String>,
}
