use crate::ui::layer_shell::{
    configure_overlay_window, find_monitor_for_output, sync_widget_input_region,
};
use gtk4::glib;
use gtk4::pango;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use waylens_core::LogicalRect;
use waylens_ocr::BlockColors;

#[derive(Debug, Clone)]
pub struct OverlayPatch {
    pub rect: LogicalRect,
    #[allow(dead_code)]
    pub source_text: String,
    pub translated_text: String,
    pub colors: BlockColors,
}

pub struct OverlayCallbacks {
    pub on_refresh: Box<dyn Fn()>,
    pub on_vlm_refine: Box<dyn Fn()>,
    pub on_switch_subtitle: Option<Box<dyn Fn()>>,
    pub on_close: Box<dyn Fn()>,
}

#[derive(Clone)]
pub struct OverlayHandle {
    window: gtk4::Window,
    pill: gtk4::Widget,
    area: gtk4::DrawingArea,
    patches: Rc<RefCell<Vec<OverlayPatch>>>,
    status_label: gtk4::Label,
    programmatic_close: Rc<Cell<bool>>,
}

impl OverlayHandle {
    pub fn set_patches(&self, new_patches: Vec<OverlayPatch>) {
        *self.patches.borrow_mut() = new_patches;
        self.area.queue_draw();
    }

    pub fn set_status(&self, msg: &str) {
        self.status_label.set_text(msg);
        self.sync_input_region();
    }

    pub fn sync_input_region(&self) {
        let w = self.window.clone();
        let p = self.pill.clone();
        glib::idle_add_local_once(move || {
            sync_widget_input_region(&w, &[p]);
        });
    }

    pub fn close(&self) {
        self.programmatic_close.set(true);
        self.window.close();
    }
}

pub fn show_in_place_overlay(
    app: &gtk4::Application,
    output_name: &str,
    initial_patches: Vec<OverlayPatch>,
    initial_status: &str,
    callbacks: OverlayCallbacks,
) -> OverlayHandle {
    let window = gtk4::Window::builder()
        .application(app)
        .title("WayLens Overlay")
        .decorated(false)
        .build();

    let monitor = find_monitor_for_output(output_name);
    configure_overlay_window(&window, monitor.as_ref(), "waylens-overlay");

    let patches = Rc::new(RefCell::new(initial_patches));
    let patches_visible = Rc::new(RefCell::new(true));

    let root_overlay = gtk4::Overlay::new();
    let area = gtk4::DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .build();

    let patches_draw = patches.clone();
    let vis_draw = patches_visible.clone();
    area.set_draw_func(move |_da, cr, _w, _h| {
        if !*vis_draw.borrow() {
            return;
        }
        let list = patches_draw.borrow();
        for p in list.iter() {
            draw_patch(cr, p);
        }
    });
    root_overlay.set_child(Some(&area));

    // Top-right floating control pill (the ONLY clickable region on the overlay window).
    let pill = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .halign(gtk4::Align::End)
        .valign(gtk4::Align::Start)
        .margin_top(14)
        .margin_end(16)
        .build();
    pill.add_css_class("waylens-pill");

    let status_label = gtk4::Label::new(Some(initial_status));
    status_label.add_css_class("waylens-status-label");
    status_label.set_max_width_chars(32);
    status_label.set_ellipsize(pango::EllipsizeMode::End);

    let refresh_btn = gtk4::Button::with_label("刷新");
    let vlm_btn = gtk4::Button::with_label("VLM 精翻");
    let vis_btn = gtk4::Button::with_label("隐藏贴片");
    let close_btn = gtk4::Button::with_label("关闭");

    pill.append(&status_label);
    pill.append(&refresh_btn);
    pill.append(&vlm_btn);
    pill.append(&vis_btn);

    let cb = Rc::new(callbacks);

    if cb.on_switch_subtitle.is_some() {
        let sub_btn = gtk4::Button::with_label("切字幕条");
        let cb_sub = cb.clone();
        sub_btn.connect_clicked(move |_| {
            if let Some(f) = &cb_sub.on_switch_subtitle {
                f();
            }
        });
        pill.append(&sub_btn);
    }

    pill.append(&close_btn);
    root_overlay.add_overlay(&pill);

    let cb_ref = cb.clone();
    refresh_btn.connect_clicked(move |_| (cb_ref.on_refresh)());

    let cb_vlm = cb.clone();
    vlm_btn.connect_clicked(move |_| (cb_vlm.on_vlm_refine)());

    let vis_toggle = patches_visible.clone();
    let area_vis = area.clone();
    let win_vis = window.clone();
    let pill_vis = pill.clone();
    vis_btn.connect_clicked(move |btn| {
        let mut v = vis_toggle.borrow_mut();
        *v = !*v;
        btn.set_label(if *v { "隐藏贴片" } else { "显示贴片" });
        area_vis.queue_draw();
        let w = win_vis.clone();
        let p: gtk4::Widget = pill_vis.clone().upcast();
        glib::idle_add_local_once(move || sync_widget_input_region(&w, &[p]));
    });

    let notified_close = Rc::new(Cell::new(false));
    let programmatic_close = Rc::new(Cell::new(false));

    let win_close = window.clone();
    let cb_close = cb.clone();
    let nc_btn = notified_close.clone();
    close_btn.connect_clicked(move |_| {
        if !nc_btn.replace(true) {
            (cb_close.on_close)();
        }
        win_close.close();
    });

    let cb_req = cb;
    let nc_req = notified_close;
    let prog_req = programmatic_close.clone();
    window.connect_close_request(move |_| {
        if !prog_req.get() && !nc_req.replace(true) {
            (cb_req.on_close)();
        }
        glib::Propagation::Proceed
    });

    // Keep Wayland input region restricted solely to the floating pill.
    let win_sync = window.clone();
    let pill_sync = pill.clone();
    window.connect_map(move |_| {
        let w = win_sync.clone();
        let p: gtk4::Widget = pill_sync.clone().upcast();
        glib::idle_add_local_once(move || {
            sync_widget_input_region(&w, &[p]);
        });
    });

    let win_resize = window.clone();
    let pill_resize = pill.clone();
    area.connect_resize(move |_, _, _| {
        sync_widget_input_region(&win_resize, &[pill_resize.clone().upcast()]);
    });

    window.set_child(Some(&root_overlay));
    window.present();

    OverlayHandle {
        window,
        pill: pill.upcast(),
        area,
        patches,
        status_label,
        programmatic_close,
    }
}

