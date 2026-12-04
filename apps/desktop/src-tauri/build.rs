fn main() {
    let manifest = tauri_build::AppManifest::new().commands(&[
        "open_terminal_with_command",
        "open_flatpak_ca_install_terminal",
        "is_flatpak",
        "pick_config_file_open",
        "pick_config_file_save",
        "copy_license_code",
        "check_portable_update",
        "install_portable_update",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("failed to build Tauri application")
}
