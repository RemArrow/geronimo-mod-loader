//! GitHub releases, the mod catalog, the GML Forge, and the installs that download something.
use crate::{game, install::{self, text, Entry, Manifest}, settings, util::*};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, io::{self, Read, Seek, SeekFrom, Write}, path::{Path, PathBuf}, sync::Mutex, time::{Duration, SystemTime, UNIX_EPOCH}};

pub const LOADER_REPO: &str = "RemArrow/geronimo-mod-loader";
const CATALOG_URL: &str = "https://raw.githubusercontent.com/RemArrow/geronimo-mod-loader/main/catalog.json";
const BUILT_IN: &str = include_str!("../../catalog.json");

pub type Progress<'a> = &'a dyn Fn(f32);

#[derive(Clone)]
pub struct Asset { pub name: String, pub url: String, pub size: u64 }
#[derive(Clone)]
pub struct Release { pub version: String, pub published: String, pub assets: Vec<Asset> }

fn wildcard(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.to_lowercase().chars().collect(), name.to_lowercase().chars().collect());
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < n.len() {
        if i < p.len() && (p[i] == '?' || p[i] == n[j]) { i += 1; j += 1; }
        else if i < p.len() && p[i] == '*' { star = Some((i, j)); i += 1; }
        else if let Some((si, sj)) = star { i = si + 1; j = sj + 1; star = Some((si, sj + 1)); }
        else { return false; }
    }
    p[i..].iter().all(|c| *c == '*')
}

/// The loader zip: GML-<digits and dots>.zip (not GML-SDK-*.zip).
pub fn is_loader_zip(name: &str) -> bool {
    name.to_lowercase().strip_prefix("gml-").and_then(|n| n.strip_suffix(".zip"))
        .is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit()) && v.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

