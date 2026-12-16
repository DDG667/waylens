use crate::ui::layer_shell::{configure_subtitle_window, find_monitor_for_output};
use gtk4::glib;
use gtk4::pango;
use gtk4::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

pub struct SubtitleCallbacks {
    pub on_copy: Box<dyn Fn(String)>,
    pub on_switch_overlay: Box<dyn Fn()>,
    pub on_clear_context: Box<dyn Fn()>,
    pub on_toggle_pause: Box<dyn Fn()>,
    pub on_close: Box<dyn Fn()>,
}

#[derive(Clone)]
pub struct SubtitleHandle {
    window: gtk4::Window,
    source_label: gtk4::Label,
    translated_label: gtk4::Label,
    status_label: gtk4::Label,
    pause_btn: gtk4::Button,
    programmatic_close: Rc<Cell<bool>>,
}

impl SubtitleHandle {
    pub fn set_content(&self, source: &str, translated: &str, status: &str) {
        self.source_label.set_text(source);
        self.source_label.set_visible(!source.trim().is_empty());
        self.translated_label.set_text(translated);
        self.status_label.set_text(status);
    }

    pub fn set_status(&self, status: &str) {
        self.status_label.set_text(status);
    }

    pub fn set_paused(&self, paused: bool) {
        self.pause_btn.set_label(if paused { "继续" } else { "暂停" });
    }

    pub fn close(&self) {
        self.programmatic_close.set(true);
        self.window.close();
    }
}

pub fn show_subtitle_bar(
    app: &gtk4::Application,
    output_name: &str,
    callbacks: SubtitleCallbacks,
) -> SubtitleHandle {
    let window = gtk4::Window::builder()
        .application(app)
        .title("WayLens Subtitle")
        .default_width(720)
        .decorated(false)
        .build();

    let monitor = find_monitor_for_output(output_name);
    configure_subtitle_window(&window, monitor.as_ref());

    let box_root = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(6)
        .build();
    box_root.add_css_class("waylens-subtitle-box");

    let source_label = gtk4::Label::builder()
        .label("")
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .visible(false)
        .build();
    source_label.add_css_class("waylens-subtitle-source");

    let translated_label = gtk4::Label::builder()
        .label("正在等待监控区域文字...")
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .selectable(true)
        .build();
    translated_label.add_css_class("waylens-subtitle-text");

    let bar = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .build();

    let status_label = gtk4::Label::builder()
        .label("监控中")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::End)
        .build();
    status_label.add_css_class("waylens-status-label");

    let copy_btn = gtk4::Button::with_label("复制");
    let overlay_btn = gtk4::Button::with_label("切原地覆盖");
    let ctx_btn = gtk4::Button::with_label("清空上下文");
    let pause_btn = gtk4::Button::with_label("暂停");
    let close_btn = gtk4::Button::with_label("关闭");

    bar.append(&status_label);
    bar.append(&copy_btn);
    bar.append(&overlay_btn);
    bar.append(&ctx_btn);
    bar.append(&pause_btn);
    bar.append(&close_btn);

    box_root.append(&source_label);
    box_root.append(&translated_label);
    box_root.append(&bar);

    let cb = Rc::new(callbacks);

    let tr_copy = translated_label.clone();
    let cb_copy = cb.clone();
    copy_btn.connect_clicked(move |_| {
        (cb_copy.on_copy)(tr_copy.text().to_string());
    });

    let cb_ov = cb.clone();
    overlay_btn.connect_clicked(move |_| (cb_ov.on_switch_overlay)());

    let cb_ctx = cb.clone();
    ctx_btn.connect_clicked(move |_| (cb_ctx.on_clear_context)());

    let cb_pause = cb.clone();
    pause_btn.connect_clicked(move |_| (cb_pause.on_toggle_pause)());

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

    window.set_child(Some(&box_root));
    window.present();

    SubtitleHandle {
        window,
        source_label,
        translated_label,
        status_label,
        pause_btn,
        programmatic_close,
    }
}
