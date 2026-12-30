//! GML's .cfg files (BepInEx format). Only "Key = value" lines change on save.
use crate::util::*;
use std::{fs, path::{Path, PathBuf}};

#[derive(Clone, Default)]
pub struct Entry {
    pub section: String, pub key: String, pub value: String, pub kind: String,
    pub default: Option<String>, pub description: String, pub choices: Vec<String>,
    line: usize,
}

pub struct Cfg { pub path: PathBuf, pub entries: Vec<Entry>, lines: Vec<String>, newline: &'static str, final_newline: bool }

impl Cfg {
    pub fn load(path: &Path) -> Res<Cfg> {
        let text = fs::read_to_string(path).ctx(s(path))?;
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let final_newline = text.ends_with('\n');
        let lines: Vec<String> = text.strip_suffix(newline).unwrap_or(&text).split(newline).map(Into::into).collect();
        let (mut entries, mut section, mut next) = (vec![], String::new(), Entry::default());
        for (i, raw) in lines.iter().enumerate() {
            let t = raw.trim().trim_start_matches('\u{feff}');
            if let Some(name) = t.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
                section = name.into();
                next = Entry::default();
            } else if let Some(d) = t.strip_prefix("##") {
                if !section.is_empty() {
                    if !next.description.is_empty() { next.description.push(' '); }
                    next.description.push_str(d.trim());
                }
            } else if let Some(d) = t.strip_prefix('#') {
                let d = d.trim();
                if let Some(v) = d.strip_prefix("Setting type:") { next.kind = v.trim().into(); }
                else if let Some(v) = d.strip_prefix("Default value:") { next.default = Some(v.trim().into()); }
                else if let Some(v) = d.strip_prefix("Acceptable values:") {
                    next.choices = v.split(',').map(str::trim).filter(|x| !x.is_empty()).map(Into::into).collect();
                }
            } else if let Some((k, v)) = t.split_once('=').filter(|(k, _)| !k.is_empty()) {
                let e = std::mem::take(&mut next);
                entries.push(Entry { section: section.clone(), key: k.trim().into(), value: v.trim().into(), line: i, ..e });
            }
        }
        Ok(Cfg { path: path.into(), entries, lines, newline, final_newline })
    }

    pub fn get(&self, section: &str, key: &str) -> Option<usize> {
        self.entries.iter().position(|e| eq(&e.section, section) && eq(&e.key, key))
    }

    pub fn save(&mut self) -> Res<()> {
        for e in &self.entries {
            // leave untouched lines byte-for-byte as the plugin wrote them
            let old = self.lines[e.line].split_once('=').map(|x| x.1.trim());
            if old != Some(e.value.as_str()) { self.lines[e.line] = format!("{} = {}", e.key, e.value); }
        }
        let end = if self.final_newline { self.newline } else { "" };
        fs::write(&self.path, self.lines.join(self.newline) + end).ctx(s(&self.path))
    }
}
