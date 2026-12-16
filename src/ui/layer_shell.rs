use gtk4::cairo;
use gtk4::gdk;
use gtk4::prelude::*;

pub fn find_monitor_for_output(output_name: &str) -> Option<gdk::Monitor> {
    let display = gdk::Display::default()?;
    let monitors = display.monitors();
    for idx in 0..monitors.n_items() {
        if let Some(obj) = monitors.item(idx)
            && let Ok(mon) = obj.downcast::<gdk::Monitor>()
            && mon.connector().as_deref() == Some(output_name)
        {
            return Some(mon);
        }
    }
    None
}

/// Configure a GTK4 window as an exclusive fullscreen overlay for frozen region selection.
pub fn configure_selector_window(window: &gtk4::Window, monitor: Option<&gdk::Monitor>) {
    #[cfg(feature = "layer-shell")]
    {
        use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
        window.init_layer_shell();
        window.set_namespace(Some("waylens-selector"));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        window.set_exclusive_zone(-1);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Bottom, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);
        if let Some(mon) = monitor {
            window.set_monitor(Some(mon));
        }
    }

    #[cfg(not(feature = "layer-shell"))]
    {
        let _ = monitor;
        window.set_decorated(false);
        window.fullscreen();
    }
}

/// Configure a fullscreen transparent overlay window (used for in-place patches & watch frame).
pub fn configure_overlay_window(
    window: &gtk4::Window,
    monitor: Option<&gdk::Monitor>,
    namespace: &str,
) {
    window.add_css_class("waylens-transparent");
    window.set_decorated(false);

    #[cfg(feature = "layer-shell")]
    {
        use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
        window.init_layer_shell();
        window.set_namespace(Some(namespace));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_exclusive_zone(-1);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Bottom, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);
        if let Some(mon) = monitor {
            window.set_monitor(Some(mon));
        }
    }

    #[cfg(not(feature = "layer-shell"))]
    {
        let _ = (monitor, namespace);
        window.fullscreen();
    }
}

/// Configure a bottom-anchored floating translucent subtitle bar window.
pub fn configure_subtitle_window(window: &gtk4::Window, monitor: Option<&gdk::Monitor>) {
    window.add_css_class("waylens-transparent");
    window.set_decorated(false);

    #[cfg(feature = "layer-shell")]
    {
        use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
        window.init_layer_shell();
        window.set_namespace(Some("waylens-subtitle"));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_exclusive_zone(0);
        window.set_anchor(Edge::Bottom, true);
        window.set_margin(Edge::Bottom, 48);
        if let Some(mon) = monitor {
            window.set_monitor(Some(mon));
        }
    }

    #[cfg(not(feature = "layer-shell"))]
    {
        let _ = monitor;
    }
}

/// Set the Wayland input region of `window` to `rects` (empty slice = full click-through).
pub fn set_input_rects(window: &gtk4::Window, rects: &[cairo::RectangleInt]) {
    let Some(surface) = window.surface() else {
        return;
    };
    let region = cairo::Region::create();
    for r in rects {
        let _ = region.union_rectangle(r);
    }
    surface.set_input_region(Some(&region));
}

/// Synchronize `window`'s clickable input region to cover only the listed interactive child widgets.
pub fn sync_widget_input_region(window: &gtk4::Window, widgets: &[gtk4::Widget]) {
    let mut rects = Vec::with_capacity(widgets.len());
    for w in widgets {
        if !w.is_visible() {
            continue;
        }
        if let Some(bounds) = w.compute_bounds(window) {
            let rw = bounds.width().ceil().max(1.0) as i32;
            let rh = bounds.height().ceil().max(1.0) as i32;
            rects.push(cairo::RectangleInt::new(
                bounds.x().floor() as i32,
                bounds.y().floor() as i32,
                rw,
                rh,
            ));
        }
    }
    set_input_rects(window, &rects);
}
