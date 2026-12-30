//! Installs the loader and mods into Binaries\Win64 and records what was written in
//! GML\manager.json (same format as the C# manager).
use crate::{plugin::{self, Plugin}, util::*};
use serde_json::{json, Value};
use std::{collections::{BTreeMap, HashSet}, fs, io::{self, Read, Seek}, path::{Path, PathBuf}};

#[derive(Clone, Default)]
pub struct Entry { pub version: String, pub repo: Option<String>, pub name: String, pub installed: String, pub files: Vec<String> }

#[derive(Default)]
pub struct Manifest { pub loader: Option<Entry>, pub mods: BTreeMap<String, Entry> }

pub fn text(v: &Value, k: &str) -> String { v[k].as_str().unwrap_or_default().into() }
fn now() -> String { chrono::Local::now().to_rfc3339() }

impl Entry {
    pub fn new(version: &str, repo: Option<&str>, name: &str, files: Vec<String>) -> Self {
        Entry { version: version.into(), repo: repo.map(Into::into), name: name.into(), installed: now(), files }
    }
    fn from(v: &Value) -> Option<Self> {
        v.is_object().then(|| Entry {
            version: text(v, "version"), repo: v["repo"].as_str().map(Into::into), name: text(v, "name"), installed: text(v, "installed"),
            files: v["files"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(Into::into)).collect(),
        })
    }
    fn json(&self) -> Value { json!({ "version": self.version, "repo": self.repo, "name": self.name, "installed": self.installed, "files": self.files }) }
}

impl Manifest {
    fn path(win64: &Path) -> PathBuf { win64.join("GML").join("manager.json") }
    pub fn load(win64: &Path) -> Self {
        let v: Value = fs::read_to_string(Self::path(win64)).ok()
            .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default();
        Manifest {
            loader: Entry::from(&v["loader"]),
            mods: v["mods"].as_object().into_iter().flatten().filter_map(|(k, e)| Some((k.clone(), Entry::from(e)?))).collect(),
        }
    }
    pub fn save(&self, win64: &Path) -> Res<()> {
        let mods: serde_json::Map<_, _> = self.mods.iter().map(|(k, e)| (k.clone(), e.json())).collect();
        let v = json!({ "loader": self.loader.as_ref().map(Entry::json), "mods": mods });
        fs::create_dir_all(win64.join("GML")).ctx("GML folder")?;
        fs::write(Self::path(win64), serde_json::to_string_pretty(&v).ctx("manager.json")?).ctx("manager.json")
    }
    /// GUIDs are matched without regard to case.
    pub fn get(&self, guid: &str) -> Option<&Entry> { self.mods.iter().find(|(k, _)| eq(k, guid)).map(|(_, e)| e) }
    pub fn set(&mut self, guid: &str, e: Entry) { self.mods.retain(|k, _| !eq(k, guid)); self.mods.insert(guid.into(), e); }
}

#[derive(Default)]
pub struct Installed { pub files: Vec<String>, pub plugins: Vec<Plugin>, pub has_loader: bool }

fn starts(rel: &str, prefix: &str) -> bool { rel.to_lowercase().starts_with(&prefix.to_lowercase()) }

fn write_replacing(to: &Path, from: &mut impl Read) -> Res<()> {
    fs::create_dir_all(to.parent().ok_or("no parent folder")?).ctx(s(to))?;
    let tmp = PathBuf::from(format!("{}.gmlnew", s(to)));
    let mut out = fs::File::create(&tmp).ctx(s(&tmp))?;
    io::copy(from, &mut out).ctx(s(&tmp))?;
    drop(out);
    fs::rename(&tmp, to).ctx(s(to))
}

