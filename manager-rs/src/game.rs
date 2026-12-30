//! Finds Geronimo through Steam, launches it, and reads file version resources.
use crate::util::*;
use std::{fs, path::{Path, PathBuf}, process::Command};

pub const APP_ID: &str = "2019620";
const EXE: &str = "Geronimo-Win64-Shipping.exe";

pub fn is_game_dir(dir: &Path) -> bool { dir.join(EXE).is_file() }

/// Accepts the game's root, its Geronimo folder, or Binaries\Win64 itself.
pub fn normalize(dir: &Path) -> Option<PathBuf> {
    [dir.to_path_buf(), dir.join("Binaries").join("Win64"), dir.join("Geronimo").join("Binaries").join("Win64")]
        .into_iter().chain(dir.parent().map(Path::to_path_buf)).find(|d| is_game_dir(d))
}

/// The value of every `"key"  "value"` line in a Steam .vdf / .acf file.
fn vdf_values(text: &str, key: &str) -> Vec<String> {
    let wanted = format!("\"{key}\"");
    text.lines().filter_map(|l| l.trim().strip_prefix(&wanted)?.split('"').nth(1).map(|v| v.replace("\\\\", "\\"))).collect()
}

#[cfg(windows)]
fn registry(machine: bool, key: &str, value: &str) -> Option<String> {
    use winreg::{enums::*, RegKey};
    let root = RegKey::predef(if machine { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER });
    root.open_subkey(key).ok()?.get_value(value).ok()
}
#[cfg(not(windows))]
fn registry(_: bool, _: &str, _: &str) -> Option<String> { None }

pub fn find() -> Option<PathBuf> {
    let roots = [
        registry(false, r"Software\Valve\Steam", "SteamPath"),
        registry(true, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"),
        Some(r"C:\Program Files (x86)\Steam".into()),
    ];
    let mut libs = vec![];
    for root in roots.into_iter().flatten().map(|r| r.replace('/', "\\")) {
        let vdf = fs::read_to_string(Path::new(&root).join("steamapps").join("libraryfolders.vdf")).unwrap_or_default();
        libs.push(root);
        libs.extend(vdf_values(&vdf, "path"));
    }
    libs.iter().find_map(|lib| {
        let apps = Path::new(lib).join("steamapps");
        let acf = fs::read_to_string(apps.join(format!("appmanifest_{APP_ID}.acf"))).unwrap_or_default();
        let install = vdf_values(&acf, "installdir").pop().unwrap_or_else(|| "GERONIMO".into());
        let win64 = apps.join("common").join(install).join("Geronimo").join("Binaries").join("Win64");
        is_game_dir(&win64).then_some(win64)
    })
}

pub fn is_running(sys: &mut sysinfo::System) -> bool {
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    sys.processes().values().any(|p| {
        let n = p.name().to_string_lossy();
        eq(&n, EXE) || eq(&n, "Geronimo.exe")
    })
}

pub fn launch(args: &str) -> Res<()> {
    // arguments only reach the game through steam.exe -applaunch
    if !args.trim().is_empty() {
        if let Some(steam) = registry(false, r"Software\Valve\Steam", "SteamExe").filter(|p| Path::new(p).is_file()) {
            return Command::new(steam).args(["-applaunch", APP_ID]).args(args.split_whitespace()).spawn().map(drop).ctx("steam.exe");
        }
    }
    open(&format!("steam://rungameid/{APP_ID}"))
}

/// Opens a folder, file or URL with the shell.
pub fn open(target: &str) -> Res<()> { Command::new("explorer.exe").arg(target).spawn().map(drop).ctx(target) }

pub fn select_in_explorer(file: &Path) -> Res<()> {
    let mut c = Command::new("explorer.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.raw_arg(format!("/select,\"{}\"", s(file)));
    }
    #[cfg(not(windows))]
    c.arg(file);
    c.spawn().map(drop).ctx("explorer")
}

/// ProductVersion from a DLL's version resource, only if ProductName matches.
#[cfg(windows)]
pub fn product_version(file: &Path, product: &str) -> Option<String> {
    use std::{ffi::c_void, os::windows::ffi::OsStrExt};
    use windows_sys::Win32::Storage::FileSystem::*;
    let wide = |t: &std::ffi::OsStr| t.encode_wide().chain([0]).collect::<Vec<u16>>();
    let path = wide(file.as_os_str());
    unsafe {
        let size = GetFileVersionInfoSizeW(path.as_ptr(), std::ptr::null_mut());
        if size == 0 { return None; }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 { return None; }
        let query = |block: &str| -> Option<(*const u16, u32)> {
            let (mut ptr, mut len) = (std::ptr::null_mut::<c_void>(), 0u32);
            let block = wide(block.as_ref());
            (VerQueryValueW(data.as_ptr().cast(), block.as_ptr(), &mut ptr, &mut len) != 0 && len > 0).then_some((ptr as *const u16, len))
        };
        let (tr, _) = query("\\VarFileInfo\\Translation")?;
        let lang = format!("\\StringFileInfo\\{:04x}{:04x}\\", *tr, *tr.add(1));
        let string = |name: &str| -> Option<String> {
            let (p, len) = query(&format!("{lang}{name}"))?;
            Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, len as usize)).trim_end_matches('\0').to_string())
        };
        (string("ProductName")? == product).then(|| string("ProductVersion"))?
    }
}
#[cfg(not(windows))]
pub fn product_version(_: &Path, _: &str) -> Option<String> { None }
