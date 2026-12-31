//! Read-only counterparts of the three Home status dialogs. All values are
//! supplied by the same sampler as the navbar; dialogs never poll hardware.
use crate::ui::*;

pub const CSS: &str = include_str!("panels.css");

const TEXT: &str = "#f3ecdf";
const ORANGE: &str = "#fb923c";
const MUTED: &str = "#a6afbd";

pub fn build(panel: &str) -> W {
    let (title, body, width) = match panel {
        "device" => ("Device performance", device(), 520),
        "battery" => ("Battery Information", battery(), 520),
        "network" => ("Network Settings", network(), 640),
        _ => unreachable!("unknown status dialog"),
    };
    let dialog = col(0, "status-dialog");
    size(dialog, width, -1);
    let header = row(16, "status-header");
    let heading = label(title, "status-title");
    expand(heading, true, false);
    xalign(heading, 0.0);
    add(header, heading);
    let close = button(icon("close", 20, TEXT), "status-close", "close");
    size(close, 44, 44);
    add(header, close);
    add(dialog, header);
    add(dialog, body);
    dialog
}

fn reading(key: &str, classes: &str) -> W {
    let value = label("Unavailable", classes);
    bind(value, key);
    value
}

fn pair(title: &str, value: W, classes: &str) -> W {
    let line = row(4, classes);
    let name = label(title, "status-key");
    xalign(name, 0.0);
    expand(name, true, false);
    add(line, name);
    xalign(value, 1.0);
    add(line, value);
    line
}

fn cooling(symbol: &str, title: &str, key: &str) -> W {
    let tile = row(10, "cooling-card");
    size(tile, 235, -1);
    let glyph = icon(symbol, 20, ORANGE);
    align(glyph, 1, 1);
    add(tile, glyph);
    let content = col(0, "");
    let name = label(title, "status-caption");
    xalign(name, 0.0);
    add(content, name);
    let data = reading(key, "cooling-value");
    xalign(data, 0.0);
    add(content, data);
    if key == "temperature" {
        let limit = label("", "status-caption");
        xalign(limit, 0.0);
        bind(limit, "critical");
        add(content, limit);
    }
    add(tile, content);
    tile
}

fn meter(title: &str, key: &str) -> W {
    let group = col(5, "");
    add(
        group,
        pair(title, reading(key, "meter-value"), "meter-line"),
    );
    add(group, bar(key, "device-gauge"));
    group
}

fn device() -> W {
    let content = col(16, "status-body");
    let cooling_row = row(8, "");
    add(
        cooling_row,
        cooling("temperature", "CPU temperature", "temperature"),
    );
    add(cooling_row, cooling("chip", "Cooling fan", "fan"));
    add(content, cooling_row);
    let stats = col(12, "");
    add(stats, meter("CPU usage", "cpu"));
    let cores = row(8, "");
    register(cores, "device-cores");
    for i in 0..4 {
        let core = col(0, "");
        size(core, 113 + i % 2, -1);
        let name = label(&format!("Core {i}"), "status-caption");
        let value = reading(&format!("core{i}"), "core-value");
        xalign(name, 0.5);
        xalign(value, 0.5);
        add(core, name);
        add(core, value);
        add(cores, core);
    }
    add(stats, cores);
    for (title, key) in [
        ("CPU clock", "clock"),
        ("RAM", "ram"),
        ("Swap", "swap"),
        ("Storage", "storage"),
    ] {
        add(stats, meter(title, key));
    }
    add(
        stats,
        pair(
            "Load · 1, 5, 15 min",
            reading("load", "status-caption"),
            "load-line",
        ),
    );
    add(content, stats);
    let viewport = scroll(content, "device-scroll");
    register(viewport, "device-scroll");
    let compact = std::env::args().any(|s| s == "--compact");
    scroll_limit(viewport, if compact { 372 } else { 456 });
    viewport
}

fn battery() -> W {
    let content = col(10, "status-body");
    let overview = row(12, "");
    let glyph = image(
        crate::home::battery_svg(None, false, MUTED).as_bytes(),
        42,
        34,
    );
    register(glyph, "panel-battery-icon");
    add(overview, glyph);
    let charge = reading("battery", "charge-value");
    register(charge, "panel-battery-level");
    xalign(charge, 0.0);
    expand(charge, true, false);
    add(overview, charge);
    add(overview, reading("battery_status", "charge-state"));
    add(content, overview);
    let note = label("Waiting for fresh battery readings.", "connection-note");
    xalign(note, 0.);
    bind(note, "battery-note");
    register(note, "battery-note");
    add(content, note);
    let values = col(0, "");
    for (title, key) in [("Voltage", "voltage"), ("Current", "current")] {
        let line = pair(title, reading(key, "charge-reading"), "charge-line");
        register(line, key);
        visible(line, false);
        add(values, line);
    }
    // Same nominal pack rating as battery.tsx, never a charge estimate.
    add(
        values,
        pair(
            "Rated capacity",
            label("10 Ah · 128 Wh", "charge-reading"),
            "charge-line",
        ),
    );
    add(content, values);
    content
}

fn network() -> W {
    let content = col(8, "status-body");
    let connection = row(12, "connection-card");
    add(connection, icon("network", 20, TEXT));
    let summary = col(0, "");
    let name = reading("network", "connection-name");
    xalign(name, 0.0);
    ellipsize(name);
    let address = reading("ip", "status-caption");
    xalign(address, 0.0);
    ellipsize(address);
    add(summary, name);
    add(summary, address);
    expand(summary, true, false);
    add(connection, summary);
    add(connection, icon("lock", 20, MUTED));
    add(connection, label("Read only", "status-caption"));
    add(content, connection);
    let note = label(
        "Use the installed kiosk to change network settings.",
        "connection-note",
    );
    xalign(note, 0.0);
    add(content, note);
    content
}
