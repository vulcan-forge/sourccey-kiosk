mod station;
mod updates;

pub fn run() {
    // Hardware and camera initialization belong to the independent robot service.
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            station::station,
            updates::get_update_status,
            updates::check_for_update,
            updates::install_update,
            updates::repair_robot_runtime,
            updates::reinstall_kiosk,
        ])
        .on_page_load(|_, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Finished {
                updates::report_loaded_page();
            }
        })
        .run(tauri::generate_context!())
        .expect("failed to run Sourccey Kiosk");
}
