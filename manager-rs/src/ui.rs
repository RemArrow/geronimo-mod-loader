use crate::{theme::{self, *}, cfg::Cfg, game, util, install::{self, Loader, Manifest}, net::{self, ForgeMod, Mod, Release}, plugin::{self, Plugin}, settings::{self, Settings}, util::*};
use eframe::egui::{self, RichText};
use std::{collections::HashMap, path::{Path, PathBuf}, sync::{atomic::{AtomicU32, Ordering::Relaxed}, mpsc, Arc}, time::{Duration, Instant}};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(PartialEq, Clone, Copy)]
enum Tab { Mods, Browse, Forge, Developer, Settings }

struct Row { p: Plugin, catalog: Option<Mod>, latest: Option<Release>, managed: bool, forge: bool, has_cfg: bool, problems: Vec<String> }
impl Row {
    fn update(&self) -> Option<&Release> {
        self.latest.as_ref().filter(|r| !self.p.content_only && cmp_version(&r.version, &self.p.version).is_gt())
    }
}

struct Online { mods: Vec<Mod>, source: String, latest: HashMap<String, Result<Release, String>>, loader: Option<Release>, error: Option<String> }
struct Job { label: String, progress: Arc<AtomicU32>, done: mpsc::Receiver<Res<String>> }
type Work = Box<dyn FnOnce(net::Progress) -> Res<String> + Send>;

/// Things a button asks for, applied after the frame has been drawn.
enum Act {
    Toggle(usize, bool), Update(usize), Edit(PathBuf, String), Folder(usize), Remove(usize),
    Catalog(usize), Forge(usize), InstallLoader, ModsOn(bool), Play, Check, Browse, Find, Uninstall,
    Files(Vec<PathBuf>), Open(String), GameFolder(&'static str), LoadForge,
}

pub struct App {
    s: Settings,
    tab: Tab,
    loader: Loader,
    rows: Vec<Row>,
    content: HashMap<String, String>, // guid -> version of DLL-less installs
    mods: Vec<Mod>,
    source: String,
    latest: HashMap<String, Result<Release, String>>,
    loader_release: Option<Release>,
    online: Option<mpsc::Receiver<Online>>,
    first_check: bool,
    job: Option<Job>,
    forge: Vec<(ForgeMod, bool)>,
    forge_rx: Option<mpsc::Receiver<Res<Vec<ForgeMod>>>>,
    forge_loaded: bool,
    search: String,
    editor: Option<(String, Cfg)>,
    log: Vec<String>,
    log_stamp: Option<(std::time::SystemTime, u64)>,
    log_filter: String,
    log_problems: bool,
    log_follow: bool,
    catalog_url: String,
    status: String,
    running: bool,
    sys: sysinfo::System,
    tick: Instant,
    close_at: Option<Instant>,
    ctx: egui::Context,
}

fn confirm(title: &str, text: &str) -> bool {
    rfd::MessageDialog::new().set_title(title).set_description(text).set_buttons(rfd::MessageButtons::YesNo).show() == rfd::MessageDialogResult::Yes
}
fn alert(title: &str, text: &str) { rfd::MessageDialog::new().set_title(title).set_description(text).show(); }

impl App {
    pub fn new(ctx: &egui::Context) -> Self {
        theme::apply(ctx);
        let mut s = Settings::load();
        if !game::is_game_dir(Path::new(&s.game_dir)) {
            if let Some(found) = game::find() { s.game_dir = util::s(&found); let _ = s.save(); }
        }
        let mut app = App {
            catalog_url: s.catalog_url.clone(), s, tab: Tab::Mods, loader: Loader::default(), rows: vec![], content: HashMap::new(),
            mods: net::built_in(), source: "built-in".into(), latest: HashMap::new(), loader_release: None, online: None, first_check: true,
            job: None, forge: vec![], forge_rx: None, forge_loaded: false, search: String::new(), editor: None,
            log: vec![], log_stamp: None, log_filter: String::new(), log_problems: false, log_follow: true,
            status: String::new(), running: false, sys: sysinfo::System::new(), tick: Instant::now(), close_at: None, ctx: ctx.clone(),
        };
        app.status(format!("GML Manager {VERSION} started"));
        app.running = game::is_running(&mut app.sys);
        app.refresh();
        app.check();
        app
    }

    fn win64(&self) -> PathBuf { PathBuf::from(&self.s.game_dir) }
    fn has_game(&self) -> bool { game::is_game_dir(&self.win64()) }
    fn status(&mut self, text: impl Into<String>) { self.status = text.into(); settings::log(&self.status); }
    fn save(&mut self) { if let Err(e) = self.s.save() { self.status(e); } }

    fn loader_update(&self) -> bool {
        match (&self.loader_release, &self.loader.version) {
            (Some(r), Some(v)) => self.loader.installed && cmp_version(&r.version, v).is_gt(),
            _ => false,
        }
    }

