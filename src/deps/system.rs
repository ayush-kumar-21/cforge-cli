//! System libraries: found through `.pc` files and the usual folders, without
//! calling any package manager.
use crate::deps::build::Built;
use std::path::PathBuf;

pub struct SearchPaths {
    pub pc_dirs: Vec<PathBuf>,
    pub lib_dirs: Vec<PathBuf>,
    pub include_dirs: Vec<PathBuf>,
}

/// Subfolders of `dir` named `<anything>/<tail>`, such as /usr/lib/x86_64-linux-gnu/pkgconfig.
fn children(dir: &str, tail: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join(tail))
        .filter(|p| p.is_dir())
        .collect();
    v.sort();
    v
}

impl SearchPaths {
    pub fn standard() -> SearchPaths {
        let mut pc_dirs: Vec<PathBuf> =
            std::env::var_os("PKG_CONFIG_PATH").map(|v| std::env::split_paths(&v).collect()).unwrap_or_default();
        for d in [
            "/usr/lib/pkgconfig",
            "/usr/lib64/pkgconfig",
            "/usr/share/pkgconfig",
            "/usr/local/lib/pkgconfig",
            "/usr/local/share/pkgconfig",
            "/opt/homebrew/lib/pkgconfig",
            "/opt/homebrew/share/pkgconfig",
            "/mingw64/lib/pkgconfig",
            "/ucrt64/lib/pkgconfig",
        ] {
            pc_dirs.push(PathBuf::from(d));
        }
        pc_dirs.extend(children("/usr/lib", "pkgconfig"));
        pc_dirs.extend(children("/opt/homebrew/opt", "lib/pkgconfig"));
        let mut lib_dirs: Vec<PathBuf> =
            ["/usr/lib", "/usr/lib64", "/usr/local/lib", "/opt/homebrew/lib"].iter().map(PathBuf::from).collect();
        lib_dirs.extend(children("/usr/lib", ""));
        let include_dirs =
            ["/usr/include", "/usr/local/include", "/opt/homebrew/include"].iter().map(PathBuf::from).collect();
        SearchPaths { pc_dirs, lib_dirs, include_dirs }
    }
}

/// Libraries that come with the C runtime: no file search needed.
const RUNTIME: &[&str] = &["m", "pthread", "dl", "rt", "c"];

struct Pc {
    vars: std::collections::HashMap<String, String>,
    cflags: String,
    libs: String,
    requires: String,
}

/// Replaces `${name}`; an unterminated `${` or a variable that never settles is an error.
fn expand(value: &str, vars: &std::collections::HashMap<String, String>) -> Result<String, String> {
    let mut cur = value.to_string();
    for _ in 0..16 {
        let Some(start) = cur.find("${") else { return Ok(cur) };
        let end = cur[start..].find('}').ok_or("a ${ is never closed")? + start;
        let key = &cur[start + 2..end];
        let val = vars.get(key).cloned().unwrap_or_default();
        cur = format!("{}{}{}", &cur[..start], val, &cur[end + 1..]);
    }
    Err("variables expand into each other without end".into())
}

fn parse_pc(text: &str) -> Result<Pc, String> {
    let mut pc = Pc { vars: Default::default(), cflags: String::new(), libs: String::new(), requires: String::new() };
    let mut keywords: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let (colon, equals) = (line.find(':'), line.find('='));
        match (colon, equals) {
            (Some(c), e) if e.is_none_or(|e| c < e) => {
                keywords.push((line[..c].trim().to_string(), line[c + 1..].trim().to_string()))
            }
            (_, Some(e)) => {
                pc.vars.insert(line[..e].trim().to_string(), line[e + 1..].trim().to_string());
            }
            _ => {}
        }
    }
    for (k, v) in keywords {
        let v = expand(&v, &pc.vars)?;
        match k.as_str() {
            "Cflags" => pc.cflags = v,
            "Libs" => pc.libs = v,
            "Requires" => pc.requires = v,
            _ => {}
        }
    }
    Ok(pc)
}

/// Words of a flag list; `-I dir` written as two words becomes one.
fn words(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut it = s.split_whitespace().peekable();
    while let Some(w) = it.next() {
        if matches!(w, "-I" | "-L" | "-l") {
            if let Some(next) = it.next() {
                out.push(format!("{w}{next}"));
            }
        } else {
            out.push(w.to_string());
        }
    }
    out
}

fn push_unique<T: PartialEq>(v: &mut Vec<T>, x: T) {
    if !v.contains(&x) {
        v.push(x);
    }
}

