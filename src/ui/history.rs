use gtk4::gdk;
use gtk4::glib;
use gtk4::pango;
use gtk4::prelude::*;
use std::rc::Rc;
use std::sync::Arc;
use waylens_storage::StorageDb;

pub fn show_history_window<F>(app: &gtk4::Application, db: Arc<StorageDb>, on_copy: F)
where
    F: Fn(String) + 'static,
{
    let window = gtk4::Window::builder()
        .application(app)
        .title("WayLens 翻译历史与缓存")
        .default_width(720)
        .default_height(540)
        .build();

    let root = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(8)
        .margin_top(10)
        .margin_bottom(10)
        .margin_start(12)
        .margin_end(12)
        .build();

    let toolbar = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .build();

    let search = gtk4::SearchEntry::builder()
        .placeholder_text("搜索原文或译文...")
        .hexpand(true)
        .build();

    let clear_hist_btn = gtk4::Button::with_label("清空历史");
    let cache_cnt = db.cache_count().unwrap_or(0);
    let clear_cache_btn = gtk4::Button::with_label(&format!("清空缓存 ({cache_cnt})"));

    toolbar.append(&search);
    toolbar.append(&clear_hist_btn);
    toolbar.append(&clear_cache_btn);
    root.append(&toolbar);

    let list_box = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .build();
    list_box.add_css_class("boxed-list");

    let scroll = gtk4::ScrolledWindow::builder()
        .vexpand(true)
        .has_frame(true)
        .child(&list_box)
        .build();
    root.append(&scroll);

    let status_label = gtk4::Label::builder()
        .label("")
        .xalign(0.0)
        .build();
    status_label.add_css_class("dim-label");
    root.append(&status_label);

    let on_copy = Rc::new(on_copy);
    let reload_list: Rc<dyn Fn()> = {
        let db = db.clone();
        let list_box = list_box.clone();
        let search = search.clone();
        let status_label = status_label.clone();
        let on_copy = on_copy.clone();

        Rc::new(move || {
            while let Some(child) = list_box.first_child() {
                list_box.remove(&child);
            }
            let query = search.text().to_string();
            let rows = db.history_search(&query, 120).unwrap_or_default();
            status_label.set_text(&format!("共 {} 条匹配记录（最多显示 120 条）", rows.len()));

            for rec in rows {
                let card = gtk4::Box::builder()
                    .orientation(gtk4::Orientation::Vertical)
                    .spacing(4)
                    .margin_top(8)
                    .margin_bottom(8)
                    .margin_start(10)
                    .margin_end(10)
                    .build();

                let header = gtk4::Box::builder()
                    .orientation(gtk4::Orientation::Horizontal)
                    .spacing(6)
                    .build();

                let vlm_tag = if rec.is_vlm { " [VLM]" } else { "" };
                let meta = gtk4::Label::builder()
                    .label(format!(
                        "{} · {} ({} → {}){vlm_tag}",
                        rec.mode, rec.backend_id, rec.source_lang, rec.target_lang
                    ))
                    .xalign(0.0)
                    .hexpand(true)
                    .build();
                meta.add_css_class("dim-label");

                let copy_btn = gtk4::Button::with_label("复制译文");
                let del_btn = gtk4::Button::with_label("删除");

                let tr_text = rec.translated_text.clone();
                let cp = on_copy.clone();
                let st_cp = status_label.clone();
                copy_btn.connect_clicked(move |_| {
                    cp(tr_text.clone());
                    st_cp.set_text("已复制译文到剪贴板");
                });

                let db_del = db.clone();
                let rec_id = rec.id;
                let row_box = card.clone();
                let lb = list_box.clone();
                del_btn.connect_clicked(move |_| {
                    if db_del.history_delete(rec_id).is_ok()
                        && let Some(parent_row) = row_box.parent()
                    {
                        lb.remove(&parent_row);
                    }
                });

                header.append(&meta);
                header.append(&copy_btn);
                header.append(&del_btn);

                let src_lbl = gtk4::Label::builder()
                    .label(&rec.source_text)
                    .xalign(0.0)
                    .wrap(true)
                    .wrap_mode(pango::WrapMode::WordChar)
                    .selectable(true)
                    .build();
                src_lbl.add_css_class("dim-label");

                let tgt_lbl = gtk4::Label::builder()
                    .label(&rec.translated_text)
                    .xalign(0.0)
                    .wrap(true)
                    .wrap_mode(pango::WrapMode::WordChar)
                    .selectable(true)
                    .build();

                card.append(&header);
                card.append(&src_lbl);
                card.append(&tgt_lbl);
                list_box.append(&card);
            }
        })
    };

    reload_list();

    let rl_search = reload_list.clone();
    search.connect_search_changed(move |_| {
        rl_search();
    });

    let db_ch = db.clone();
    let rl_ch = reload_list.clone();
    let st_ch = status_label.clone();
    clear_hist_btn.connect_clicked(move |_| {
        if db_ch.history_clear().is_ok() {
            rl_ch();
            st_ch.set_text("已清空全部历史记录");
        }
    });

    let db_cc = db.clone();
    let st_cc = status_label.clone();
    clear_cache_btn.connect_clicked(move |btn| {
        if db_cc.cache_clear().is_ok() {
            btn.set_label("清空缓存 (0)");
            st_cc.set_text("已清空本地翻译缓存");
        }
    });

    let key_ctrl = gtk4::EventControllerKey::new();
    let win_esc = window.clone();
    key_ctrl.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            win_esc.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(key_ctrl);

    window.set_child(Some(&root));
    window.present();
}