    /// Re-reads everything on disk and works out each mod's problems.
    fn refresh(&mut self) {
        let has = self.has_game();
        let win64 = self.win64();
        self.loader = if has { install::loader_state(&win64) } else { Loader::default() };
        let found = if has { plugin::scan(&win64) } else { vec![] };
        let man = if has { Manifest::load(&win64) } else { Manifest::default() };
        let name_of = |g: &str| self.mods.iter().find(|m| eq(&m.guid, g)).map_or(g.to_string(), |m| m.name.clone());
        let mut rows = vec![];
        for p in &found {
            let catalog = self.mods.iter().find(|m| eq(&m.guid, &p.guid)).cloned();
            let latest = catalog.as_ref().and_then(|m| self.latest.get(&m.guid)?.as_ref().ok().cloned());
            let entry = man.get(&p.guid);
            let mut problems = vec![];
            if !p.disabled && !p.content_only {
                let on = |g: &str| found.iter().filter(|x| !x.content_only && !x.disabled && x.guid == g).collect::<Vec<_>>();
                for d in p.deps.iter().filter(|d| !d.soft) {
                    let need = if d.min_version.is_empty() { String::new() } else { format!(" {} or newer", d.min_version) };
                    match on(&d.guid).into_iter().max_by(|a, b| cmp_version(&a.version, &b.version)) {
                        None => problems.push(format!("Needs {}{need}, which isn't installed or is off.", name_of(&d.guid))),
                        Some(dep) if !d.min_version.is_empty() && cmp_version(&dep.version, &d.min_version).is_lt() =>
                            problems.push(format!("Needs {}{need} (installed: {}).", name_of(&d.guid), dep.version)),
                        _ => {}
                    }
                }
                for g in &p.incompatible {
                    if let Some(other) = on(g).first() { problems.push(format!("Doesn't work together with {}: GML skips it while that is on.", other.name)); }
                }
                let copies = on(&p.guid);
                if copies.len() > 1 {
                    let others: Vec<_> = copies.iter().filter(|x| x.path != p.path).map(|x| s(&x.path)).collect();
                    problems.push(format!("Installed twice: GML loads only the newest copy. Remove the other one: {}", others.join(", ")));
                }
                if let Some(v) = &self.loader.version {
                    if let Some(m) = catalog.as_ref().filter(|m| !m.min_gml.is_empty() && cmp_version(v, &m.min_gml).is_lt()) {
                        problems.push(format!("Needs GML {} or newer: update the loader.", m.min_gml));
                    }
                    if p.api_version > 2 && cmp_version(v, "3.0.0").is_lt() {
                        problems.push(format!("Built for a newer GML (API v{}): update the loader.", p.api_version));
                    }
                }
            }
            rows.push(Row {
                managed: entry.is_some(), forge: entry.and_then(|e| e.repo.as_deref()).is_some_and(|r| r.starts_with("forge:")),
                has_cfg: !p.content_only && install::config_path(&win64, &p.guid).is_file(),
                p: p.clone(), catalog, latest, problems,
            });
        }
        rows.sort_by_key(|r| (r.p.is_patcher && !r.p.is_plugin, r.p.name.to_lowercase()));
        self.rows = rows;
        let present = |e: &install::Entry| !e.files.is_empty() && e.files.iter().all(|f| safe_join(&win64, f).is_some_and(|p| p.is_file()));
        self.content = man.mods.iter().filter(|(_, e)| present(e)).map(|(g, e)| (g.to_lowercase(), e.version.clone())).collect();
        for (m, installed) in &mut self.forge {
            *installed = man.mods.values().any(|e| e.repo.as_deref() == Some(m.source().as_str()) && present(e));
        }
    }

    fn check(&mut self) {
        if self.online.is_some() { return; }
        self.status("Checking for updates…");
        let (tx, rx) = mpsc::channel();
        let (url, pre, ctx) = (self.s.catalog_url.clone(), self.s.prereleases, self.ctx.clone());
        std::thread::spawn(move || {
            let (mods, source) = net::catalog(&url);
            let (loader, mut error) = match net::latest(net::LOADER_REPO, pre) { Ok(r) => (r, None), Err(e) => (None, Some(e)) };
            let latest = mods.iter().map(|m| {
                let r = match net::latest(&m.repo, pre) {
                    Ok(Some(r)) => Ok(r),
                    Ok(None) => Err("no releases yet".to_string()),
                    Err(e) => {
                        let short = if e.starts_with("Not found") { "repo not found" } else { "couldn't check" };
                        error.get_or_insert(e);
                        Err(short.into())
                    }
                };
                (m.guid.clone(), r)
            }).collect();
            let _ = tx.send(Online { mods, source, latest, loader, error });
            ctx.request_repaint();
        });
        self.online = Some(rx);
    }

    fn run(&mut self, label: String, work: Work) {
        if self.job.is_some() { self.status("Busy - wait for the current step to finish."); return; }
        self.status(label.clone());
        let (tx, rx) = mpsc::channel();
        let progress = Arc::new(AtomicU32::new(0));
        let (p, ctx) = (progress.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let report = |v: f32| { p.store(v.to_bits(), Relaxed); ctx.request_repaint(); };
            let _ = tx.send(work(&report));
            ctx.request_repaint();
        });
        self.job = Some(Job { label, progress, done: rx });
    }

