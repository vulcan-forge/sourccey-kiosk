//! Linux touchscreen only. Restart with SOURCCEY_WEBKIT_PROFILE=stock for
//! baseline measurements or rollback. The "software" profile selects its renderer
//! in main before GTK starts, then uses the same settings as "lean".

fn use_lean_profile(profile: Option<&str>, debug: bool) -> bool {
    match profile {
        None => !debug,
        Some("lean" | "software") => true,
        Some(_) => false,
    }
}

#[cfg(target_os = "linux")]
pub(super) fn configure(app: &tauri::App) {
    use tauri::Manager;
    use webkit2gtk::{CacheModel, SettingsExt, WebContextExt, WebViewExt};

    let profile = std::env::var("SOURCCEY_WEBKIT_PROFILE").ok();
    if !use_lean_profile(profile.as_deref(), cfg!(debug_assertions)) {
        return;
    }
    let Some(window) = app.get_webview_window("main") else {
        eprintln!("WebKit profile skipped: no main window");
        return;
    };
    if let Err(error) = window.with_webview(|host| {
        let view = host.inner();
        let (Some(context), Some(settings)) = (view.context(), view.settings()) else {
            eprintln!("WebKit profile skipped: missing context or settings");
            return;
        };
        // This context hosts a single bundled app. Do not retain resources
        // for general browsing or suspended pages for back/forward navigation.
        context.set_cache_model(CacheModel::DocumentViewer);
        settings.set_enable_page_cache(false);

        // Camera previews use JPEG images and audio runs in the native host.
        // Keep the renderer chosen at startup for the life of this WebView.
        settings.set_enable_webgl(false);
        settings.set_enable_webaudio(false);
        settings.set_enable_media(false);
    }) {
        eprintln!("WebKit profile skipped: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::use_lean_profile;

    #[test]
    fn lean_by_default_only_for_release() {
        assert!(use_lean_profile(None, false));
        assert!(!use_lean_profile(None, true));
    }

    #[test]
    fn stock_restores_wry_defaults_and_unknown_values_fail_open() {
        for debug in [true, false] {
            assert!(use_lean_profile(Some("lean"), debug));
            assert!(use_lean_profile(Some("software"), debug));
            assert!(!use_lean_profile(Some("stock"), debug));
            assert!(!use_lean_profile(Some("typo"), debug));
        }
    }
}
