//! Widget handles for this fixed, single-window kiosk. Every GTK object
//! stays on the UI thread. The arena owns exactly one instance of each widget.
use gtk::{gdk_pixbuf::PixbufLoader, prelude::*, Align, Orientation};
use std::{cell::RefCell, collections::HashMap};

#[derive(Clone, Copy)]
pub struct W(usize);
#[derive(Default)]
struct Widgets {
    items: Vec<gtk::Widget>,
    named: HashMap<String, W>,
    bindings: HashMap<String, Vec<W>>,
}
thread_local! {static UI:RefCell<Widgets>=RefCell::new(Widgets::default());}
impl W {
    pub fn widget(self) -> gtk::Widget {
        UI.with_borrow(|ui| ui.items[self.0].clone())
    }
    pub fn as_type<T: IsA<gtk::Widget>>(self) -> T {
        self.widget().downcast::<T>().unwrap()
    }
}
fn keep(obj: impl IsA<gtk::Widget>, classes: &str) -> W {
    let obj = obj.upcast();
    for c in classes.split_whitespace() {
        obj.add_css_class(c)
    }
    UI.with_borrow_mut(|ui| {
        let w = W(ui.items.len());
        ui.items.push(obj);
        w
    })
}
pub fn register(w: W, key: &str) {
    UI.with_borrow_mut(|ui| {
        ui.named.insert(key.to_owned(), w);
    });
}
pub fn get(key: &str) -> Option<W> {
    UI.with_borrow(|ui| ui.named.get(key).copied())
}
pub fn bind(w: W, key: &str) {
    if key == "critical" {
        visible(w, false)
    }
    UI.with_borrow_mut(|ui| ui.bindings.entry(key.into()).or_default().push(w))
}
pub fn update(key: &str, text: &str) {
    if let Some(items) = UI.with_borrow(|ui| ui.bindings.get(key).cloned()) {
        for w in items {
            if key == "critical" {
                visible(w, !text.is_empty())
            }
            if w.as_type::<gtk::Label>().text().as_str() != text {
                set_text(w, text)
            }
        }
    }
}
pub fn col(gap: i32, c: &str) -> W {
    keep(gtk::Box::new(Orientation::Vertical, gap), c)
}
pub fn row(gap: i32, c: &str) -> W {
    keep(gtk::Box::new(Orientation::Horizontal, gap), c)
}
pub fn add(p: W, w: W) {
    p.as_type::<gtk::Box>().append(&w.widget())
}
pub fn homogeneous(w: W) {
    w.as_type::<gtk::Box>().set_homogeneous(true)
}
pub fn label(t: &str, c: &str) -> W {
    keep(gtk::Label::new(Some(t)), c)
}
pub fn set_text(w: W, t: &str) {
    w.as_type::<gtk::Label>().set_text(t)
}
pub fn markup(w: W, t: &str) {
    w.as_type::<gtk::Label>().set_markup(t)
}
pub fn size(w: W, x: i32, y: i32) {
    w.widget().set_size_request(x, y)
}
pub fn xalign(w: W, x: f32) {
    w.as_type::<gtk::Label>().set_xalign(x)
}
pub fn ellipsize(w: W) {
    w.as_type::<gtk::Label>()
        .set_ellipsize(gtk::pango::EllipsizeMode::End)
}
pub fn expand(w: W, h: bool, v: bool) {
    w.widget().set_hexpand(h);
    w.widget().set_vexpand(v)
}
pub fn align(w: W, x: i32, y: i32) {
    let a = [Align::Fill, Align::Start, Align::End, Align::Center];
    w.widget().set_halign(a[x as usize]);
    w.widget().set_valign(a[y as usize]);
}
pub fn margin(w: W, t: i32, r: i32, b: i32, l: i32) {
    let w = w.widget();
    w.set_margin_top(t);
    w.set_margin_end(r);
    w.set_margin_bottom(b);
    w.set_margin_start(l)
}
pub fn visible(w: W, show: bool) {
    w.widget().set_visible(show)
}
pub fn button(child: W, css: &str, action: &str) -> W {
    let btn = gtk::Button::new();
    btn.set_child(Some(&child.widget()));
    let name = action.to_owned();
    btn.connect_clicked(move |_| crate::action(&name));
    keep(btn, css)
}
pub fn scroll(child: W, css: &str) -> W {
    let s = gtk::ScrolledWindow::new();
    s.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    s.set_child(Some(&child.widget()));
    keep(s, css)
}
pub fn scroll_limit(w: W, max: i32) {
    let s = w.as_type::<gtk::ScrolledWindow>();
    s.set_max_content_height(max);
    s.set_propagate_natural_height(true);
}
pub fn bar(key: &str, classes: &str) -> W {
    let w = keep(gtk::ProgressBar::new(), classes);
    register(w, &format!("bar-{key}"));
    visible(w, false);
    w
}
pub fn fraction(key: &str, f: Option<f64>) {
    if let Some(w) = get(&format!("bar-{key}")) {
        visible(w, f.is_some());
        w.as_type::<gtk::ProgressBar>()
            .set_fraction(f.unwrap_or(0.).clamp(0., 1.));
    }
}
fn texture(bytes: &[u8], width: i32, height: i32) -> gtk::gdk::Texture {
    let loader = PixbufLoader::new();
    loader.set_size(width, height);
    loader.write(bytes).expect("bundled graphic");
    loader.close().unwrap();
    gtk::gdk::Texture::for_pixbuf(&loader.pixbuf().unwrap())
}
pub fn image(bytes: &[u8], width: i32, height: i32) -> W {
    let widget = gtk::Image::from_paintable(Some(&texture(bytes, width, height)));
    widget.set_pixel_size(width.max(height));
    widget.set_hexpand(false);
    widget.set_vexpand(false);
    widget.set_size_request(width, height);
    widget.set_valign(Align::Center);
    widget.set_halign(Align::Center);
    keep(widget, "")
}
pub fn change_image(w: W, bytes: &[u8], width: i32, height: i32) {
    w.as_type::<gtk::Image>()
        .set_paintable(Some(&texture(bytes, width, height)))
}
pub fn logo(n: i32) -> W {
    image(include_bytes!("../assets/logo.png"), n, n)
}
pub fn icon(name: &str, n: i32, color: &str) -> W {
    keep(glyph(name, n, color), "")
}
// Share only immutable paintables. Page widgets and their control sessions
// must still be rebuilt. Bound the cache even for dynamic colors.
fn glyph_texture(name: &str, n: i32, color: &str) -> gtk::gdk::Texture {
    type Icons = HashMap<(String, i32, String), gtk::gdk::Texture>;
    thread_local! {static ICONS:RefCell<Icons> = RefCell::default();}
    let key = (name.to_owned(), n, color.to_owned());
    if let Some(hit) = ICONS.with_borrow(|cache| cache.get(&key).cloned()) {
        return hit;
    }
    let path = crate::icon_path(name);
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{n}" height="{n}" viewBox="0 0 24 24" fill="none" stroke="{color}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="{path}"/></svg>"#
    );
    let icon = texture(svg.as_bytes(), n, n);
    ICONS.with_borrow_mut(|cache| {
        if cache.len() >= 64 {
            cache.clear();
        }
        cache.insert(key, icon.clone());
    });
    icon
}
pub fn glyph(name: &str, n: i32, color: &str) -> gtk::Widget {
    let widget = gtk::Image::from_paintable(Some(&glyph_texture(name, n, color)));
    widget.set_pixel_size(n);
    widget.upcast()
}

/// gtk-rs gates its property helpers on GTK 4.10. The C label API also
/// supports Bookworm's GTK 4.8, so keep the same accessible names there.
pub fn accessible_label(widget: &impl IsA<gtk::Widget>, label: &str) {
    use gtk::glib::translate::*;
    unsafe extern "C" {
        fn gtk_accessible_update_property_value(
            accessible: *mut std::ffi::c_void,
            n_properties: std::ffi::c_int,
            properties: *mut gtk::ffi::GtkAccessibleProperty,
            values: *const gtk::glib::gobject_ffi::GValue,
        );
    }
    let mut property = gtk::ffi::GTK_ACCESSIBLE_PROPERTY_LABEL;
    let value = label.to_value();
    // SAFETY: All GTK widgets implement GtkAccessible. GTK receives one property and one matching string GValue.
    // Both values and the borrowed widget live through this synchronous call.
    unsafe {
        gtk_accessible_update_property_value(
            widget.as_ref().as_ptr().cast(),
            1,
            &mut property,
            value.to_glib_none().0,
        );
    }
}