impl Release {
    /// Wildcard match; catalog patterns starting with ^ (regex) are not supported.
    pub fn assets_matching(&self, pattern: &str) -> Vec<&Asset> {
        let mut v: Vec<_> = self.assets.iter().filter(|a| wildcard(pattern, &a.name)).collect();
        v.sort_by_key(|a| a.name.to_lowercase());
        v
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().user_agent(concat!("GMLManager/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Duration::from_secs(20)).timeout_read(Duration::from_secs(60)).build()
}

static CACHE_LOCK: Mutex<()> = Mutex::new(());
fn cache_file() -> PathBuf { settings::dir().join("github-cache-rs.json") }
fn read_cache() -> Value { fs::read_to_string(cache_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({})) }
pub fn clear_cache() { let _ = fs::remove_file(cache_file()); }

/// GET with a 10 minute disk cache; a stale answer is used when GitHub's rate limit is hit.
fn get_text(url: &str) -> Res<String> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let hit = read_cache()[url].clone();
    if let Some(body) = hit["body"].as_str() {
        if now.saturating_sub(hit["at"].as_u64().unwrap_or(0)) < 600 { return Ok(body.into()); }
    }
    match agent().get(url).call() {
        Ok(r) => {
            let body = r.into_string().ctx(url)?;
            let _guard = CACHE_LOCK.lock();
            let mut c = read_cache();
            c[url] = json!({ "at": now, "body": body });
            let _ = fs::create_dir_all(settings::dir());
            let _ = fs::write(cache_file(), c.to_string());
            Ok(body)
        }
        Err(ureq::Error::Status(403 | 429, _)) => hit["body"].as_str().map(Into::into).ok_or_else(|| "GitHub's hourly limit for update checks was reached. Try again later.".into()),
        Err(ureq::Error::Status(404, _)) => Err(format!("Not found: {url}")),
        Err(e) => Err(format!("Couldn't reach GitHub: {e}")),
    }
}

fn parse_json(body: &str) -> Res<Value> { serde_json::from_str(body.trim_start_matches('\u{feff}')).ctx("Bad JSON") }
fn list<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> { v[key].as_array().into_iter().flatten() }

/// The newest published release (drafts never; pre-releases only when asked).
pub fn latest(repo: &str, pre: bool) -> Res<Option<Release>> {
    let v = parse_json(&get_text(&format!("https://api.github.com/repos/{repo}/releases?per_page=15"))?)?;
    Ok(v.as_array().into_iter().flatten()
        .find(|r| r["draft"] != true && (pre || r["prerelease"] != true))
        .map(|r| Release {
            version: clean_version(&text(r, "tag_name")),
            published: text(r, "published_at").chars().take(10).collect(),
            assets: list(r, "assets").map(|a| Asset { name: text(a, "name"), url: text(a, "browser_download_url"), size: a["size"].as_u64().unwrap_or(0) }).collect(),
        }))
}

#[derive(Clone, Default)]
pub struct Mod {
    pub guid: String, pub name: String, pub author: String, pub description: String, pub repo: String, pub asset: String,
    pub credits: String, pub homepage: String, pub min_gml: String, pub parts: String, pub sha256: String, pub requires: String,
}

impl Mod {
    pub fn page(&self) -> String { if self.homepage.is_empty() { format!("https://github.com/{}", self.repo) } else { self.homepage.clone() } }
}

fn parse_catalog(body: &str) -> Res<Vec<Mod>> {
    Ok(list(&parse_json(body)?, "mods").map(|m| {
        let t = |k| text(m, k);
        Mod {
            guid: t("guid"), name: t("name"), author: t("author"), description: t("description"), repo: t("repo"),
            asset: m["asset"].as_str().unwrap_or("*.zip").into(), credits: t("credits"), homepage: t("homepage"),
            min_gml: t("minGml"), parts: t("parts"), sha256: t("sha256"), requires: t("requires"),
        }
    }).filter(|m| !m.guid.is_empty() && !m.repo.is_empty()).collect())
}

pub fn built_in() -> Vec<Mod> { parse_catalog(BUILT_IN).unwrap_or_default() }

/// The catalog and where it came from. `url` may be a local file; "" is the official one.
pub fn catalog(url: &str) -> (Vec<Mod>, String) {
    let url = if url.trim().is_empty() { CATALOG_URL } else { url.trim() };
    let body = if Path::new(url).is_file() { fs::read_to_string(url).ctx(url) } else { get_text(url) };
    match body.and_then(|b| parse_catalog(&b)) {
        Ok(m) => (m, url.into()),
        Err(_) => (built_in(), format!("built-in (couldn't load {url})")),
    }
}

/// Resumes a `.part` left by a cut-off download. A finished file of the expected size is kept.
fn download(url: &str, dest: &Path, size: u64, progress: Progress) -> Res<()> {
    fs::create_dir_all(dest.parent().ok_or("no parent folder")?).ctx(s(dest))?;
    if size > 0 && fs::metadata(dest).is_ok_and(|m| m.len() == size) { progress(1.0); return Ok(()); }
    let part = PathBuf::from(format!("{}.part", s(dest)));
    let mut have = fs::metadata(&part).map_or(0, |m| m.len());
    if size > 0 && have > size { have = 0; }
    let mut req = agent().get(url);
    if have > 0 { req = req.set("Range", &format!("bytes={have}-")); }
    let res = req.call().ctx("Download failed")?;
    let resume = have > 0 && res.status() == 206;
    if !resume { have = 0; }
    let total = res.header("Content-Length").and_then(|h| h.parse::<u64>().ok()).map(|n| n + have);
    let mut out = fs::OpenOptions::new().create(true).write(true).append(resume).truncate(!resume).open(&part).ctx(s(&part))?;
    let (mut src, mut buf, mut done) = (res.into_reader(), vec![0; 1 << 16], have);
    loop {
        let n = src.read(&mut buf).ctx("Download cut off (try again, it carries on)")?;
        if n == 0 { break; }
        out.write_all(&buf[..n]).ctx(s(&part))?;
        done += n as u64;
        if let Some(t) = total { progress(done as f32 / t as f32); }
    }
    drop(out);
    if total.is_some_and(|t| t != done) { return Err("Download cut off: try again, it carries on.".into()); }
    fs::rename(&part, dest).ctx(s(dest))
}

fn sha256(mut r: impl Read) -> Res<String> {
    let mut h = Sha256::new();
    io::copy(&mut r, &mut h).ctx("checksum")?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Several files read as one: a split zip is opened straight from its pieces.
pub struct Joined { parts: Vec<(u64, u64, fs::File)>, len: u64, pos: u64 }
impl Joined {
    pub fn open(files: &[PathBuf]) -> Res<Self> {
        let (mut parts, mut len) = (vec![], 0);
        for f in files {
            let file = fs::File::open(f).ctx(s(f))?;
            let n = file.metadata().ctx(s(f))?.len();
            parts.push((len, n, file));
            len += n;
        }
        Ok(Joined { parts, len, pos: 0 })
    }
}
impl Read for Joined {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let pos = self.pos;
        let Some((start, len, f)) = self.parts.iter_mut().find(|(s, l, _)| pos >= *s && pos < *s + *l) else { return Ok(0) };
        f.seek(SeekFrom::Start(pos - *start))?;
        let max = buf.len().min((*start + *len - pos) as usize);
        let n = f.read(&mut buf[..max])?;
        self.pos += n as u64;
        Ok(n)
    }
}
impl Seek for Joined {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let p = match to { SeekFrom::Start(p) => p as i64, SeekFrom::Current(d) => self.pos as i64 + d, SeekFrom::End(d) => self.len as i64 + d };
        self.pos = u64::try_from(p).map_err(|_| io::Error::other("seek before the start"))?;
        Ok(self.pos)
    }
}

pub fn guard(win64: &Path) -> Res<()> {
    if game::is_running(&mut sysinfo::System::new()) { return Err("Close Geronimo first: its files are in use while it runs.".into()); }
    if !game::is_game_dir(win64) { return Err("The game folder isn't set (Settings tab).".into()); }
    Ok(())
}

fn downloads() -> PathBuf { settings::dir().join("downloads") }
/// Asset names come from the network: keep only the last path component.
fn download_path(name: &str) -> PathBuf { downloads().join(Path::new(name).file_name().unwrap_or("download".as_ref())) }

pub fn install_loader(win64: &Path, r: &Release, progress: Progress) -> Res<()> {
    let asset = r.assets.iter().find(|a| is_loader_zip(&a.name)).ok_or_else(|| format!("GML {} has no loader zip attached.", r.version))?;
    let zip = download_path(&asset.name);
    download(&asset.url, &zip, 0, progress)?;
    guard(win64)?;
    let res = install::zip(win64, fs::File::open(&zip).ctx(s(&zip))?, "GML")?;
    if !res.has_loader { return Err(format!("{} doesn't contain the loader.", asset.name)); }
    install::commit(win64, &res, Some(LOADER_REPO), Some(&r.version), true)?;
    let _ = fs::remove_file(zip);
    Ok(())
}

pub fn install_mod(win64: &Path, m: &Mod, r: &Release, progress: Progress) -> Res<()> {
    guard(win64)?;
    let split = !m.parts.is_empty();
    let pattern = if split { &m.parts } else { &m.asset };
    let mut assets = r.assets_matching(pattern);
    if !split { assets = r.assets.iter().filter(|a| wildcard(pattern, &a.name)).take(1).collect(); }
    if assets.is_empty() { return Err(format!("{} {} has no download matching \"{pattern}\".", m.name, r.version)); }
    let total: u64 = assets.iter().map(|a| a.size).sum::<u64>().max(1);
    let (mut files, mut before) = (vec![], 0);
    for a in &assets {
        let file = download_path(&a.name);
        download(&a.url, &file, if split { a.size } else { 0 }, &|v| progress((before as f32 + v * a.size as f32) / total as f32))?;
        before += a.size;
        files.push(file);
    }
    guard(win64)?;
    let mut joined = Joined::open(&files)?;
    if split && !m.sha256.is_empty() {
        if !eq(&sha256(&mut joined)?, m.sha256.trim()) {
            drop(joined);
            files.iter().for_each(|f| { let _ = fs::remove_file(f); });
            return Err(format!("{}'s download is damaged (checksum mismatch). It was deleted: try again.", m.name));
        }
        joined.seek(SeekFrom::Start(0)).ctx("rewind")?;
    }
    let res = install::zip(win64, joined, &m.name)?;
    if res.files.is_empty() { return Err(format!("{} is empty.", assets[0].name)); }
    if res.plugins.is_empty() {
        let mut man = Manifest::load(win64); // content-only mod: record it under its guid all the same
        man.set(&m.guid, Entry::new(&r.version, Some(&m.repo), &m.name, res.files));
        man.save(win64)?;
    } else {
        install::commit(win64, &res, Some(&m.repo), Some(&r.version), false)?;
    }
    files.iter().for_each(|f| { let _ = fs::remove_file(f); });
    Ok(())
}

#[derive(Clone)]
pub struct ForgeMod {
    pub id: u64, pub title: String, pub summary: String, pub version: String, pub category: String,
    pub file_name: String, pub sha256: String, pub uploader: String, pub featured: bool, pub created: String,
}

pub fn forge_base() -> String { std::env::var("GMLMANAGER_FORGE").unwrap_or_else(|_| "https://fireteamdevgru.org".into()).trim_end_matches('/').into() }

impl ForgeMod {
    pub fn can_install(&self) -> bool { let f = self.file_name.to_lowercase(); f.ends_with(".zip") || f.ends_with(".dll") }
    pub fn page(&self) -> String { format!("{}/forge/{}", forge_base(), self.id) }
    pub fn source(&self) -> String { format!("forge:{}", self.id) }
}

pub fn forge_list() -> Res<Vec<ForgeMod>> {
    let body = agent().get(&format!("{}/api/forge", forge_base())).timeout(Duration::from_secs(30)).call()
        .ctx("Couldn't reach the GML Forge")?.into_string().ctx("GML Forge")?;
    let mut v: Vec<ForgeMod> = list(&parse_json(&body)?, "mods").map(|m| ForgeMod {
        id: m["id"].as_u64().unwrap_or(0), title: text(m, "title"), summary: text(m, "summary"), version: text(m, "version"),
        category: text(m, "category"), file_name: text(m, "fileName"), sha256: text(m, "sha256"),
        uploader: text(&m["uploader"], "displayName"), featured: m["featured"] == true, created: text(m, "createdAt"),
    }).filter(|m| m.id > 0 && !m.title.is_empty() && !m.file_name.is_empty()).collect();
    v.sort_by(|a, b| (b.featured, &b.created).cmp(&(a.featured, &a.created)));
    Ok(v)
}

/// A community zip must never bring its own loader.
pub fn check_forge_zip(file: &Path) -> Res<()> {
    let a = zip::ZipArchive::new(fs::File::open(file).ctx(s(file))?).ctx("Not a readable zip")?;
    for n in a.file_names() {
        let n = n.replace('\\', "/").to_lowercase();
        let name = n.rsplit('/').next().unwrap_or_default();
        if n.contains("gml/core/") || name == "version.dll" || name == "doorstop_config.ini" {
            return Err(format!("This upload contains loader files ({n}). Forge mods can't replace GML, so it wasn't installed."));
        }
    }
    Ok(())
}

pub fn forge_install(win64: &Path, m: &ForgeMod, progress: Progress) -> Res<()> {
    let dir = downloads().join("forge").join(m.id.to_string());
    let base = m.file_name.rsplit(['/', '\\']).next().unwrap_or_default();
    let ext = if base.to_lowercase().ends_with(".dll") { "dll" } else { "zip" };
    let stem = base.rsplit_once('.').map_or(base, |x| x.0);
    let file = dir.join(format!("{}.{ext}", safe_name(stem)));
    let run = || -> Res<()> {
        download(&format!("{}/api/forge/{}/download", forge_base(), m.id), &file, 0, progress)?;
        if !m.sha256.is_empty() && !eq(&sha256(fs::File::open(&file).ctx(s(&file))?)?, &m.sha256) {
            return Err(format!("{}'s download doesn't match the file the Forge lists. Nothing was installed.", m.title));
        }
        guard(win64)?;
        let res = if ext == "dll" { install::dll(win64, &file)? } else {
            check_forge_zip(&file)?;
            install::zip(win64, fs::File::open(&file).ctx(s(&file))?, &m.title)?
        };
        if res.files.is_empty() { return Err(format!("{} is empty.", m.title)); }
        let version = Some(clean_version(&m.version)).filter(|v| !v.is_empty());
        if res.plugins.is_empty() {
            let mut man = Manifest::load(win64);
            man.set(&m.source(), Entry::new(version.as_deref().unwrap_or("forge"), Some(&m.source()), &m.title, res.files));
            man.save(win64)
        } else {
            install::commit(win64, &res, Some(&m.source()), version.as_deref(), false)
        }
    };
    let out = run();
    let _ = fs::remove_dir_all(&dir);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn patterns() {
        assert!(wildcard("Name-*.zip", "name-1.2.zip"));
        assert!(wildcard("X.zip.*", "X.zip.001"));
        assert!(!wildcard("Name-*.zip", "Other-1.zip"));
        assert!(is_loader_zip("GML-2.5.2.zip") && !is_loader_zip("GML-SDK-2.5.2.zip"));
    }
}
