fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "station",
            "set_screen_idle",
            "get_update_status",
            "check_for_update",
            "install_update",
            "repair_robot_runtime",
            "reinstall_kiosk",
        ]),
    ))
    .expect("failed to generate kiosk permissions");
}
