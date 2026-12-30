//! Reads a plugin's exported GML_PluginMetadata straight from the DLL file: no LoadLibrary,
//! nothing in the DLL runs.
use crate::util::*;
use std::{fs, path::{Path, PathBuf}};

#[derive(Clone, Default)]
pub struct Dependency { pub guid: String, pub min_version: String, pub soft: bool }

#[derive(Clone, Default)]
pub struct Plugin {
    pub path: PathBuf,
    pub dir: PathBuf,
    pub guid: String,
    pub name: String,
    pub version: String,
    pub api_version: u32,
    pub is_plugin: bool,
    pub is_patcher: bool,
    pub disabled: bool,
    pub content_only: bool,
    pub deps: Vec<Dependency>,
    pub incompatible: Vec<String>,
}

const GUID: usize = 128;
const NAME: usize = 128;
const VER: usize = 32;
const DEPS: usize = 16;
const INCOMPAT: usize = 8;
const DEP_SIZE: usize = GUID + VER + 4;

struct Pe<'a> { b: &'a [u8], sections: Vec<(u32, u32, u32)> }

impl Pe<'_> {
    fn u16(&self, o: usize) -> Option<u16> { Some(u16::from_le_bytes(self.b.get(o..o.checked_add(2)?)?.try_into().ok()?)) }
    fn u32(&self, o: usize) -> Option<u32> { Some(u32::from_le_bytes(self.b.get(o..o.checked_add(4)?)?.try_into().ok()?)) }
    fn off(&self, rva: u32) -> Option<usize> {
        self.sections.iter()
            .find(|(va, size, _)| rva >= *va && ((rva - va) < *size))
            .map(|(va, _, raw)| *raw as usize + (rva - va) as usize)
    }
    fn cstr(&self, o: usize, max: usize) -> String {
        let tail = self.b.get(o..).unwrap_or_default();
        let tail = &tail[..tail.len().min(max)];
        String::from_utf8_lossy(tail.split(|c| *c == 0).next().unwrap_or_default()).into_owned()
    }
}

/// None for anything that isn't an x64 GML plugin or patcher.
pub fn parse(b: &[u8], path: &Path) -> Option<Plugin> {
    let mut pe = Pe { b, sections: vec![] };
    if b.len() < 0x100 || pe.u16(0)? != 0x5A4D { return None; }
    let head = pe.u32(0x3C)? as usize;
    if pe.u32(head)? != 0x4550 || pe.u16(head + 4)? != 0x8664 { return None; }
    let (count, opt_size) = (pe.u16(head + 6)? as usize, pe.u16(head + 20)? as usize);
    let opt = head + 24;
    if pe.u16(opt)? != 0x20B { return None; }
    let exports = pe.u32(opt + 112)?;
    if exports == 0 || pe.u32(opt + 116)? == 0 { return None; }
    for i in 0..count {
        let h = opt + opt_size + i * 40 + 8;
        let (vsize, va, raw_size, raw) = (pe.u32(h)?, pe.u32(h + 4)?, pe.u32(h + 8)?, pe.u32(h + 12)?);
        pe.sections.push((va, vsize.max(raw_size), raw));
    }
    let e = pe.off(exports)?;
    let names = pe.u32(e + 24)?.min(100_000) as usize;
    let (funcs, name_table, ords) = (pe.u32(e + 28)?, pe.u32(e + 32)?, pe.u32(e + 36)?);
    let mut p = Plugin { path: path.into(), dir: path.parent()?.into(), ..Default::default() };
    let mut meta = None;
    for i in 0..names {
        let rva = pe.u32(pe.off(name_table)? + i * 4)?;
        match pe.off(rva).map(|o| pe.cstr(o, 64)).as_deref() {
            Some("GML_Awake") => p.is_plugin = true,
            Some("GML_Patch") => p.is_patcher = true,
            Some("GML_PluginMetadata") => {
                let ord = pe.u16(pe.off(ords)? + i * 2)? as usize;
                meta = pe.off(pe.u32(pe.off(funcs)? + ord * 4)?);
            }
            _ => {}
        }
    }
    let Some(m) = meta else {
        if !p.is_plugin && !p.is_patcher { return None; }
        p.guid = path.file_stem()?.to_string_lossy().into_owned();
        p.name = p.guid.clone();
        p.version = "0.0.0".into();
        return Some(p);
    };
    let size = pe.u32(m)? as usize;
    p.api_version = pe.u32(m + 4)?;
    let base = m + 8;
    p.guid = pe.cstr(base, GUID);
    p.name = pe.cstr(base + GUID, NAME);
    p.version = pe.cstr(base + GUID + NAME, VER);
    let deps = base + GUID + NAME + VER;
    if size >= deps - m + DEPS * DEP_SIZE {
        for d in (0..DEPS).map(|d| deps + d * DEP_SIZE) {
            let guid = pe.cstr(d, GUID);
            if guid.is_empty() { continue; }
            p.deps.push(Dependency { guid, min_version: pe.cstr(d + GUID, VER), soft: pe.u32(d + GUID + VER)? & 1 != 0 });
        }
    }
    let inc = deps + DEPS * DEP_SIZE;
    if size >= inc - m + INCOMPAT * GUID {
        p.incompatible = (0..INCOMPAT).map(|k| pe.cstr(inc + k * GUID, GUID)).filter(|g| !g.is_empty()).collect();
    }
    if p.name.is_empty() { p.name = p.guid.clone(); }
    if p.version.is_empty() { p.version = "0.0.0".into(); }
    Some(p)
}

pub fn read(dll: &Path) -> Option<Plugin> { parse(&fs::read(dll).ok()?, dll) }

fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    v.sort_by_key(|p| s(p).to_lowercase());
    v
}

fn walk(dir: &Path, disabled: bool, out: &mut Vec<Plugin>) {
    let disabled = disabled || dir.join("disabled.txt").is_file();
    let (dirs, files): (Vec<_>, Vec<_>) = entries(dir).into_iter().partition(|p| p.is_dir());
    for f in files.iter().filter(|f| f.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll"))) {
        if let Some(mut p) = read(f) {
            p.disabled = disabled;
            out.push(p);
        }
    }
    for d in dirs { walk(&d, disabled, out); }
}

fn has_content(dir: &Path) -> bool {
    entries(dir).iter().any(|p| {
        if p.is_dir() { has_content(p) }
        else { p.extension().is_some_and(|x| x.eq_ignore_ascii_case("uplugin") || x.eq_ignore_ascii_case("utoc")) }
    })
}

/// Every plugin, patcher and content folder, enabled or not.
pub fn scan(win64: &Path) -> Vec<Plugin> {
    let mut out = vec![];
    let plugins = win64.join("GML").join("plugins");
    walk(&plugins, false, &mut out);
    for dir in entries(&plugins).into_iter().filter(|p| p.is_dir()) {
        if out.iter().any(|p| is_under(&p.path, &dir)) || !has_content(&dir) { continue; }
        let n = file_name(&dir);
        out.push(Plugin {
            guid: format!("content:{n}"), name: n, content_only: true, is_plugin: true,
            disabled: dir.join("disabled.txt").is_file(), path: dir.clone(), dir, ..Default::default()
        });
    }
    walk(&win64.join("GML").join("patchers"), false, &mut out);
    out
}
