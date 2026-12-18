//! Fills in the header templates libraries ship for their own build systems
//! (`config.h.cmake`, `config.h.in`), from values written in the index recipe.
//!
//! Understood: `#cmakedefine NAME [rest]`, `#cmakedefine01 NAME`, an autoconf
//! `#undef NAME` line, and `@NAME@` anywhere. A name is "on" when the recipe gives it
//! a value other than 0, OFF, NO, FALSE or empty, as CMake reads it.

use std::collections::HashMap;

fn on(v: Option<&String>) -> bool {
    v.is_some_and(|v| !(v.is_empty() || ["0", "OFF", "NO", "FALSE", "N"].iter().any(|f| v.eq_ignore_ascii_case(f))))
}

/// `@NAME@` -> its value, or nothing when the recipe has none (as CMake does).
fn substitute(line: &str, vars: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(i) = rest.find('@') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('@') {
            Some(j) if j > 0 && after[..j].chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => {
                out.push_str(vars.get(&after[..j]).map_or("", String::as_str));
                rest = &after[j + 1..];
            }
            _ => {
                out.push('@');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn render(template: &str, vars: &HashMap<String, String>) -> String {
    let mut out = String::new();
    for line in template.split_inclusive('\n') {
        let body = line.strip_suffix('\n').map_or(line, |b| b.strip_suffix('\r').unwrap_or(b));
        let eol = &line[body.len()..];
        let t = body.trim_start();
        let (word, tail) = t.split_once(char::is_whitespace).unwrap_or((t, ""));
        let tail = tail.trim_start();
        let (name, rest) = tail.split_once(char::is_whitespace).unwrap_or((tail, ""));
        let text = match word {
            "#cmakedefine01" => format!("#define {name} {}", u8::from(on(vars.get(name)))),
            "#cmakedefine" if on(vars.get(name)) => {
                let rest = substitute(rest.trim(), vars);
                if rest.is_empty() {
                    format!("#define {name}")
                } else {
                    format!("#define {name} {rest}")
                }
            }
            "#cmakedefine" => format!("/* #undef {name} */"),
            "#undef" if rest.is_empty() && vars.contains_key(name) => format!("#define {name} {}", vars[name]),
            _ => substitute(body, vars),
        };
        out.push_str(&text);
        out.push_str(eol);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(v: &[(&str, &str)]) -> HashMap<String, String> {
        v.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn cmakedefine_follows_the_recipe_values() {
        let t = "#cmakedefine A 1\n#cmakedefine B 1\n#cmakedefine C\n#cmakedefine D\n#cmakedefine E 1\n";
        let out = render(t, &vars(&[("A", "1"), ("B", "0"), ("C", "ON"), ("E", "OFF")]));
        assert_eq!(out, "#define A 1\n/* #undef B */\n#define C\n/* #undef D */\n/* #undef E */\n");
    }

    #[test]
    fn cmakedefine01_and_at_vars_and_autoconf_undef() {
        let t = "#cmakedefine01 X\n#cmakedefine01 Y\n#cmakedefine DIR \"@DIR@\"\n#undef HAVE_Z\n#undef HAVE_W\nv @V@ @none@ a@b\r\n";
        let out = render(t, &vars(&[("X", "1"), ("DIR", "/t"), ("HAVE_Z", "1"), ("V", "3")]));
        assert_eq!(out, "#define X 1\n#define Y 0\n#define DIR \"/t\"\n#define HAVE_Z 1\n#undef HAVE_W\nv 3  a@b\r\n");
    }
}
