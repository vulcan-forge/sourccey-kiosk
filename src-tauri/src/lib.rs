pub fn run() {
    // Hardware and camera initialization belong to the independent robot service.
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("failed to run Sourccey Kiosk");
}
