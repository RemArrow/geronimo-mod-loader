//! %LOCALAPPDATA%\GMLManager\settings.json (GMLMANAGER_HOME overrides the folder).
use crate::{install::text, util::*};
use serde_json::{json, Value};
use std::{fs, io::Write, path::PathBuf};

pub fn dir() -> PathBuf {
    std::env::var_os("GMLMANAGER_HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("GMLManager"))
}

#[derive(Clone)]
pub struct Settings {
    pub game_dir: String, pub auto_update: bool, pub update_self: bool, pub prereleases: bool,
    pub catalog_url: String, pub launch_args: String, pub close_on_play: bool,
}

impl Settings {
    pub fn load() -> Self {
        let v: Value = fs::read_to_string(dir().join("settings.json")).ok()
            .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default();
        let flag = |k: &str, d: bool| v[k].as_bool().unwrap_or(d);
        Settings {
            game_dir: text(&v, "gameDir"), auto_update: flag("autoUpdate", true), update_self: flag("updateSelf", true),
            prereleases: flag("prereleases", false), catalog_url: text(&v, "catalogUrl"),
            launch_args: text(&v, "launchArgs"), close_on_play: flag("closeOnPlay", false),
        }
    }
    pub fn save(&self) -> Res<()> {
        let v = json!({ "gameDir": self.game_dir, "autoUpdate": self.auto_update, "updateSelf": self.update_self,
            "prereleases": self.prereleases, "catalogUrl": self.catalog_url, "launchArgs": self.launch_args, "closeOnPlay": self.close_on_play });
        fs::create_dir_all(dir()).ctx("settings folder")?;
        fs::write(dir().join("settings.json"), serde_json::to_string_pretty(&v).ctx("settings")?).ctx("settings.json")
    }
}

pub fn log(line: &str) {
    let _ = fs::create_dir_all(dir());
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(dir().join("manager.log")) {
        let _ = write!(f, "{} {line}\r\n", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    }
}