/// A zip laid out like Win64, optionally inside one wrapping folder, or plain plugin files.
pub fn zip<R: Read + Seek>(win64: &Path, src: R, display: &str) -> Res<Installed> {
    let mut a = zip::ZipArchive::new(src).ctx("Not a readable zip")?;
    let mut names = vec![];
    for i in 0..a.len() {
        let f = a.by_index_raw(i).ctx("zip")?;
        let n = f.name().replace('\\', "/").trim_start_matches('/').to_string();
        if f.is_dir() || n.ends_with('/') || n.starts_with("__MACOSX/") { continue; }
        if n.split('/').any(|x| x == ".." || x.contains(':')) { return Err(format!("The zip has a file with an unsafe path: {n}")); }
        names.push((i, n));
    }
    if names.is_empty() { return Err("The zip is empty.".into()); }

    let root_layout = |skip: usize| names.iter().any(|(_, n)| n.get(skip..).is_some_and(|n| starts(n, "GML/") || eq(n, "version.dll")));
    let (mut strip, mut prefix) = (0, String::new());
    if !root_layout(0) {
        let tops: HashSet<String> = names.iter().map(|(_, n)| n.split_once('/').map(|x| x.0.to_lowercase()).unwrap_or_default()).collect();
        let one_folder = tops.len() == 1 && !tops.contains("");
        let top_len = names[0].1.find('/').map_or(0, |i| i + 1);
        if one_folder && root_layout(top_len) { strip = top_len; }
        else if one_folder { prefix = "GML/plugins/".into(); }
        else { prefix = format!("GML/plugins/{}/", safe_name(display)); }
    }

    let staged: Vec<(usize, String)> = names.iter().map(|(i, n)| (*i, format!("{prefix}{}", &n[strip..]).replace('/', "\\"))).collect();
    let ships_pdb = staged.iter().any(|(_, r)| eq(r, "GML\\core\\GML.pdb"));
    let mut res = Installed::default();
    for (i, rel) in staged {
        let full = safe_join(win64, &rel).ok_or("The zip tries to write outside the game folder.")?;
        // the user's own doorstop switch survives a loader update
        if eq(&rel, "doorstop_config.ini") && full.is_file() { res.files.push(rel); continue; }
        // never overwrite a plugin's settings
        if starts(&rel, "GML\\config\\") && full.is_file() { continue; }
        write_replacing(&full, &mut a.by_index(i).ctx("zip")?)?;
        let core = eq(&rel, "GML\\core\\GML.dll");
        res.has_loader |= core || eq(&rel, "version.dll");
        // a released GML.dll replacing a dev build: drop the stale symbols that mark it as one
        if core && !ships_pdb { let _ = fs::remove_file(win64.join("GML").join("core").join("GML.pdb")); }
        if (starts(&rel, "GML\\plugins\\") || starts(&rel, "GML\\patchers\\")) && rel.to_lowercase().ends_with(".dll") {
            res.plugins.extend(plugin::read(&full));
        }
        res.files.push(rel);
    }
    Ok(res)
}

/// A bare plugin DLL goes to GML\plugins\<Name>\<Name>.dll (patchers to GML\patchers).
pub fn dll(win64: &Path, src: &Path) -> Res<Installed> {
    let info = plugin::read(src).ok_or_else(|| format!("{} isn't a GML plugin (no GML_Awake or GML_Patch export).", file_name(src)))?;
    let folder = if info.is_patcher && !info.is_plugin { "GML\\patchers".to_string() }
        else { format!("GML\\plugins\\{}", safe_name(&src.file_stem().unwrap_or_default().to_string_lossy())) };
    let rel = format!("{folder}\\{}", file_name(src));
    let full = safe_join(win64, &rel).ok_or("unsafe file name")?;
    if !same(src, &full) {
        fs::create_dir_all(full.parent().ok_or("no parent folder")?).ctx(s(&full))?;
        fs::copy(src, &full).ctx(s(&full))?;
    }
    Ok(Installed { plugins: plugin::read(&full).into_iter().collect(), files: vec![rel], has_loader: false })
}

