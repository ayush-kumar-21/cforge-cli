//! Reads the header list a compiler writes with `-MMD -MF`.
use std::path::PathBuf;

/// The prerequisites (not the target) of a Makefile-style rule.
pub fn parse(text: &str) -> Vec<PathBuf> {
    let text = text.replace("\\\r\n", " ").replace("\\\n", " ");
    // The target ends at the first ':' followed by whitespace, so a Windows
    // drive letter ("C:/x") inside a name is not mistaken for it.
    let Some(colon) = text.find(": ").or_else(|| text.find(":\n")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = text[colon + 1..].chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&' ') => {
                cur.push(' ');
                chars.next();
            }
            c if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(PathBuf::from(std::mem::take(&mut cur)));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(PathBuf::from(cur));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(items: &[&str]) -> Vec<PathBuf> {
        items.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn parses_simple_rule() {
        assert_eq!(parse("a.o: a.c b.h\n"), p(&["a.c", "b.h"]));
    }

    #[test]
    fn handles_line_continuations() {
        assert_eq!(parse("a.o: a.c \\\n b.h \\\n c.h\n"), p(&["a.c", "b.h", "c.h"]));
    }

    #[test]
    fn handles_escaped_spaces() {
        assert_eq!(parse("a.o: my\\ dir/x.h a.c\n"), p(&["my dir/x.h", "a.c"]));
    }

    #[test]
    fn empty_input_gives_empty() {
        assert!(parse("").is_empty());
    }
}