    fn poll(&mut self) {
        if let Some(o) = self.online.as_ref().and_then(|r| r.try_recv().ok()) {
            self.online = None;
            (self.mods, self.source, self.latest, self.loader_release) = (o.mods, o.source, o.latest, o.loader);
            self.refresh();
            let n = self.rows.iter().filter(|r| r.update().is_some()).count() + self.loader_update() as usize;
            self.status(match o.error {
                Some(e) => format!("Couldn't check everything: {e}"),
                None if n > 0 => format!("{n} update(s) available."),
                None => "Everything is up to date.".into(),
            });
            if std::mem::take(&mut self.first_check) { self.auto_update(); }
        }
        if let Some(result) = self.job.as_ref().and_then(|j| j.done.try_recv().ok()) {
            let label = self.job.take().map(|j| j.label).unwrap_or_default();
            self.refresh();
            match result {
                Ok(msg) if msg.is_empty() => self.status(format!("{} - done.", label.trim_end_matches('…'))),
                Ok(msg) => self.status(msg),
                Err(e) => { self.status(format!("Failed: {e}")); alert(label.trim_end_matches('…'), &e); }
            }
        }
        if let Some(r) = self.forge_rx.as_ref().and_then(|r| r.try_recv().ok()) {
            self.forge_rx = None;
            match r {
                Ok(v) => { self.forge = v.into_iter().map(|m| (m, false)).collect(); self.refresh(); }
                Err(e) => self.status(e),
            }
        }
    }

    fn auto_update(&mut self) {
        if !self.s.auto_update || !self.has_game() || self.running { return; }
        let loader = self.loader_release.clone().filter(|_| self.loader_update() && !self.loader.dev_build);
        let mods: Vec<(Mod, Release)> = self.rows.iter().filter(|r| r.managed)
            .filter_map(|r| Some((r.catalog.clone()?, r.update()?.clone()))).collect();
        if loader.is_none() && mods.is_empty() { return; }
        let win64 = self.win64();
        self.run("Updating…".into(), Box::new(move |progress| {
            let mut done = vec![];
            if let Some(r) = loader { net::install_loader(&win64, &r, progress)?; done.push(format!("GML {}", r.version)); }
            for (m, r) in mods { net::install_mod(&win64, &m, &r, progress)?; done.push(format!("{} {}", m.name, r.version)); }
            Ok(format!("Updated: {}", done.join(", ")))
        }));
    }

    fn game_closed(&self) -> bool {
        if self.running { alert("GML Manager", "Close Geronimo first: its mod files are in use while it runs."); }
        !self.running
    }

    /// Before installing a mod: offer the loader if it's missing or too old. None = cancelled.
    fn loader_needed(&self, name: &str, min: &str) -> Option<Option<Release>> {
        let old = self.loader.version.as_ref().is_some_and(|v| !min.is_empty() && cmp_version(v, min).is_lt());
        if self.loader.installed && !old { return Some(None); }
        let text = if old { format!("{name} needs GML {min} or newer. Update the loader first?") }
            else { format!("{name} needs the mod loader (GML), which isn't installed yet. Install it too?") };
        if !confirm(name, &text) { return if old { Some(None) } else { None }; }
        if self.loader_release.is_none() { alert(name, "Couldn't reach GitHub to download GML. Check for updates and try again."); return None; }
        Some(self.loader_release.clone())
    }

    fn install_catalog(&mut self, i: usize) {
        let Some(m) = self.mods.get(i).cloned() else { return };
        let Some(Ok(r)) = self.latest.get(&m.guid).cloned() else { return };
        if !self.has_game() || !self.game_closed() { return; }
        let Some(loader) = self.loader_needed(&m.name, &m.min_gml) else { return };
        let mut first = vec![];
        let installed = |g: &str| self.rows.iter().any(|r| eq(&r.p.guid, g)) || self.content.contains_key(&g.to_lowercase());
        if !m.requires.is_empty() && !installed(&m.requires) {
            let dep = self.mods.iter().find(|x| eq(&x.guid, &m.requires));
            let found = dep.and_then(|d| Some((d.clone(), self.latest.get(&d.guid)?.clone().ok()?)));
            let Some((d, dr)) = found else { alert(&m.name, "It needs another mod that couldn't be found online right now. Try again later."); return };
            if !confirm(&m.name, &format!("{} needs {}, which isn't installed. Install it too?", m.name, d.name)) { return; }
            first.push((d, dr));
        }
        if !m.parts.is_empty() {
            let gb = r.assets_matching(&m.parts).iter().map(|a| a.size).sum::<u64>() as f64 / (1u64 << 30) as f64;
            if !confirm(&m.name, &format!("{} is a {gb:.1} GB download. Installing it needs about {:.0} GB free. Download it now?\n\nIf it stops, click Install again: it carries on.", m.name, 2.0 * gb)) { return; }
        }
        let win64 = self.win64();
        first.push((m.clone(), r.clone()));
        self.run(format!("Installing {} {}…", m.name, r.version), Box::new(move |progress| {
            if let Some(l) = loader { net::install_loader(&win64, &l, progress)?; }
            for (m, r) in first { net::install_mod(&win64, &m, &r, progress)?; }
            Ok(String::new())
        }));
    }