/// The mod's own folder below plugins\ or patchers\, or None when the DLL sits loose there.
pub fn own_folder(win64: &Path, p: &Plugin) -> Option<PathBuf> {
    ["plugins", "patchers"].iter().map(|k| win64.join("GML").join(k)).find_map(|top| {
        if !is_under(&p.dir, &top) { return None; }
        let rest = s(&p.dir)[s(&top).len()..].trim_start_matches(std::path::MAIN_SEPARATOR).to_string();
        Some(top.join(rest.split(std::path::MAIN_SEPARATOR).next()?))
    })
}

/// Records an install, drops files the previous version had and this one doesn't, and recycles
/// other copies of the same plugin so GML doesn't find two.
pub fn commit(win64: &Path, res: &Installed, repo: Option<&str>, version: Option<&str>, loader: bool) -> Res<()> {
    let mut m = Manifest::load(win64);
    let new: HashSet<String> = res.files.iter().map(|f| f.to_lowercase()).collect();
    let drop_old = |old: Option<&Entry>| {
        for f in old.into_iter().flat_map(|e| &e.files).filter(|f| !new.contains(&f.to_lowercase())) {
            if let Some(full) = safe_join(win64, f) { let _ = fs::remove_file(full); }
        }
    };
    if loader || res.has_loader {
        let files = res.files.iter().filter(|f| !starts(f, "GML\\plugins\\") && !starts(f, "GML\\patchers\\")).cloned().collect();
        drop_old(m.loader.as_ref());
        m.loader = Some(Entry::new(version.unwrap_or_default(), repo, "Geronimo Mod Loader", files));
    }
    if !loader {
        let all = plugin::scan(win64);
        for p in &res.plugins {
            drop_old(m.get(&p.guid));
            let mine = own_folder(win64, p);
            for other in all.iter().filter(|o| o.guid == p.guid && !same(&o.path, &p.path) && o.path.exists()) {
                match (&mine, own_folder(win64, other)) {
                    (Some(a), Some(b)) if same(a, &b) => trash::delete(&other.path).ctx("Recycle Bin")?,
                    _ => recycle(win64, other)?,
                }
            }
            let files = if mine.is_none() {
                vec![s(&p.path)[s(win64).trim_end_matches('\\').len() + 1..].to_string()]
            } else {
                res.files.iter().filter(|f| safe_join(win64, f).is_some_and(|full| is_under(&full, &p.dir) || same(&full, &p.path))).cloned().collect()
            };
            m.set(&p.guid, Entry::new(version.unwrap_or(&p.version), repo, &p.name, files));
        }
    }
    m.save(win64)
}

fn recycle(win64: &Path, p: &Plugin) -> Res<()> {
    match own_folder(win64, p) {
        Some(d) if d.is_dir() => trash::delete(d).ctx("Recycle Bin"),
        _ if p.path.is_file() => trash::delete(&p.path).ctx("Recycle Bin"),
        _ => Ok(()),
    }
}

/// To the Recycle Bin. Its settings file stays.
pub fn remove(win64: &Path, p: &Plugin) -> Res<()> {
    recycle(win64, p)?;
    let mut m = Manifest::load(win64);
    m.mods.retain(|k, _| !eq(k, &p.guid));
    m.save(win64)
}

pub fn set_enabled(win64: &Path, p: &Plugin, on: bool) -> Res<()> {
    let dir = own_folder(win64, p).ok_or_else(|| format!("{} sits directly in {}\\, so it can't be switched off on its own. Move it into a folder of its own first.", file_name(&p.path), file_name(&p.dir)))?;
    if !on {
        return fs::write(dir.join("disabled.txt"), "Disabled by GML Manager. Delete this file (or switch the mod on there) to load it again.\r\n").ctx("disabled.txt");
    }
    // a disabled.txt anywhere between the mod's folder and the DLL disables it
    for d in p.dir.ancestors().take_while(|d| is_under(d, &dir) || same(d, &dir)) {
        let marker = d.join("disabled.txt");
        if marker.is_file() { fs::remove_file(&marker).ctx(s(&marker))?; }
    }
    Ok(())
}