fn draw_patch(cr: &gtk4::cairo::Context, patch: &OverlayPatch) {
    let r = patch.rect;
    let x = r.x;
    let y = r.y;
    let w = r.width.max(36.0);
    let h = r.height.max(22.0);
    let radius = 6.0f64.min(w / 4.0).min(h / 4.0);

    // Rounded background box.
    draw_rounded_rect(cr, x, y, w, h, radius);
    let [br, bg, bb] = patch.colors.bg_rgb;
    cr.set_source_rgba(br as f64 / 255.0, bg as f64 / 255.0, bb as f64 / 255.0, 0.92);
    let _ = cr.fill_preserve();

    cr.set_source_rgba(0.22, 0.74, 0.97, 0.45);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    // Auto-fit Pango text inside the box.
    let layout = pangocairo::functions::create_layout(cr);
    layout.set_text(&patch.translated_text);
    layout.set_width(((w - 8.0).max(16.0) * pango::SCALE as f64) as i32);
    layout.set_wrap(pango::WrapMode::WordChar);
    layout.set_alignment(pango::Alignment::Left);

    let max_pt = (h * 0.55).clamp(11.0, 22.0);
    let mut chosen_pt = 10.0;
    let mut pt = max_pt;
    while pt >= 10.0 {
        let mut desc = pango::FontDescription::new();
        desc.set_family("Sans");
        desc.set_size((pt * pango::SCALE as f64) as i32);
        layout.set_font_description(Some(&desc));
        let (_, th) = layout.pixel_size();
        if th as f64 <= h - 4.0 {
            chosen_pt = pt;
            break;
        }
        pt -= 1.5;
    }
    let mut desc = pango::FontDescription::new();
    desc.set_family("Sans");
    desc.set_size((chosen_pt * pango::SCALE as f64) as i32);
    layout.set_font_description(Some(&desc));

    let [fr, fg, fb] = patch.colors.fg_rgb;
    cr.set_source_rgba(fr as f64 / 255.0, fg as f64 / 255.0, fb as f64 / 255.0, 1.0);
    let (_, text_h) = layout.pixel_size();
    let ty = y + ((h - text_h as f64) / 2.0).max(2.0);
    cr.move_to(x + 4.0, ty);
    pangocairo::functions::show_layout(cr, &layout);
}

fn draw_rounded_rect(cr: &gtk4::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -pi / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, pi / 2.0);
    cr.arc(x + r, y + h - r, r, pi / 2.0, pi);
    cr.arc(x + r, y + r, r, pi, 1.5 * pi);
    cr.close_path();
}
