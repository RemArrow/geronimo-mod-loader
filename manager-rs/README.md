# GML Manager (Rust)

A port of `../manager` (C#/WPF) using egui. It reads and writes the same `manager.json` and `settings.json`.

Build on Windows: `cargo build --release` -> `target\release\GMLManager.exe`.
Tests: `cargo test`. Set `GML_TEST_DLL` to a DLL exporting `GML_PluginMetadata` to run the plugin test.

Not ported: manager self-update, the New plugin project dialog, Forge thumbnails, regex (`^...`) catalog
asset patterns, and the exe icon, manifest and version resource. It also looks different from the WPF theme.
