use crate::ui::layer_shell::{
    configure_overlay_window, find_monitor_for_output, sync_widget_input_region,
};
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use waylens_core::LogicalRect;

pub struct WatchFrameCallbacks {
    pub on_toggle_pause: Box<dyn Fn()>,
    pub on_vlm_once: Box<dyn Fn()>,
    pub on_toggle_output_mode: Box<dyn Fn()>,
    pub on_clear_context: Box<dyn Fn()>,
    pub on_stop: Box<dyn Fn()>,
}

#[derive(Clone)]
pub struct WatchFrameHandle {
    window: gtk4::Window,
    pill: gtk4::Widget,
    area: gtk4::DrawingArea,
    paused: Rc<RefCell<bool>>,
    pause_btn: gtk4::Button,
    mode_btn: gtk4::Button,
    status_label: gtk4::Label,
    programmatic_close: Rc<Cell<bool>>,
}

impl WatchFrameHandle {
    pub fn set_paused(&self, paused: bool) {
        *self.paused.borrow_mut() = paused;
        self.pause_btn.set_label(if paused { "继续" } else { "暂停" });
        self.area.queue_draw();
        self.sync_input_region();
    }

    pub fn set_mode_label(&self, is_overlay: bool) {
        self.mode_btn
            .set_label(if is_overlay { "切字幕条" } else { "切原地覆盖" });
        self.sync_input_region();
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

pub fn show_watch_frame(
    app: &gtk4::Application,
    output_name: &str,
    output_size: (u32, u32),
    region: LogicalRect,
    initially_overlay: bool,
    callbacks: WatchFrameCallbacks,
) -> WatchFrameHandle {
    let window = gtk4::Window::builder()
        .application(app)
        .title("WayLens Watch Frame")
        .decorated(false)
        .build();

    let monitor = find_monitor_for_output(output_name);
    configure_overlay_window(&window, monitor.as_ref(), "waylens-watch-frame");

    let paused = Rc::new(RefCell::new(false));
    let root_overlay = gtk4::Overlay::new();

    let area = gtk4::DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .build();

    let paused_draw = paused.clone();
    area.set_draw_func(move |_da, cr, _w, _h| {
        let is_paused = *paused_draw.borrow();
        if is_paused {
            cr.set_source_rgba(0.96, 0.62, 0.04, 0.85);
        } else {
            cr.set_source_rgba(0.22, 0.74, 0.97, 0.85);
        }
        cr.set_line_width(2.0);
        cr.set_dash(&[8.0, 5.0], 0.0);
        cr.rectangle(region.x, region.y, region.width, region.height);
        let _ = cr.stroke();
    });
    root_overlay.set_child(Some(&area));

    // Clamp floating handle pill so it never overflows off-screen regardless of region position.
    let (out_w, out_h) = output_size;
    let margin_start = region.x.clamp(8.0, (out_w as f64 - 440.0).max(8.0)) as i32;
    let margin_top = if region.y > 48.0 {
        (region.y - 42.0).max(8.0) as i32
    } else {
        (region.y + region.height + 6.0).min((out_h as f64 - 44.0).max(8.0)) as i32
    };

    let pill = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .halign(gtk4::Align::Start)
        .valign(gtk4::Align::Start)
        .margin_start(margin_start)
        .margin_top(margin_top)
        .build();
    pill.add_css_class("waylens-pill");

    let status_label = gtk4::Label::new(Some("监控中"));
    status_label.add_css_class("waylens-status-label");

    let pause_btn = gtk4::Button::with_label("暂停");
    let vlm_btn = gtk4::Button::with_label("VLM 精翻");
    let mode_btn = gtk4::Button::with_label(if initially_overlay {
        "切字幕条"
    } else {
        "切原地覆盖"
    });
    let ctx_btn = gtk4::Button::with_label("清上下文");
    let stop_btn = gtk4::Button::with_label("退出监控");

    pill.append(&status_label);
    pill.append(&pause_btn);
    pill.append(&vlm_btn);
    pill.append(&mode_btn);
    pill.append(&ctx_btn);
    pill.append(&stop_btn);
    root_overlay.add_overlay(&pill);

    let cb = Rc::new(callbacks);
    let cb_p = cb.clone();
    pause_btn.connect_clicked(move |_| (cb_p.on_toggle_pause)());

    let cb_v = cb.clone();
    vlm_btn.connect_clicked(move |_| (cb_v.on_vlm_once)());

    let cb_m = cb.clone();
    mode_btn.connect_clicked(move |_| (cb_m.on_toggle_output_mode)());

    let cb_c = cb.clone();
    ctx_btn.connect_clicked(move |_| (cb_c.on_clear_context)());

    let notified_stop = Rc::new(Cell::new(false));
    let programmatic_close = Rc::new(Cell::new(false));

    let cb_s = cb.clone();
    let win_s = window.clone();
    let ns_btn = notified_stop.clone();
    stop_btn.connect_clicked(move |_| {
        if !ns_btn.replace(true) {
            (cb_s.on_stop)();
        }
        win_s.close();
    });

    let cb_req = cb;
    let ns_req = notified_stop;
    let prog_req = programmatic_close.clone();
    window.connect_close_request(move |_| {
        if !prog_req.get() && !ns_req.replace(true) {
            (cb_req.on_stop)();
        }
        glib::Propagation::Proceed
    });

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

    WatchFrameHandle {
        window,
        pill: pill.upcast(),
        area,
        paused,
        pause_btn,
        mode_btn,
        status_label,
        programmatic_close,
    }
}