pub fn config_path(win64: &Path, guid: &str) -> PathBuf { win64.join("GML").join("config").join(format!("{guid}.cfg")) }

#[derive(Default, Clone)]
pub struct Loader { pub installed: bool, pub enabled: bool, pub dev_build: bool, pub version: Option<String> }

fn ini_enabled(line: &str) -> Option<&str> {
    let (k, v) = line.split_once('=')?;
    eq(k.trim(), "enabled").then(|| v.trim())
}

pub fn loader_state(win64: &Path) -> Loader {
    let core = win64.join("GML").join("core").join("GML.dll");
    let mut st = Loader { installed: core.is_file() && win64.join("version.dll").is_file(), ..Default::default() };
    if !st.installed { return st; }
    st.dev_build = core.with_extension("pdb").is_file();
    st.version = crate::game::product_version(&core, "Geronimo Mod Loader");
    // older loaders have no version resource: try the log, then the install notes
    let time = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).ok();
    for (rel, is_log) in [("GML\\LogOutput.log", true), ("GML_INSTALL.txt", false)] {
        if st.version.is_some() { break; }
        let Some(p) = safe_join(win64, rel) else { continue };
        let (Some(t), Some(c)) = (time(&p), time(&core)) else { continue };
        let close = t.duration_since(c).or_else(|_| c.duration_since(t)).is_ok_and(|d| d.as_secs() <= 600);
        if (is_log && t < c) || (!is_log && !close) { continue; }
        let body = fs::read(&p).unwrap_or_default();
        st.version = String::from_utf8_lossy(&body).lines().take(3).find_map(|l| {
            let v: String = l.split_once("Geronimo Mod Loader ")?.1.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            (v.split('.').count() >= 3).then_some(v)
        });
    }
    let ini = fs::read_to_string(win64.join("doorstop_config.ini")).unwrap_or_default();
    st.enabled = ini.lines().filter_map(ini_enabled).last().is_none_or(|v| eq(v, "true"));
    st
}

pub fn set_loader_enabled(win64: &Path, on: bool) -> Res<()> {
    let ini = win64.join("doorstop_config.ini");
    let body = fs::read_to_string(&ini).unwrap_or_else(|_| "[General]".into());
    let mut lines: Vec<String> = body.lines().map(Into::into).collect();
    let line = format!("enabled = {on}");
    match lines.iter().position(|l| ini_enabled(l).is_some()) {
        Some(i) => lines[i] = line,
        None => lines.insert(lines.len().min(1), line),
    }
    fs::write(&ini, lines.join("\r\n") + "\r\n").ctx("doorstop_config.ini")
}

/// Removes the loader and what it deployed. GML\plugins and GML\config stay.
pub fn uninstall_loader(win64: &Path) -> Res<()> {
    for f in ["version.dll", "doorstop_config.ini", "GML_INSTALL.txt"] {
        let p = win64.join(f);
        if p.is_file() { fs::remove_file(&p).ctx(f)?; }
    }
    let _ = fs::remove_dir_all(win64.join("GML").join("core"));
    if let Some(game) = win64.parent().and_then(Path::parent) {
        let _ = fs::remove_dir_all(game.join("Content").join("Paks").join("~GML"));
        let mods = game.join("Mods");
        let list = mods.join(".gml-managed");
        if let Ok(names) = fs::read_to_string(&list) {
            for n in names.lines().map(str::trim).filter(|n| !n.is_empty() && !n.contains(['\\', '/', ':']) && *n != "." && *n != "..") {
                let _ = fs::remove_dir_all(mods.join(n));
            }
            let _ = fs::remove_file(list);
        }
    }
    let mut m = Manifest::load(win64);
    m.loader = None;
    m.save(win64)
}
