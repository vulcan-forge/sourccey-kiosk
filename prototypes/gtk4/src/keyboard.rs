//! On-screen typing uses GTK's Editable interface, so password visibility,
//! selection, Unicode positions and field length limits stay with the entry.
use gtk::{glib, prelude::*, Box as Panel, Button, Orientation};
use std::cell::{Cell, OnceCell};
thread_local! {
    static BAR:OnceCell<Panel>=const{OnceCell::new()};
    static SHIFT:Cell<bool>=const{Cell::new(false)};
    static SYMBOLS:Cell<bool>=const{Cell::new(false)};
}
fn focus() -> Option<gtk::Widget> {
    let win = crate::shell::root()
        .root()?
        .downcast::<gtk::Window>()
        .ok()?;
    gtk::prelude::GtkWindowExt::focus(&win)
}
fn field() -> Option<gtk::Editable> {
    focus()?
        .dynamic_cast::<gtk::Editable>()
        .ok()
        .filter(|e| e.is_editable())
}
pub fn active() -> bool {
    field().is_some() || focus().is_some_and(|w| w.is::<gtk::TextView>())
}
pub fn hide() {
    BAR.with(|b| {
        if let Some(bar) = b.get() {
            bar.set_visible(false)
        }
    });
    if let Some(win) = crate::shell::root()
        .root()
        .and_then(|w| w.downcast::<gtk::Window>().ok())
    {
        gtk::prelude::GtkWindowExt::set_focus(&win, None::<&gtk::Widget>);
    }
}
fn type_key(key: &str) {
    let Some(e) = field() else { return };
    match key {
        "Done" => {
            hide();
            return;
        }
        "Shift" => {
            SHIFT.with(|s| s.set(!s.get()));
            draw();
            return;
        }
        "#+" | "ABC" => {
            SYMBOLS.with(|s| s.set(!s.get()));
            draw();
            return;
        }
        _ => {}
    }
    let mut at = e.position();
    if let Some((a, b)) = e.selection_bounds() {
        at = a.min(b);
        e.delete_text(at, a.max(b));
    } else if key == "⌫" && at > 0 {
        e.delete_text(at - 1, at);
        at -= 1
    }
    if key != "⌫" {
        e.insert_text(if key == "Space" { " " } else { key }, &mut at);
    }
    e.set_position(at);
}
fn key(row: &Panel, name: &str) {
    let b = Button::with_label(name);
    b.set_focus_on_click(false);
    b.set_hexpand(true);
    b.connect_clicked(|b| type_key(&b.label().unwrap_or_default()));
    row.append(&b);
}
pub fn height() -> i32 {
    if SYMBOLS.with(Cell::get) {
        270
    } else {
        224
    }
}
fn draw() {
    BAR.with(|bar| {
        let bar = bar.get().unwrap();
        while let Some(c) = bar.first_child() {
            bar.remove(&c)
        }
        let symbols = SYMBOLS.with(Cell::get);
        let lines: &[&str] = if symbols {
            &[
                "1234567890",
                "!@#$%^&*()",
                "-_=+[]{}|\\",
                ":;'\"<>?/~\x60",
                ",.",
            ]
        } else {
            &["1234567890", "qwertyuiop", "asdfghjkl", "zxcvbnm.-"]
        };
        for s in lines {
            let row = Panel::new(Orientation::Horizontal, 4);
            row.set_homogeneous(true);
            for mut c in s.chars() {
                if SHIFT.with(Cell::get) {
                    c.make_ascii_uppercase()
                }
                key(&row, &c.to_string());
            }
            bar.append(&row);
        }
        let row = Panel::new(Orientation::Horizontal, 4);
        for name in [
            "Shift",
            if symbols { "ABC" } else { "#+" },
            "Space",
            "⌫",
            "Done",
        ] {
            key(&row, name)
        }
        bar.append(&row);
        crate::shell::resize_dialog(true);
    })
}
pub fn install(window: &gtk::Window, outer: &Panel) {
    let bar = Panel::new(Orientation::Vertical, 4);
    bar.add_css_class("keys");
    bar.set_visible(false);
    outer.append(&bar);
    BAR.with(|b| b.set(bar.clone()).unwrap());
    window.connect_notify_local(Some("focus-widget"), move |_, _| {
        let bar = bar.clone();
        glib::idle_add_local_once(move || {
            let visible = field().is_some() && !crate::idle::sleeping();
            if visible && !bar.get_visible() {
                SHIFT.with(|s| s.set(false));
                SYMBOLS.with(|s| s.set(false));
                draw();
            }
            bar.set_visible(visible);
            crate::shell::resize_dialog(visible);
            if visible {
                glib::timeout_add_local_once(std::time::Duration::from_millis(70), || {
                    let Some(w) = focus() else { return };
                    if let Some(s) = w
                        .ancestor(gtk::ScrolledWindow::static_type())
                        .and_then(|w| w.downcast::<gtk::ScrolledWindow>().ok())
                    {
                        if let Some(pos) = w.compute_point(&s, &gtk::graphene::Point::new(0., 0.)) {
                            let y = f64::from(pos.y());
                            let adj = s.vadjustment();
                            adj.set_value(adj.value() + y - adj.page_size() / 2.);
                        }
                    }
                });
            }
        });
    });
}
