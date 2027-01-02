//! Mirrors the kiosk's app-header, side-nav and welcome-panel at 1024 × 600.
use crate::ui::*;

pub const CSS: &str = include_str!("home.css");
const MUTED: &str = "#a6afbd";
const ACCENT: &str = "#fdba74";

fn reading(key: &str, fallback: &str, class: &str) -> W {
    let text = label(fallback, class);
    xalign(text, 0.);
    bind(text, key);
    text
}

pub fn battery_color(percent: Option<u8>) -> &'static str {
    match percent {
        Some(61..=100) => "#34d399",
        Some(21..=60) => "#ffffff",
        Some(11..=20) => "#facc15",
        Some(0..=10) => "#f87171",
        _ => MUTED,
    }
}

pub fn battery_svg(percent: Option<u8>, charging: bool) -> String {
    let color = battery_color(percent);
    let mut parts = match percent {
        Some(value @ 1..=100) => {
            // Clip a full-width cell so the right edge moves linearly, even near zero.
            let width = 18. * f64::from(value) / 100.;
            format!(r#"<rect x="3.5" y="5.5" width="{width}" height="9" clip-path="url(#cell)"/>"#)
        }
        Some(0) => String::new(),
        _ => r#"<path d="M9 10h7" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#
            .into(),
    };
    if charging {
        parts.push_str(r##"<path d="M14 1 7 11h5l-1 8 7-11h-5Z" fill="white" stroke="#0f172a" stroke-width="1.3" stroke-linejoin="round"/>"##);
    }
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="20" viewBox="0 0 28 20" color="{color}" fill="{color}">
        <defs><clipPath id="cell"><rect x="3.5" y="5.5" width="18" height="9" rx="1"/></clipPath></defs>
        <rect x="1" y="3" width="23" height="14" rx="3" fill="none" stroke="{color}" stroke-width="1.8"/>
        <rect x="25.5" y="7" width="2" height="6" rx="1"/>{parts}</svg>"#
    )
}

fn battery(key: &str) -> W {
    let widget = image(battery_svg(None, false).as_bytes(), 24, 20);
    register(widget, key);
    widget
}

fn status(action: &str, symbol: W, title: W, subtitle: W) -> W {
    let content = row(9, "");
    align(content, 0, 3);
    add(content, symbol);
    let lines = col(2, "");
    expand(lines, true, false);
    ellipsize(subtitle);
    add(lines, title);
    add(lines, subtitle);
    add(content, lines);
    let control = button(content, "home-status", action);
    // The expandable text column mustn't make the whole header button stretch.
    expand(control, false, false);
    align(control, 0, 3);
    size(
        control,
        if std::env::args().any(|s| s == "--compact") {
            146
        } else {
            176
        },
        44,
    );
    control
}

fn header() -> W {
    let bar = row(8, "home-bar");
    size(bar, -1, 64);
    add(bar, button(logo(40), "wordmark", "home"));
    let brand = label("", "home-brand");
    // Pango text spans preserve the wordmark's warm gradient without a web view.
    let colors = [
        "#f8746b", "#f97b5e", "#fa8450", "#fb8d42", "#fb9b36", "#fbaa2c", "#fbb920", "#fbc71a",
    ];
    let wordmark: String = "Sourccey"
        .chars()
        .zip(colors)
        .map(|(ch, color)| format!("<span foreground='{color}'>{ch}</span>"))
        .collect();
    markup(brand, &wordmark);
    xalign(brand, 0.);
    expand(brand, true, false);
    margin(brand, 0, 0, 4, 0);
    let word = button(brand, "wordmark", "home");
    expand(word, true, false);
    add(bar, word);

    let device_title = row(0, "");
    add(device_title, label("Device", "home-status-title"));
    add(device_title, reading("home-temp", "", "home-status-temp"));
    let device = status(
        "device",
        icon("chip", 20, ACCENT),
        device_title,
        reading("home-usage", "CPU — · RAM —", "home-status-detail"),
    );
    let level = reading("home-battery", "Loading…", "home-status-detail");
    register(level, "home-battery-level");
    let pack = status(
        "battery",
        battery("battery-icon"),
        reading("home-battery-title", "Battery", "home-status-title"),
        level,
    );
    let network_title = label("Network", "home-status-title");
    xalign(network_title, 0.);
    let network = status(
        "network",
        icon("network", 20, "#f3ecdf"),
        network_title,
        reading("home-network", "Status unavailable", "home-status-detail"),
    );
    for (key, widget) in [
        ("home-device", device),
        ("home-battery-button", pack),
        ("home-network-button", network),
    ] {
        register(widget, key);
        add(bar, widget);
    }
    bar
}

fn sidebar() -> W {
    let nav = col(0, "home-nav");
    size(
        nav,
        if std::env::args().any(|s| s == "--compact") {
            140
        } else {
            176
        },
        -1,
    );
    for (key, text) in [
        ("home", "Home"),
        ("robot", "Robot"),
        ("settings", "Settings"),
    ] {
        if key == "settings" {
            let spacer = col(0, "");
            expand(spacer, false, true);
            add(nav, spacer);
        }
        let line = row(10, "");
        align(line, 1, 3);
        let selected = key == "home";
        add(line, icon(key, 20, if selected { ACCENT } else { MUTED }));
        add(line, label(text, "home-nav-title"));
        let class = if selected {
            "home-link home-current"
        } else {
            "home-link"
        };
        let link = button(line, class, key);
        register(link, &format!("nav-{key}"));
        size(link, -1, 56);
        add(nav, link);
    }
    nav
}

fn heading() -> W {
    let heading = row(16, "");
    let intro = col(6, "");
    expand(intro, true, false);
    let title = label("Welcome back.", "home-welcome");
    let subtitle = label("Here's how Sourccey is doing today.", "home-subtitle");
    xalign(title, 0.);
    xalign(subtitle, 0.);
    size(title, -1, 29);
    size(subtitle, -1, 21);
    add(intro, title);
    add(intro, subtitle);
    add(heading, intro);
    let pair = button(label("Pair robot", "home-pair-title"), "home-pair", "pair");
    size(pair, 97, 45);
    align(pair, 2, 3);
    margin(pair, 0, 6, 0, 0);
    let update = button(
        label("Update available", "home-pair-title"),
        "home-pair",
        "setup",
    );
    register(update, "home-update");
    visible(update, false);
    align(update, 2, 3);
    add(heading, update);
    add(heading, pair);
    heading
}

fn tile(action: &str, symbol: W, title: W, value: W) -> W {
    let content = row(8, "");
    align(content, 0, 3);
    let lines = col(8, "");
    expand(lines, true, false);
    let caption = row(8, "");
    add(caption, symbol);
    ellipsize(title);
    add(caption, title);
    add(lines, caption);
    ellipsize(value);
    add(lines, value);
    add(content, lines);
    add(content, icon("arrow", 20, "#748093"));
    let control = button(content, "home-tile", action);
    size(control, -1, 92);
    control
}

fn tiles() -> W {
    let cards = row(12, "");
    homogeneous(cards);
    margin(cards, 16, 0, 12, 0);
    let level = reading("home-battery", "Loading…", "home-value home-battery-value");
    register(level, "home-tile-battery-level");
    add(
        cards,
        tile(
            "battery",
            battery("tile-battery-icon"),
            reading("home-battery-tile-title", "Battery Life", "home-caption"),
            level,
        ),
    );
    add(
        cards,
        tile(
            "device",
            icon("temperature", 20, "#fb923c"),
            label("Device stats", "home-caption"),
            reading("home-tile-temp", "Unavailable", "home-value"),
        ),
    );
    add(
        cards,
        tile(
            "network",
            icon("ethernet", 20, ACCENT),
            label("Network", "home-caption"),
            reading("home-network", "Unavailable", "home-address"),
        ),
    );
    cards
}

// The dashboard only displays observed device states. Unknown dots stay gray.
pub const HARDWARE: [(&str, &str, &str); 22] = [
    ("left_shoulder_pan", "Left shoulder pan", "robot"),
    ("left_shoulder_lift", "Left shoulder lift", "robot"),
    ("left_elbow_flex", "Left elbow flex", "robot"),
    ("left_wrist_flex", "Left wrist flex", "robot"),
    ("left_wrist_roll", "Left wrist roll", "robot"),
    ("left_gripper", "Left gripper", "robot"),
    ("right_shoulder_pan", "Right shoulder pan", "robot"),
    ("right_shoulder_lift", "Right shoulder lift", "robot"),
    ("right_elbow_flex", "Right elbow flex", "robot"),
    ("right_wrist_flex", "Right wrist flex", "robot"),
    ("right_wrist_roll", "Right wrist roll", "robot"),
    ("right_gripper", "Right gripper", "robot"),
    ("front_left", "Front left camera", "camera"),
    ("front_bottom", "Front bottom camera", "camera"),
    ("front_right", "Front right camera", "camera"),
    ("wrist_left", "Left wrist camera", "camera"),
    ("wrist_right", "Right wrist camera", "camera"),
    ("speaker", "Speakers", "speaker"),
    ("microphone", "Microphone", "microphone"),
    ("imu", "IMU", "chip"),
    ("lidar", "LiDAR", "lidar"),
    ("battery", "Battery", "battery"),
];

fn hardware_grid() -> W {
    let grid = col(6, "home-grid");
    for group in HARDWARE.chunks(3) {
        let line = row(6, "");
        homogeneous(line);
        for &(key, name, symbol) in group {
            let entry = row(8, "home-entry");
            size(entry, -1, 44);
            if key == "battery" {
                let cell = image(battery_svg(None, false).as_bytes(), 16, 14);
                register(cell, "hardware-battery-icon");
                add(entry, cell);
            } else {
                add(entry, icon(symbol, 16, MUTED));
            }
            let text = label(name, "home-part");
            xalign(text, 0.);
            expand(text, true, false);
            ellipsize(text);
            add(entry, text);
            let dot = label("●", "home-dot");
            register(dot, &format!("hw-{key}"));
            add(entry, dot);
            add(line, button(entry, "wordmark", &format!("hw-{key}")));
        }
        for _ in group.len()..3 {
            add(line, col(0, ""));
        }
        add(grid, line);
    }
    add(
        grid,
        label(
            "Tap a device for details. Yellow means connected but off.",
            "home-count",
        ),
    );
    register(grid, "hardware-grid");
    visible(grid, false);
    grid
}

fn hardware() -> W {
    let area = col(0, "home-hardware");
    let summary = row(0, "");
    let caret = label("▸", "home-caret");
    register(caret, "hardware-caret");
    size(caret, 24, -1);
    add(summary, caret);
    let title = label("Hardware connections", "home-hardware-title");
    margin(title, 0, 13, 0, 8);
    add(summary, title);
    let connected = reading("home-connections", "0/22 connected", "home-count");
    expand(connected, true, false);
    ellipsize(connected);
    add(summary, connected);
    let refresh = button(icon("refresh", 20, MUTED), "home-refresh", "refresh");
    size(refresh, 44, 44);
    align(refresh, 2, 3);
    let line = row(12, "");
    margin(line, 6, 12, 6, 12);
    let toggle = button(summary, "home-toggle", "hardware");
    expand(toggle, true, false);
    register(toggle, "home-hardware");
    add(line, toggle);
    add(line, refresh);
    add(area, line);
    add(area, hardware_grid());
    area
}

pub fn build() -> W {
    let root = col(0, "home-root");
    add(root, header());
    let body = row(0, "");
    expand(body, true, true);
    register(body, "body");
    let nav = sidebar();
    register(nav, "main-nav");
    add(body, nav);
    let page = col(20, "home-page");
    let panel = col(0, "home-panel");
    add(panel, heading());
    add(panel, tiles());
    add(panel, hardware());
    add(page, panel);
    let warning = button(
        label(
            "Secure your robot     Still using the default SSH password? Change it here.     →",
            "home-pair-title",
        ),
        "password-warning",
        "settings",
    );
    register(warning, "password-warning");
    visible(warning, false);
    add(page, warning);
    let version = label(&format!("Firmware v{}", crate::version()), "home-version");
    expand(version, true, true);
    align(version, 2, 2);
    add(page, version);
    let viewport = scroll(page, "");
    expand(viewport, true, true);
    register(viewport, "home-viewport");
    add(body, viewport);
    add(root, body);
    root
}

#[cfg(test)]
mod battery_tests {
    use super::*;

    #[test]
    fn colors_follow_displayed_percentage() {
        for (range, color) in [
            (0..=10, "#f87171"),
            (11..=20, "#facc15"),
            (21..=60, "#ffffff"),
            (61..=100, "#34d399"),
        ] {
            for level in range {
                assert_eq!(battery_color(Some(level)), color);
            }
        }
        assert_eq!(battery_color(None), MUTED);
        assert_eq!(battery_color(Some(101)), MUTED);
    }

    #[test]
    fn charge_drains_to_empty_and_unknown_is_distinct() {
        for (percent, width) in [(1, "0.18"), (10, "1.8"), (50, "9"), (100, "18")] {
            let svg = battery_svg(Some(percent), false);
            assert!(svg.contains(&format!(r#"width="{width}" height="9" clip-path="#)));
        }
        for level in [Some(0), None, Some(101)] {
            assert!(!battery_svg(level, false).contains("clip-path="));
        }
        assert!(battery_svg(None, false).contains("M9 10h7"));
        assert!(!battery_svg(Some(0), false).contains("M9 10h7"));
        assert!(battery_svg(Some(15), true).contains("stroke-linejoin"));
    }
}