fn load_pc(name: &str, depth: usize, search: &SearchPaths, out: &mut Built) -> Result<bool, String> {
    let Some(file) = search.pc_dirs.iter().map(|d| d.join(format!("{name}.pc"))).find(|p| p.is_file()) else {
        return Ok(false);
    };
    let text =
        std::fs::read_to_string(&file).map_err(|e| format!("system library {name:?}: {}: {e}", file.display()))?;
    let pc = parse_pc(&text).map_err(|e| format!("system library {name:?}: {}: {e}", file.display()))?;
    for w in words(&pc.cflags) {
        if let Some(dir) = w.strip_prefix("-I") {
            if std::path::Path::new(dir).is_absolute() && dir != "/usr/include" {
                push_unique(&mut out.include_dirs, PathBuf::from(dir));
            }
        } else if let Some(def) = w.strip_prefix("-D") {
            let name = def.split('=').next().unwrap_or("");
            // a library may not switch off the project's hardening or assertions
            let weakens = ["_FORTIFY_SOURCE", "NDEBUG", "_GLIBCXX_", "_LIBCPP_", "_CRT_SECURE_NO_WARNINGS"]
                .iter()
                .any(|p| name.starts_with(p));
            let ok = def.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && def
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '=' | '.' | ':' | '/' | '+' | '-'));
            if ok && !weakens {
                push_unique(&mut out.system_flags, w.clone());
            }
        }
    }
    for w in words(&pc.libs) {
        if let Some(dir) = w.strip_prefix("-L") {
            if std::path::Path::new(dir).is_absolute() {
                push_unique(&mut out.lib_dirs, PathBuf::from(dir));
            }
        } else if let Some(lib) = w.strip_prefix("-l") {
            let plain = lib.starts_with(|c: char| c.is_ascii_alphanumeric())
                && lib.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+'));
            if plain {
                push_unique(&mut out.libs, lib.to_string());
            }
        }
    }
    if depth == 0 {
        let reqs = pc.requires.split(|c: char| c == ',' || c.is_whitespace()).filter(|r| {
            !r.is_empty()
                && !matches!(*r, ">=" | "<=" | "=" | "<" | ">" | "!=")
                && !r.starts_with(|c: char| c.is_ascii_digit())
        });
        for r in reqs {
            if !crate::manifest::valid_name(r) || !load_pc(r, 1, search, out)? {
                return Err(format!("system library {name:?} requires {r:?}, which was not found"));
            }
        }
    }
    Ok(true)
}

