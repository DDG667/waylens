use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

pub const LANG_OPTIONS: &[(&str, &str)] = &[
    ("auto", "自动检测"),
    ("en", "English"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("zh-CN", "简体中文"),
    ("zh-TW", "繁體中文"),
];

pub const TARGET_LANG_OPTIONS: &[(&str, &str)] = &[
    ("zh-CN", "简体中文"),
    ("zh-TW", "繁體中文"),
    ("en", "English"),
    ("ja", "日本語"),
    ("ko", "한국어"),
];

pub struct CardInit<'a> {
    pub initial_source: &'a str,
    pub initial_translated: &'a str,
    pub initial_status: &'a str,
    pub source_lang: &'a str,
    pub target_lang: &'a str,
    pub default_backend_id: &'a str,
    pub backends: &'a [(String, String)],
    pub auto_copy: bool,
}

pub struct CardCallbacks {
    pub on_retranslate: Box<dyn Fn(String, String, String, String)>,
    pub on_copy: Box<dyn Fn(String)>,
    pub on_toggle_auto_copy: Box<dyn Fn(bool)>,
    pub on_vlm_refine: Option<Box<dyn Fn()>>,
    pub on_to_overlay: Option<Box<dyn Fn()>>,
    pub on_to_watch: Option<Box<dyn Fn()>>,
}

/// Handle to update an open translation card asynchronously from background tasks.
#[derive(Clone)]
pub struct TranslationCardHandle {
    window: gtk4::Window,
    source_buf: gtk4::TextBuffer,
    target_buf: gtk4::TextBuffer,
    status_label: gtk4::Label,
}

impl TranslationCardHandle {
    pub fn set_source_text(&self, text: &str) {
        self.source_buf.set_text(text);
    }

    pub fn set_translated_text(&self, text: &str) {
        self.target_buf.set_text(text);
    }

    pub fn set_status(&self, msg: &str) {
        self.status_label.set_text(msg);
    }

    pub fn close(&self) {
        self.window.close();
    }
}