    fn install_files(&mut self, files: Vec<PathBuf>) {
        if !self.has_game() { alert("Install", "Set the game folder first (Settings tab)."); return; }
        if !self.game_closed() { return; }
        let ext = |f: &Path, e: &str| f.extension().is_some_and(|x| x.eq_ignore_ascii_case(e));
        let files: Vec<_> = files.into_iter().filter(|f| ext(f, "zip") || ext(f, "dll")).collect();
        if files.is_empty() { alert("Install", "Drop a mod's .zip or a plugin .dll."); return; }
        let win64 = self.win64();
        let label = format!("Installing {}…", files.iter().map(|f| file_name(f)).collect::<Vec<_>>().join(", "));
        self.run(label, Box::new(move |_| {
            let mut names = vec![];
            for f in &files {
                net::guard(&win64)?;
                let res = if f.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")) { install::dll(&win64, f)? } else {
                    let stem = f.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                    install::zip(&win64, std::fs::File::open(f).ctx(s(f))?, &stem)?
                };
                if res.has_loader {
                    let v = install::loader_state(&win64).version;
                    install::commit(&win64, &res, None, v.as_deref(), true)?;
                    names.push(format!("GML {}", v.unwrap_or_default()));
                }
                if !res.plugins.is_empty() {
                    install::commit(&win64, &res, None, None, false)?;
                    names.extend(res.plugins.iter().map(|p| format!("{} {}", p.name, p.version)));
                } else if !res.has_loader {
                    names.push(format!("{} (no plugin DLL inside: content only)", file_name(f)));
                }
            }
            Ok(format!("Installed: {}", names.join(", ")))
        }));
    }

    fn apply(&mut self, act: Act) {
        // nothing may touch the game's files while a job is writing them
        if self.job.is_some() && !matches!(act, Act::Open(_) | Act::Folder(_) | Act::LoadForge | Act::GameFolder(_)) {
            self.status("Busy - wait for the current step to finish.");
            return;
        }
        let win64 = self.win64();
        let mut result: Res<()> = Ok(());
        match act {
            Act::Toggle(i, on) => if let Some(r) = self.rows.get(i) {
                result = install::set_enabled(&win64, &r.p, on);
                if result.is_ok() { let t = format!("{} {} from the next launch.", r.p.name, if on { "on" } else { "off" }); self.status(t); }
                self.refresh();
            },
            Act::Update(i) => {
                let Some(r) = self.rows.get(i) else { return };
                let (Some(m), Some(rel)) = (r.catalog.clone(), r.update().cloned()) else { return };
                if !self.game_closed() { return; }
                if !r.managed && r.p.path.with_extension("pdb").is_file()
                    && !confirm(&r.p.name, &format!("{} looks like your own build (a .pdb is next to it). Replace it with the released {}?", r.p.name, rel.version)) { return; }
                self.run(format!("Updating {} to {}…", m.name, rel.version), Box::new(move |p| net::install_mod(&win64, &m, &rel, p).map(|_| String::new())));
            }
            Act::Edit(path, title) => match Cfg::load(&path) { Ok(c) => self.editor = Some((title, c)), Err(e) => result = Err(e) },
            Act::Folder(i) => if let Some(r) = self.rows.get(i) {
                result = if r.p.content_only { game::open(&s(&r.p.dir)) } else { game::select_in_explorer(&r.p.path) };
            },
            Act::Remove(i) => if let Some(r) = self.rows.get(i) {
                if !self.game_closed() { return; }
                let what = s(&install::own_folder(&win64, &r.p).unwrap_or_else(|| r.p.path.clone()));
                if confirm("Remove mod", &format!("Remove {}?\n\nThis moves {what} to the Recycle Bin. Its settings file stays.", r.p.name)) {
                    result = install::remove(&win64, &r.p);
                    self.refresh();
                }
            },
            Act::Catalog(i) => self.install_catalog(i),
            Act::Forge(i) => {
                let Some((m, _)) = self.forge.get(i).cloned() else { return };
                if !m.can_install() { result = game::open(&m.page()); }
                else if !self.has_game() { alert(&m.title, "Set the game folder first (Settings tab)."); }
                else if self.game_closed() {
                    let Some(loader) = self.loader_needed(&m.title, "") else { return };
                    self.run(format!("Installing {} from the GML Forge…", m.title), Box::new(move |p| {
                        if let Some(l) = loader { net::install_loader(&win64, &l, p)?; }
                        net::forge_install(&win64, &m, p).map(|_| format!("Installed from the Forge: {}", m.title))
                    }));
                }
            }
            Act::InstallLoader => {
                if !self.has_game() || !self.game_closed() { return; }
                let Some(r) = self.loader_release.clone() else { alert("Install GML", "Couldn't reach GitHub to download GML. Check for updates and try again."); return };
                if self.loader.dev_build && !confirm("Update GML", &format!("The installed loader is your own build. Replace it with the released GML {}?", r.version)) { return; }
                self.run(format!("Installing GML {}…", r.version), Box::new(move |p| net::install_loader(&win64, &r, p).map(|_| String::new())));
            }
            Act::ModsOn(on) => {
                result = install::set_loader_enabled(&win64, on);
                if result.is_ok() { self.status(if on { "Mods on: GML loads with the game." } else { "Mods off: the game starts without GML (from the next launch)." }); }
                self.refresh();
            }
            Act::Play => {
                let broken: Vec<_> = self.rows.iter().filter(|r| !r.p.disabled && !r.problems.is_empty()).map(|r| r.p.name.clone()).collect();
                result = game::launch(&self.s.launch_args);
                if result.is_ok() {
                    self.running = true;
                    self.status(if broken.is_empty() || !self.loader.enabled { "Starting Geronimo through Steam…".to_string() }
                        else { format!("Note: {} may not load - see the Mods tab.", broken.join(", ")) });
                    if self.s.close_on_play { self.close_at = Some(Instant::now() + Duration::from_millis(1500)); }
                }
            }
            Act::Check => { net::clear_cache(); self.check(); }
            Act::Browse => if let Some(f) = rfd::FileDialog::new().set_title("Pick Geronimo.exe or Geronimo-Win64-Shipping.exe").add_filter("Programs", &["exe"]).pick_file() {
                match f.parent().and_then(game::normalize) {
                    Some(d) => { self.s.game_dir = s(&d); self.save(); self.refresh(); }
                    None => alert("Game folder", "That isn't Geronimo's folder: Geronimo-Win64-Shipping.exe isn't there."),
                }
            },
            Act::Find => match game::find() {
                Some(d) => { self.s.game_dir = s(&d); self.save(); self.refresh(); self.status(format!("Found Geronimo: {}", s(&d))); }
                None => alert("Game folder", "Steam doesn't list Geronimo in any library. Use Browse."),
            },
            Act::Uninstall => if self.game_closed() && confirm("Uninstall GML", "Uninstall the mod loader?\n\nThe game will start without any mods. Your mods and their settings stay.") {
                result = install::uninstall_loader(&win64);
                if result.is_ok() { self.status("GML uninstalled."); }
                self.refresh();
            },
            Act::Files(f) => self.install_files(f),
            Act::Open(t) => result = game::open(&t),
            Act::GameFolder(rel) => if self.has_game() {
                let Some(d) = safe_join(&win64, rel) else { return };
                result = std::fs::create_dir_all(&d).ctx(s(&d)).and_then(|_| game::open(&s(&d)));
            },
            Act::LoadForge => if self.forge_rx.is_none() {
                self.forge_loaded = true;
                let (tx, rx) = mpsc::channel();
                let ctx = self.ctx.clone();
                std::thread::spawn(move || { let _ = tx.send(net::forge_list()); ctx.request_repaint(); });
                self.forge_rx = Some(rx);
            },
        }
        if let Err(e) = result { self.status(e.clone()); alert("GML Manager", &e); }
    }

    fn read_log(&mut self) {
        let path = self.win64().join("GML").join("LogOutput.log");
        let Ok(meta) = std::fs::metadata(&path) else { self.log = vec!["No log yet: GML writes it when the game starts.".into()]; self.log_stamp = None; return };
        let stamp = meta.modified().ok().map(|t| (t, meta.len()));
        if stamp == self.log_stamp { return; }
        self.log_stamp = stamp;
        if let Ok(b) = std::fs::read(path) { self.log = String::from_utf8_lossy(&b).lines().map(Into::into).collect(); }
    }

    fn header(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("GML Manager").size(17.0).strong());
                ui.label(dim(if self.has_game() { self.s.game_dir.clone() } else { "Geronimo not found".into() }).small());
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let text = if self.running { "Running" } else { "▶  Play" };
                if ui.add_enabled(self.has_game() && !self.running, theme::primary(text).min_size(egui::vec2(110.0, 36.0))).clicked() { acts.push(Act::Play); }
                ui.add_space(14.0);
                if !self.has_game() { if ui.button("Browse…").clicked() { acts.push(Act::Browse); } return; }
                let l = &self.loader;
                if l.installed {
                    let mut on = l.enabled;
                    ui.label("Mods on");
                    if theme::switch(ui, &mut on).changed() { acts.push(Act::ModsOn(on)); }
                    ui.add_space(14.0);
                    if let Some(r) = self.loader_release.as_ref().filter(|_| self.loader_update()) {
                        if ui.add(theme::primary(&format!("Update to {}", r.version))).clicked() { acts.push(Act::InstallLoader); }
                    }
                    let own = if l.dev_build { " (your own build)" } else { "" };
                    ui.strong(format!("GML {}{own}", l.version.as_deref().unwrap_or("(unknown version)")));
                } else {
                    if ui.add(theme::primary("Install GML")).clicked() { acts.push(Act::InstallLoader); }
                    ui.label(dim("Loader not installed"));
                }
            });
        });
    }

    fn rail(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        for (t, name) in [(Tab::Mods, "Mods"), (Tab::Browse, "Browse"), (Tab::Forge, "Forge"), (Tab::Developer, "Developer"), (Tab::Settings, "Settings")] {
            let on = self.tab == t;
            let text = RichText::new(name).size(14.5).color(if on { FG } else { DIM });
            let item = egui::Button::new(text).fill(if on { SELECTED } else { RAIL }).stroke(egui::Stroke::NONE).min_size(egui::vec2(ui.available_width(), 36.0));
            let r = ui.add(item);
            if on { ui.painter().rect_filled(egui::Rect::from_min_size(r.rect.min, egui::vec2(3.0, r.rect.height())), 1, ACCENT); }
            if r.clicked() {
                self.tab = t;
                if t == Tab::Forge && !self.forge_loaded { acts.push(Act::LoadForge); }
                if t == Tab::Developer { self.log_stamp = None; self.read_log(); }
            }
        }
    }

    fn mods_tab(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        theme::title(ui, "Installed mods");
        ui.horizontal(|ui| {
            if ui.add(theme::primary("Install from file…")).clicked() {
                if let Some(f) = rfd::FileDialog::new().add_filter("Mods", &["zip", "dll"]).pick_files() { acts.push(Act::Files(f)); }
            }
            if ui.button("Check for updates").clicked() { acts.push(Act::Check); }
            if ui.button("Plugins folder").clicked() { acts.push(Act::GameFolder("GML\\plugins")); }
            ui.label(dim("or drop a .zip or .dll on this window"));
        });
        ui.add_space(6.0);
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if self.rows.is_empty() { theme::card(ui, |ui| { ui.strong("No mods installed"); ui.label(dim("Find mods in Browse or Forge, or install one from your computer.")); }); }
            for (i, r) in self.rows.iter().enumerate() {
                theme::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        let mut on = !r.p.disabled;
                        if theme::switch(ui, &mut on).changed() { acts.push(Act::Toggle(i, on)); }
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&r.p.name).size(15.0).strong().color(if on { FG } else { DIM })).on_hover_text(s(&r.p.path));
                                if !r.p.content_only { ui.label(dim(&r.p.version).small()); }
                                if r.p.content_only { theme::badge(ui, "Content", ACCENT); }
                                if r.p.is_patcher && !r.p.is_plugin { theme::badge(ui, "Patcher", ACCENT); }
                                if r.forge { theme::badge(ui, "Forge", ACCENT); } else if !r.managed && r.catalog.is_none() && !r.p.content_only { theme::badge(ui, "local", DIM); }
                            });
                            ui.label(dim(&r.p.guid).small());
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button(RichText::new("Remove").color(BAD)).clicked() { acts.push(Act::Remove(i)); }
                            if ui.button("Folder").clicked() { acts.push(Act::Folder(i)); }
                            if r.has_cfg && ui.button("Settings").clicked() { acts.push(Act::Edit(install::config_path(&self.win64(), &r.p.guid), r.p.name.clone())); }
                            if let Some(u) = r.update() { if ui.add(theme::primary(&format!("Update to {}", u.version))).clicked() { acts.push(Act::Update(i)); } }
                        });
                    });
                    for p in &r.problems { theme::warning(ui, p); }
                });
            }
        });
    }

    fn browse_tab(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        theme::title(ui, "Browse mods");
        ui.weak(format!("{} mod(s) · catalog: {}", self.mods.len(), self.source));
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (i, m) in self.mods.iter().enumerate() {
                theme::card(ui, |ui| {
                    ui.horizontal(|ui| { ui.label(RichText::new(&m.name).size(15.0).strong()); if !m.author.is_empty() { ui.weak(format!("by {}", m.author)); } });
                    ui.label(&m.description);
                    if !m.credits.is_empty() { ui.weak(&m.credits); }
                    ui.horizontal(|ui| {
                        let installed = self.rows.iter().filter(|r| eq(&r.p.guid, &m.guid)).map(|r| r.p.version.clone())
                            .max_by(|a, b| cmp_version(a, b)).or_else(|| self.content.get(&m.guid.to_lowercase()).cloned());
                        match self.latest.get(&m.guid) {
                            Some(Ok(r)) => {
                                ui.weak(format!("v{}  ·  {}", r.version, r.published));
                                match &installed {
                                    Some(v) if !cmp_version(&r.version, v).is_gt() => { ui.colored_label(GOOD, format!("Installed {v}")); }
                                    v => if ui.add(theme::primary(&if v.is_some() { format!("Update to {}", r.version) } else { "Install".into() })).clicked() { acts.push(Act::Catalog(i)); },
                                }
                            }
                            Some(Err(e)) => { ui.weak(e); }
                            None => { ui.weak(if self.online.is_some() { "checking…" } else { "couldn't check" }); }
                        }
                        if ui.link("Page").clicked() { acts.push(Act::Open(m.page())); }
                    });
                });
            }
        });
    }

    fn forge_tab(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        theme::title(ui, "GML Forge");
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search"));
            if ui.button("Refresh").clicked() { acts.push(Act::LoadForge); }
            if ui.link("Open website").clicked() { acts.push(Act::Open(format!("{}/forge", net::forge_base()))); }
            if self.forge_rx.is_some() { ui.spinner(); }
        });
        let q = self.search.trim().to_lowercase();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (i, (m, installed)) in self.forge.iter().enumerate() {
                if !format!("{} {} {} {}", m.title, m.summary, m.category, m.uploader).to_lowercase().contains(&q) { continue; }
                theme::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.strong(&m.title);
                        ui.weak(format!("{}  ·  {}  ·  by {}", m.version, m.category, m.uploader));
                        if m.featured { ui.colored_label(ACCENT, "Featured"); }
                    });
                    ui.label(&m.summary);
                    ui.horizontal(|ui| {
                        if *installed { ui.colored_label(GOOD, "Installed"); }
                        else if ui.button(if m.can_install() { "Install" } else { "Get on website" }).clicked() { acts.push(Act::Forge(i)); }
                        if ui.link("Page").clicked() { acts.push(Act::Open(m.page())); }
                    });
                });
            }
        });
    }

    fn developer_tab(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        theme::title(ui, "Developer");
        let cfg_path = install::config_path(&self.win64(), "GML");
        ui.horizontal_wrapped(|ui| {
            // read on each frame of this tab; the file is tiny
            match Cfg::load(&cfg_path) {
                Err(_) => { ui.weak("GML.cfg appears after the game has run once."); }
                Ok(mut c) => {
                    let mut changed = false;
                    for (label, section, key) in [("Console window", "Logging.Console", "Enabled"), ("Timestamps", "Logging.Disk", "Timestamps"),
                        ("Trace ProcessEvent", "Engine", "TraceProcessEvent"), ("Deploy plugin paks", "Paks", "Sync"), ("Deploy Unreal mod plugins", "Mods", "Sync")] {
                        let Some(i) = c.get(section, key) else { continue };
                        let mut on = eq(&c.entries[i].value, "true");
                        if ui.checkbox(&mut on, label).changed() { c.entries[i].value = on.to_string(); changed = true; }
                    }
                    if let Some(i) = c.get("Logging.Disk", "LogLevel") {
                        egui::ComboBox::from_label("Log level").selected_text(c.entries[i].value.clone()).show_ui(ui, |ui| {
                            for level in ["Debug", "Info", "Message", "Warning", "Error"] {
                                changed |= ui.selectable_value(&mut c.entries[i].value, level.to_string(), level).changed();
                            }
                        });
                    }
                    if changed { match c.save() { Ok(()) => self.status("GML.cfg saved (from the next launch)."), Err(e) => self.status(e) } }
                    if ui.button("All settings").clicked() { acts.push(Act::Edit(cfg_path.clone(), "Geronimo Mod Loader".into())); }
                }
            }
        });
        ui.horizontal(|ui| {
            let mut flat = self.s.launch_args.split_whitespace().any(|a| a == "-nohmd");
            let mut extra = self.s.launch_args.split_whitespace().filter(|a| *a != "-nohmd").collect::<Vec<_>>().join(" ");
            let c1 = ui.checkbox(&mut flat, "Flat screen (-nohmd)").changed();
            ui.label("Launch arguments");
            // keep the raw text while typing so spaces aren't eaten
            let id = ui.make_persistent_id("args");
            let mut raw = ui.data_mut(|d| d.get_temp::<String>(id)).unwrap_or_else(|| extra.clone());
            let r = ui.add(egui::TextEdit::singleline(&mut raw).id(id));
            if r.changed() { extra = raw.clone(); }
            ui.data_mut(|d| d.insert_temp(id, raw));
            if c1 || r.changed() {
                self.s.launch_args = format!("{}{}", if flat { "-nohmd " } else { "" }, extra.trim()).trim().to_string();
                self.save();
            }
        });
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.log_filter).hint_text("Filter log"));
            ui.checkbox(&mut self.log_problems, "Problems only");
            ui.checkbox(&mut self.log_follow, "Follow");
            if ui.button("Open log").clicked() { acts.push(Act::Open(s(&self.win64().join("GML").join("LogOutput.log")))); }
        });
        let f = self.log_filter.to_lowercase();
        let problem = |l: &str| ["[warning", "[error", "[fatal"].iter().any(|p| l.starts_with(p)) || l.contains("exception") || l.contains("fail");
        let shown: Vec<&String> = self.log.iter().filter(|l| {
            let low = l.to_lowercase();
            (!self.log_problems || problem(&low)) && low.contains(&f)
        }).collect();
        let height = ui.text_style_height(&egui::TextStyle::Monospace);
        egui::ScrollArea::both().auto_shrink(false).stick_to_bottom(self.log_follow).show_rows(ui, height, shown.len(), |ui, range| {
            for line in &shown[range] { ui.add(egui::Label::new(RichText::new(line.as_str()).monospace()).extend()); }
        });
    }

    fn settings_tab(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        theme::title(ui, "Settings");
        ui.label(if self.has_game() { self.s.game_dir.clone() } else { "Game folder not set".into() });
        ui.horizontal(|ui| {
            if ui.button("Browse…").clicked() { acts.push(Act::Browse); }
            if ui.button("Find through Steam").clicked() { acts.push(Act::Find); }
        });
        ui.separator();
        let mut changed = ui.checkbox(&mut self.s.auto_update, "Update the loader and mods at start").changed();
        changed |= ui.checkbox(&mut self.s.close_on_play, "Close when the game starts").changed();
        let pre = ui.checkbox(&mut self.s.prereleases, "Include pre-releases").changed();
        if changed || pre { self.save(); }
        if pre { acts.push(Act::Check); }
        ui.label("Catalog URL or file (empty = official)");
        if ui.text_edit_singleline(&mut self.catalog_url).lost_focus() && self.catalog_url.trim() != self.s.catalog_url {
            self.s.catalog_url = self.catalog_url.trim().into();
            self.save();
            acts.push(Act::Check);
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Reinstall GML").clicked() { acts.push(Act::InstallLoader); }
            if ui.add_enabled(self.loader.installed, egui::Button::new("Uninstall GML")).clicked() { acts.push(Act::Uninstall); }
            if ui.button("Clear update cache").clicked() { net::clear_cache(); self.status("Update cache cleared."); }
        });
        ui.weak(format!("GML Manager {VERSION} (Rust)"));
    }

    fn editor_window(&mut self, ctx: &egui::Context) {
        let Some((title, cfg)) = &mut self.editor else { return };
        let (mut open, mut save, mut cancel) = (true, false, false);
        egui::Window::new(format!("{title} settings")).open(&mut open).collapsible(false).default_width(560.0).show(ctx, |ui| {
            ui.weak("Changes apply the next time the game starts.");
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                let mut section = String::new();
                if cfg.entries.is_empty() { ui.label("This mod has no settings."); }
                for (i, e) in cfg.entries.iter_mut().enumerate() {
                    if e.section != section { section = e.section.clone(); ui.colored_label(ACCENT, &section); }
                    ui.horizontal(|ui| {
                        ui.strong(&e.key);
                        if e.kind.eq_ignore_ascii_case("boolean") {
                            let mut on = eq(&e.value, "true");
                            if ui.checkbox(&mut on, "").changed() { e.value = on.to_string(); }
                        } else if !e.choices.is_empty() {
                            egui::ComboBox::from_id_salt(i).selected_text(e.value.clone()).show_ui(ui, |ui| {
                                for c in &e.choices { ui.selectable_value(&mut e.value, c.clone(), c); }
                            });
                        } else {
                            ui.text_edit_singleline(&mut e.value);
                        }
                        if let Some(d) = &e.default { if ui.button("↺").on_hover_text(format!("Back to {d}")).clicked() { e.value = d.clone(); } }
                    });
                    if !e.description.is_empty() { ui.weak(&e.description); }
                }
            });
            ui.horizontal(|ui| { save = ui.button("Save").clicked(); cancel = ui.button("Cancel").clicked(); });
        });
        if save {
            match cfg.save() { Ok(()) => { self.editor = None; self.status("Settings saved."); } Err(e) => alert("Settings", &e) }
        } else if cancel || !open {
            self.editor = None;
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll();
        if self.tick.elapsed() >= Duration::from_secs(1) {
            self.tick = Instant::now();
            let running = game::is_running(&mut self.sys);
            if running != self.running {
                self.running = running;
                if !running { self.refresh(); }
            }
            if self.tab == Tab::Developer { self.read_log(); }
        }
        ctx.request_repaint_after(Duration::from_secs(1));
        if self.close_at.is_some_and(|t| Instant::now() >= t) { ctx.send_viewport_cmd(egui::ViewportCommand::Close); }

        let mut acts = vec![];
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if !dropped.is_empty() { acts.push(Act::Files(dropped)); }

        egui::TopBottomPanel::top("head").frame(theme::bar(PANEL, 18, 10)).show(ctx, |ui| self.header(ui, &mut acts));
        egui::TopBottomPanel::bottom("status").frame(theme::bar(PANEL, 18, 6)).show(ctx, |ui| {
            if let Some(j) = &self.job {
                let v = f32::from_bits(j.progress.load(Relaxed));
                ui.add(egui::ProgressBar::new(v).animate(v == 0.0));
            }
            ui.label(dim(&self.status).small());
        });
        egui::SidePanel::left("rail").resizable(false).exact_width(150.0).frame(theme::bar(RAIL, 8, 12)).show(ctx, |ui| self.rail(ui, &mut acts));
        egui::CentralPanel::default().frame(theme::bar(BG, 22, 16)).show(ctx, |ui| match self.tab {
            Tab::Mods => self.mods_tab(ui, &mut acts),
            Tab::Browse => self.browse_tab(ui, &mut acts),
            Tab::Forge => self.forge_tab(ui, &mut acts),
            Tab::Developer => self.developer_tab(ui, &mut acts),
            Tab::Settings => self.settings_tab(ui, &mut acts),
        });
        self.editor_window(ctx);
        for a in acts { self.apply(a); }
    }
}
