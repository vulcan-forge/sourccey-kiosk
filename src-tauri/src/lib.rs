mod display;
mod station;
mod system;
use tauri::Manager;
mod ui_session;
mod updates;
#[cfg(any(target_os = "linux", test))]
mod webkit;

pub fn run() {
    // The user service runs this fixed helper after normal exit or a crash.
    // It restores only display backlights, without starting a WebView or host.
    if std::env::args().skip(1).eq(["--restore-screen"]) {
        if let Err(error) = display::DisplayPower::default().set(false) {
            eprintln!("Screen brightness recovery: {error}");
            std::process::exit(1);
        }
        return;
    }
    let _ui_lease = match ui_session::acquire() {
        Ok(lease) => lease,
        Err(error) => {
            eprintln!("Sourccey UI: {error}");
            std::process::exit(1);
        }
    };
    // Hardware and camera initialization belong to the independent robot service.
    let builder = tauri::Builder::default();
    #[cfg(target_os = "linux")]
    let builder = builder.setup(|app| {
        webkit::configure(app);
        Ok(())
    });
    builder
        .manage(display::DisplayPower::default())
        .invoke_handler(tauri::generate_handler![
            station::station,
            display::set_screen_idle,
            updates::get_update_status,
            updates::check_for_update,
            updates::install_update,
            updates::repair_robot_runtime,
            updates::reinstall_kiosk,
        ])
        .on_page_load(|webview, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Finished {
                updates::report_loaded_page();
                let display = webview.state::<display::DisplayPower>().inner().clone();
                tauri::async_runtime::spawn_blocking(move || {
                    if let Err(error) = display.set(false) {
                        eprintln!("Screen brightness recovery: {error}");
                    }
                });
            }
        })
        .build(tauri::generate_context!())
        .expect("failed to build Sourccey Kiosk")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                if let Err(error) = app.state::<display::DisplayPower>().set(false) {
                    eprintln!("Screen brightness recovery: {error}");
                }
            }
        });
}
