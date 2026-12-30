use crate::{cfg::Cfg, install, plugin, util::*};
use std::{fs, io::{Cursor, Write}, path::PathBuf};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gmlm-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    let win64 = d.join("Geronimo").join("Binaries").join("Win64");
    fs::create_dir_all(&win64).unwrap();
    win64
}

fn zip_of(files: &[(&str, &[u8])]) -> Cursor<Vec<u8>> {
    let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
    for (n, b) in files {
        z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b).unwrap();
    }
    let mut c = z.finish().unwrap();
    c.set_position(0);
    c
}

#[test]
fn versions_and_names() {
    assert!(cmp_version("v1.2.10", "1.2.9").is_gt());
    assert!(cmp_version("1.2", "1.2.0").is_eq());
    assert_eq!(safe_name("MyMod-1.2.0"), "MyMod");
    assert_eq!(safe_name("MP7"), "MP7");
}

#[test]
fn zip_layout_config_and_traversal() {
    let w = temp("zip");
    let r = install::zip(&w, zip_of(&[("Mod-1.0/GML/config/a.cfg", b"new"), ("Mod-1.0/GML/plugins/A/x.txt", b"x")]), "Mod").unwrap();
    assert_eq!(r.files, ["GML\\config\\a.cfg", "GML\\plugins\\A\\x.txt"]);
    install::zip(&w, zip_of(&[("GML/config/a.cfg", b"other")]), "Mod").unwrap();
    assert_eq!(fs::read(safe_join(&w, "GML\\config\\a.cfg").unwrap()).unwrap(), b"new");
    install::zip(&w, zip_of(&[("x.txt", b"x"), ("y.txt", b"y")]), "Loose-2.0").unwrap();
    assert!(safe_join(&w, "GML\\plugins\\Loose\\y.txt").unwrap().is_file());
    assert!(install::zip(&w, zip_of(&[("../evil", b"x")]), "Bad").is_err());
}

#[test]
fn loader_switch_and_uninstall() {
    let w = temp("loader");
    install::zip(&w, zip_of(&[("version.dll", b"d"), ("GML/core/GML.dll", b"d")]), "GML").unwrap();
    install::set_loader_enabled(&w, false).unwrap();
    let st = install::loader_state(&w);
    assert!(st.installed && !st.enabled);
    install::uninstall_loader(&w).unwrap();
    assert!(!install::loader_state(&w).installed);
}

#[test]
fn cfg_round_trip() {
    let p = temp("cfg").join("t.cfg");
    let body = "## Settings file was created by plugin X v1\n\n[A]\n\n## Does it\n# Setting type: Boolean\n# Default value: true\nOn=true\nKeep =  1\n";
    fs::write(&p, body).unwrap();
    let mut c = Cfg::load(&p).unwrap();
    assert_eq!(c.entries[0].description, "Does it");
    c.entries[0].value = "false".into();
    c.save().unwrap();
    assert_eq!(fs::read_to_string(&p).unwrap(), body.replace("On=true", "On = false"));
}

#[test]
fn rejects_non_plugins() {
    assert!(plugin::parse(b"MZ", "a.dll".as_ref()).is_none());
    let mut junk = vec![0xFFu8; 4096];
    junk[..2].copy_from_slice(b"MZ");
    assert!(plugin::parse(&junk, "a.dll".as_ref()).is_none());
}

/// Set GML_TEST_DLL to a plugin built from include/GML/GML.h (see README) to run this.
#[test]
fn real_plugin_install_commit_toggle() {
    let Some(dll) = std::env::var_os("GML_TEST_DLL") else { return };
    let w = temp("plugin");
    let bytes = fs::read(dll).unwrap();
    let r = install::zip(&w, zip_of(&[("GML/plugins/Test/Test.dll", &bytes)]), "Test").unwrap();
    let p = r.plugins[0].clone();
    assert_eq!((p.guid.as_str(), p.name.as_str(), p.version.as_str(), p.api_version), ("com.test.plugin", "Test Plugin", "1.2.3", 2));
    assert_eq!((p.deps[0].guid.as_str(), p.deps[0].min_version.as_str()), ("com.test.dep", "2.0.0"));
    assert_eq!(p.incompatible, ["com.test.bad"]);
    install::commit(&w, &r, Some("a/b"), Some("1.2.3"), false).unwrap();
    assert_eq!(install::Manifest::load(&w).get("com.test.plugin").unwrap().files, ["GML\\plugins\\Test\\Test.dll"]);
    install::set_enabled(&w, &p, false).unwrap();
    assert!(plugin::scan(&w)[0].disabled);
    install::set_enabled(&w, &p, true).unwrap();
    assert!(!plugin::scan(&w)[0].disabled);
}
