//! Small shared helpers: errors, case-insensitive paths, versions.
use std::{cmp::Ordering, path::{Path, PathBuf}};

pub type Res<T> = Result<T, String>;

pub trait Ctx<T> {
    fn ctx(self, what: impl std::fmt::Display) -> Res<T>;
}
impl<T, E: std::fmt::Display> Ctx<T> for Result<T, E> {
    fn ctx(self, what: impl std::fmt::Display) -> Res<T> {
        self.map_err(|e| format!("{what}: {e}"))
    }
}

pub fn s(p: &Path) -> String { p.to_string_lossy().into_owned() }
pub fn file_name(p: &Path) -> String { p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() }
pub fn eq(a: &str, b: &str) -> bool { a.to_lowercase() == b.to_lowercase() }
pub fn same(a: &Path, b: &Path) -> bool { eq(&s(a), &s(b)) }

/// Is `path` strictly below `dir` (case-insensitive, as on NTFS)?
pub fn is_under(path: &Path, dir: &Path) -> bool {
    let sep = std::path::MAIN_SEPARATOR;
    let d = format!("{}{sep}", s(dir).trim_end_matches(sep).to_lowercase());
    s(path).to_lowercase().starts_with(&d)
}

/// `rel` is stored in manager.json with '\' separators. Anything that could leave Win64 is refused.
pub fn safe_join(win64: &Path, rel: &str) -> Option<PathBuf> {
    let mut out = win64.to_path_buf();
    for seg in rel.split(['\\', '/']).filter(|x| !x.is_empty()) {
        if seg == "." || seg == ".." || seg.contains(':') { return None; }
        out.push(seg);
    }
    Some(out)
}

pub fn clean_version(tag: &str) -> String { tag.trim().trim_start_matches(['v', 'V']).to_string() }

/// "1.2.10" > "1.2.9"; a leading "v" and missing parts are ignored, as in GML.
pub fn cmp_version(a: &str, b: &str) -> Ordering {
    fn parts(v: &str) -> [u64; 4] {
        let mut r = [0; 4];
        for (slot, bit) in r.iter_mut().zip(clean_version(v).split(['.', '-', '+', ' '])) {
            let digits: String = bit.chars().take_while(char::is_ascii_digit).collect();
            *slot = digits.parse().unwrap_or(0);
        }
        r
    }
    parts(a).cmp(&parts(b))
}

/// A file-name-safe mod name with a trailing version removed: "MyMod-1.2.0" -> "MyMod".
pub fn safe_name(name: &str) -> String {
    let n: String = name.chars().map(|c| if c < ' ' || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let tail = n.len() - n.chars().rev().take_while(|c| c.is_ascii_digit() || *c == '.').count();
    let version = &n[tail..];
    let dotted = version.trim_start_matches('.');
    let n = if dotted.contains('.') && !dotted.ends_with('.') {
        n[..tail].trim_end_matches(['-', '_', '.', ' ', 'v'])
    } else { &n };
    let n = n.trim().trim_end_matches('.');
    if n.is_empty() { "Mod".into() } else { n.into() }
}
