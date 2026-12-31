#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // WebKit chooses its renderer when the first WebView is created, before
    // Tauri's setup callback. Changing acceleration there can leave a blank
    // window. Set this only at single-threaded startup, before GTK or Tauri.
    #[cfg(target_os = "linux")]
    if std::env::var("SOURCCEY_WEBKIT_PROFILE").as_deref() == Ok("software")
        && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none()
    {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
    sourccey_kiosk_lib::run()
}