pub fn show_translation_card(
    app: &gtk4::Application,
    init: CardInit<'_>,
    callbacks: CardCallbacks,
) -> TranslationCardHandle {
    let CardInit {
        initial_source,
        initial_translated,
        initial_status,
        source_lang,
        target_lang,
        default_backend_id,
        backends,
        auto_copy,
    } = init;
    let window = gtk4::Window::builder()
        .application(app)
        .title("WayLens 译文")
        .default_width(480)
        .default_height(360)
        .build();

    let root = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(8)
        .margin_top(10)
        .margin_bottom(10)
        .margin_start(12)
        .margin_end(12)
        .build();

    // Top bar: source lang -> target lang + backend selector
    let top_bar = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .build();

    let src_labels: Vec<&str> = LANG_OPTIONS.iter().map(|(_, l)| *l).collect();
    let src_dropdown = gtk4::DropDown::from_strings(&src_labels);
    if let Some(pos) = LANG_OPTIONS.iter().position(|(c, _)| *c == source_lang) {
        src_dropdown.set_selected(pos as u32);
    }

    let arrow = gtk4::Label::new(Some("→"));

    let tgt_labels: Vec<&str> = TARGET_LANG_OPTIONS.iter().map(|(_, l)| *l).collect();
    let tgt_dropdown = gtk4::DropDown::from_strings(&tgt_labels);
    if let Some(pos) = TARGET_LANG_OPTIONS.iter().position(|(c, _)| *c == target_lang) {
        tgt_dropdown.set_selected(pos as u32);
    }

    let backend_ids: Rc<Vec<String>> =
        Rc::new(backends.iter().map(|(id, _)| id.clone()).collect());
    let backend_names: Vec<&str> = backends.iter().map(|(_, n)| n.as_str()).collect();
    let backend_dropdown = gtk4::DropDown::from_strings(&backend_names);
    if let Some(pos) = backend_ids.iter().position(|id| id == default_backend_id) {
        backend_dropdown.set_selected(pos as u32);
    }
    backend_dropdown.set_hexpand(true);

    top_bar.append(&src_dropdown);
    top_bar.append(&arrow);
    top_bar.append(&tgt_dropdown);
    top_bar.append(&backend_dropdown);
    root.append(&top_bar);

    // Source editable text view
    let src_view = gtk4::TextView::builder()
        .wrap_mode(gtk4::WrapMode::WordChar)
        .editable(true)
        .top_margin(6)
        .bottom_margin(6)
        .left_margin(8)
        .right_margin(8)
        .build();
    let src_buf = src_view.buffer();
    src_buf.set_text(initial_source);

    let src_scroll = gtk4::ScrolledWindow::builder()
        .min_content_height(90)
        .vexpand(true)
        .has_frame(true)
        .child(&src_view)
        .build();
    root.append(&src_scroll);

    // Target translated text view
    let tgt_view = gtk4::TextView::builder()
        .wrap_mode(gtk4::WrapMode::WordChar)
        .editable(false)
        .cursor_visible(false)
        .top_margin(6)
        .bottom_margin(6)
        .left_margin(8)
        .right_margin(8)
        .build();
    let tgt_buf = tgt_view.buffer();
    tgt_buf.set_text(initial_translated);

    let tgt_scroll = gtk4::ScrolledWindow::builder()
        .min_content_height(110)
        .vexpand(true)
        .has_frame(true)
        .child(&tgt_view)
        .build();
    root.append(&tgt_scroll);

    // Action buttons row
    let btn_row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .build();

    let retranslate_btn = gtk4::Button::with_label("重译");
    let copy_btn = gtk4::Button::with_label("复制译文");
    let auto_copy_chk = gtk4::CheckButton::with_label("自动复制");
    auto_copy_chk.set_active(auto_copy);

    let vlm_btn = gtk4::Button::with_label("VLM 精翻");
    vlm_btn.set_sensitive(callbacks.on_vlm_refine.is_some());
    vlm_btn.set_tooltip_text(Some("调用多模态 VLM 直接识图精翻（适合漫画/艺术字）"));

    let overlay_btn = gtk4::Button::with_label("原地覆盖");
    overlay_btn.set_sensitive(callbacks.on_to_overlay.is_some());
    overlay_btn.set_tooltip_text(Some("切换为鼠标穿透的原地贴片覆盖模式"));

    let watch_btn = gtk4::Button::with_label("钉住监控");
    watch_btn.set_sensitive(callbacks.on_to_watch.is_some());
    watch_btn.set_tooltip_text(Some("钉住当前区域进入实时变化监控翻译"));

    btn_row.append(&retranslate_btn);
    btn_row.append(&copy_btn);
    btn_row.append(&auto_copy_chk);
    btn_row.append(&vlm_btn);
    btn_row.append(&overlay_btn);
    btn_row.append(&watch_btn);
    root.append(&btn_row);

    let status_label = gtk4::Label::builder()
        .label(initial_status)
        .xalign(0.0)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    status_label.add_css_class("dim-label");
    root.append(&status_label);

    let callbacks = Rc::new(RefCell::new(callbacks));

    // Retranslate handler
    let src_buf_re = src_buf.clone();
    let src_dd = src_dropdown.clone();
    let tgt_dd = tgt_dropdown.clone();
    let b_dd = backend_dropdown.clone();
    let b_ids = backend_ids.clone();
    let cb_re = callbacks.clone();
    retranslate_btn.connect_clicked(move |_| {
        let text = src_buf_re
            .text(&src_buf_re.start_iter(), &src_buf_re.end_iter(), false)
            .to_string();
        let sl = LANG_OPTIONS
            .get(src_dd.selected() as usize)
            .map(|(c, _)| (*c).to_string())
            .unwrap_or_else(|| "auto".into());
        let tl = TARGET_LANG_OPTIONS
            .get(tgt_dd.selected() as usize)
            .map(|(c, _)| (*c).to_string())
            .unwrap_or_else(|| "zh-CN".into());
        let bid = b_ids
            .get(b_dd.selected() as usize)
            .cloned()
            .unwrap_or_else(|| "free-google".into());
        (cb_re.borrow().on_retranslate)(text, sl, tl, bid);
    });

    // Copy handler
    let tgt_buf_cp = tgt_buf.clone();
    let status_cp = status_label.clone();
    let cb_cp = callbacks.clone();
    copy_btn.connect_clicked(move |_| {
        let text = tgt_buf_cp
            .text(&tgt_buf_cp.start_iter(), &tgt_buf_cp.end_iter(), false)
            .to_string();
        (cb_cp.borrow().on_copy)(text);
        status_cp.set_text("已复制译文到剪贴板");
    });

    let cb_ac = callbacks.clone();
    auto_copy_chk.connect_toggled(move |chk| {
        (cb_ac.borrow().on_toggle_auto_copy)(chk.is_active());
    });

    let cb_vlm = callbacks.clone();
    vlm_btn.connect_clicked(move |_| {
        if let Some(f) = &cb_vlm.borrow().on_vlm_refine {
            f();
        }
    });

    let cb_ov = callbacks.clone();
    overlay_btn.connect_clicked(move |_| {
        if let Some(f) = &cb_ov.borrow().on_to_overlay {
            f();
        }
    });

    let cb_w = callbacks.clone();
    watch_btn.connect_clicked(move |_| {
        if let Some(f) = &cb_w.borrow().on_to_watch {
            f();
        }
    });

    // Esc closes card
    let key_ctrl = gtk4::EventControllerKey::new();
    let win_esc = window.clone();
    key_ctrl.connect_key_pressed(move |_, key, _, _| {
        if key == gtk4::gdk::Key::Escape {
            win_esc.close();
            return gtk4::glib::Propagation::Stop;
        }
        gtk4::glib::Propagation::Proceed
    });
    window.add_controller(key_ctrl);

    window.set_child(Some(&root));
    window.present();

    TranslationCardHandle {
        window,
        source_buf: src_buf,
        target_buf: tgt_buf,
        status_label,
    }
}