/// Finds a system library: its `.pc` file, else its files in the usual
/// folders, else the C runtime's own libraries.
pub fn find(name: &str, search: &SearchPaths) -> Result<Built, String> {
    if !crate::manifest::valid_name(name) {
        return Err(format!("system library name {name:?} may only contain letters, digits, '_', '-' and '.'"));
    }
    let mut out = Built { name: name.to_string(), ..Built::default() };
    if load_pc(name, 0, search, &mut out)? {
        return Ok(out);
    }
    let file_exists =
        |dir: &PathBuf| ["a", "so", "dylib", "dll.a"].iter().any(|ext| dir.join(format!("lib{name}.{ext}")).is_file());
    if let Some(dir) = search.lib_dirs.iter().find(|d| file_exists(d)) {
        out.libs.push(name.to_string());
        if dir != &PathBuf::from("/usr/lib") {
            out.lib_dirs.push(dir.clone());
        }
        for inc in &search.include_dirs {
            if inc.join(format!("{name}.h")).exists() || inc.join(name).is_dir() {
                out.include_dirs.push(inc.clone());
            }
        }
        return Ok(out);
    }
    if RUNTIME.contains(&name) {
        out.libs.push(name.to_string());
        return Ok(out);
    }
    Err(format!(
        "system library {name:?} was not found: there is no {name}.pc file and no lib{name} in the usual folders. Install it first, for example `apt install lib{name}-dev` (Debian/Ubuntu), `brew install {name}` (macOS) or `pacman -S mingw-w64-x86_64-{name}` (MSYS2); cforge never installs libraries itself"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(label: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cforge_system_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn search(pc: &[&PathBuf], lib: &[&PathBuf], inc: &[&PathBuf]) -> SearchPaths {
        SearchPaths {
            pc_dirs: pc.iter().map(|p| (*p).clone()).collect(),
            lib_dirs: lib.iter().map(|p| (*p).clone()).collect(),
            include_dirs: inc.iter().map(|p| (*p).clone()).collect(),
        }
    }

    fn pc(dir: &std::path::Path, name: &str, body: &str) {
        std::fs::write(dir.join(format!("{name}.pc")), body).unwrap();
    }

    #[cfg(unix)] // pkg-config paths are unix paths
    #[test]
    fn reads_cflags_and_libs_and_substitutes_variables() {
        let d = temp("pc");
        pc(&d, "foo", "prefix=/opt/foo\nincludedir=${prefix}/include\nlibdir=${prefix}/lib\n\nName: foo\nVersion: 1\nCflags: -I${includedir}/foo -DFOO_ON -DFOO_LEVEL=2 -DEVIL=$(id) -D1BAD -D -pthread -fno-evil\nLibs: -L${libdir} -lfoo -lbar -Wl,-rpath,/x\n");
        let b = find("foo", &search(&[&d], &[], &[])).unwrap();
        assert_eq!(b.include_dirs, vec![PathBuf::from("/opt/foo/include/foo")]);
        assert_eq!(b.lib_dirs, vec![PathBuf::from("/opt/foo/lib")]);
        assert_eq!(b.libs, ["foo", "bar"]);
        assert_eq!(b.system_flags, ["-DFOO_ON", "-DFOO_LEVEL=2"], "only -D flags pass through, nothing else");
        assert!(b.archives.is_empty());
    }

    #[cfg(unix)] // pkg-config paths are unix paths
    #[test]
    fn a_pc_file_cannot_smuggle_linker_input_relative_folders_or_hardening_macros() {
        let d = temp("hostile");
        pc(
            &d,
            "foo",
            "Name: foo\nCflags: -Irel/inc -I/abs/inc -D_FORTIFY_SOURCE=0 -DNDEBUG -D_GLIBCXX_ASSERTIONS -D_LIBCPP_HARDENING_MODE=0 -DOK_FLAG\nLibs: -L. -L../x -L/abs/lib -l:evil.a -l/etc/x -lfoo,bar -l+ -lstdc++ -lgtk-3 -lfoo.2\n",
        );
        let b = find("foo", &search(&[&d], &[], &[])).unwrap();
        assert_eq!(b.include_dirs, vec![PathBuf::from("/abs/inc")]);
        assert_eq!(b.lib_dirs, vec![PathBuf::from("/abs/lib")]);
        assert_eq!(b.system_flags, ["-DOK_FLAG"]);
        assert_eq!(b.libs, ["stdc++", "gtk-3", "foo.2"]);
    }

    #[cfg(unix)] // pkg-config paths are unix paths
    #[test]
    fn the_standard_include_folder_is_not_added() {
        let d = temp("stdinc");
        pc(&d, "foo", "Name: foo\nCflags: -I/usr/include -I/opt/x/include\nLibs: -lfoo\n");
        let b = find("foo", &search(&[&d], &[], &[])).unwrap();
        assert_eq!(b.include_dirs, vec![PathBuf::from("/opt/x/include")]);
    }

    #[cfg(unix)] // pkg-config paths are unix paths
    #[test]
    fn follows_requires_one_level_and_ignores_version_constraints() {
        let d = temp("req");
        pc(&d, "top", "Name: top\nRequires: base >= 1.2, other\nLibs: -ltop\n");
        pc(&d, "base", "Name: base\nLibs: -lbase\nCflags: -I/opt/base/include\n");
        pc(&d, "other", "Name: other\nRequires: deep\nLibs: -lother\n");
        pc(&d, "deep", "Name: deep\nLibs: -ldeep\n");
        let b = find("top", &search(&[&d], &[], &[])).unwrap();
        assert_eq!(b.libs, ["top", "base", "other"], "two levels are not followed");
        assert_eq!(b.include_dirs, vec![PathBuf::from("/opt/base/include")]);
    }

    #[test]
    fn falls_back_to_a_library_file_search() {
        let lib = temp("libs");
        let inc = temp("incs");
        std::fs::write(lib.join("libzzz.a"), "").unwrap();
        std::fs::write(inc.join("zzz.h"), "").unwrap();
        let b = find("zzz", &search(&[], &[&lib], &[&inc])).unwrap();
        assert_eq!(b.libs, ["zzz"]);
        assert_eq!(b.lib_dirs, vec![lib]);
        assert_eq!(b.include_dirs, vec![inc]);
    }

    #[test]
    fn a_library_that_ships_with_the_c_runtime_needs_no_search() {
        for n in ["m", "pthread", "dl"] {
            let b = find(n, &search(&[], &[], &[])).unwrap();
            assert_eq!(b.libs, [n]);
        }
    }

    #[test]
    fn a_missing_library_suggests_install_commands_without_running_them() {
        let e = find("nosuchlib", &search(&[], &[], &[])).unwrap_err();
        assert!(
            e.contains("nosuchlib")
                && e.contains("apt install libnosuchlib-dev")
                && e.contains("brew install nosuchlib"),
            "{e}"
        );
    }

    #[test]
    fn a_pc_file_with_an_unterminated_or_self_referencing_variable_is_an_error_not_a_hang() {
        let d = temp("loop");
        pc(&d, "open", "Name: open\nLibs: -L${libdir -lopen\n");
        pc(&d, "selfref", "a=${a}\nName: selfref\nLibs: -L${a} -lselfref\n");
        for n in ["open", "selfref"] {
            let e = find(n, &search(&[&d], &[], &[])).unwrap_err();
            assert!(e.contains(n), "{e}");
        }
    }

    #[test]
    fn names_with_path_characters_are_refused() {
        for n in ["../x", "a/b", "a\\b", "", "-x"] {
            assert!(find(n, &search(&[], &[], &[])).is_err(), "{n:?}");
        }
    }
}
