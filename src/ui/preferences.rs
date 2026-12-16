use crate::ui::card::{LANG_OPTIONS, TARGET_LANG_OPTIONS};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use waylens_core::{
    AppConfig, OcrDevice, ProxyMode, WatchOutputMode, config_path, models_dir,
};
use waylens_ocr::ModelManager;
use waylens_storage::{StorageDb, save_config};

pub fn show_preferences_window<F>(
    app: &gtk4::Application,
    initial_cfg: AppConfig,
    db: Arc<StorageDb>,
    rt: Arc<tokio::runtime::Runtime>,
    initial_page: Option<&str>,
    on_saved: F,
) where
    F: Fn(AppConfig) + 'static,
{
    let win = adw::PreferencesWindow::builder()
        .application(app)
        .title("WayLens 偏好设置与术语表")
        .default_width(700)
        .default_height(640)
        .build();

    let working_cfg = Rc::new(RefCell::new(initial_cfg.clone()));
    let on_saved = Rc::new(on_saved);

    // -------------------------------------------------------------------------
    // Page 1: General & Watch
    // -------------------------------------------------------------------------
    let general_page = adw::PreferencesPage::builder()
        .name("general")
        .title("常规与监控")
        .icon_name("preferences-system-symbolic")
        .build();

    let gen_group = adw::PreferencesGroup::builder()
        .title("默认翻译设置")
        .build();

    let src_row = adw::ComboRow::builder().title("默认源语言").build();
    let src_labels: Vec<&str> = LANG_OPTIONS.iter().map(|(_, l)| *l).collect();
    src_row.set_model(Some(&gtk4::StringList::new(&src_labels)));
    if let Some(pos) = LANG_OPTIONS
        .iter()
        .position(|(c, _)| *c == initial_cfg.general.default_source_lang)
    {
        src_row.set_selected(pos as u32);
    }

    let tgt_row = adw::ComboRow::builder().title("默认目标语言").build();
    let tgt_labels: Vec<&str> = TARGET_LANG_OPTIONS.iter().map(|(_, l)| *l).collect();
    tgt_row.set_model(Some(&gtk4::StringList::new(&tgt_labels)));
    if let Some(pos) = TARGET_LANG_OPTIONS
        .iter()
        .position(|(c, _)| *c == initial_cfg.general.default_target_lang)
    {
        tgt_row.set_selected(pos as u32);
    }

    let backend_ids: Vec<String> = initial_cfg.backends.iter().map(|b| b.id.clone()).collect();
    let backend_names: Vec<&str> = initial_cfg.backends.iter().map(|b| b.name.as_str()).collect();

    let text_backend_row = adw::ComboRow::builder().title("默认文本翻译后端").build();
    text_backend_row.set_model(Some(&gtk4::StringList::new(&backend_names)));
    if let Some(pos) = backend_ids
        .iter()
        .position(|id| id == &initial_cfg.general.default_text_backend)
    {
        text_backend_row.set_selected(pos as u32);
    }

    let vlm_backend_row = adw::ComboRow::builder().title("默认 VLM 识图后端").build();
    vlm_backend_row.set_model(Some(&gtk4::StringList::new(&backend_names)));
    if let Some(pos) = backend_ids
        .iter()
        .position(|id| id == &initial_cfg.general.default_vlm_backend)
    {
        vlm_backend_row.set_selected(pos as u32);
    }

    let auto_copy_row = adw::SwitchRow::builder()
        .title("自动复制译文到剪贴板")
        .active(initial_cfg.general.auto_copy)
        .build();

    let tray_row = adw::SwitchRow::builder()
        .title("启用系统托盘图标（重启守护进程生效）")
        .active(initial_cfg.general.enable_tray)
        .build();

    let retention_row = adw::SpinRow::with_range(0.0, 3650.0, 1.0);
    retention_row.set_title("历史记录保留天数（0 = 永久）");
    retention_row.set_value(initial_cfg.general.history_retention_days as f64);

    gen_group.add(&src_row);
    gen_group.add(&tgt_row);
    gen_group.add(&text_backend_row);
    gen_group.add(&vlm_backend_row);
    gen_group.add(&auto_copy_row);
    gen_group.add(&tray_row);
    gen_group.add(&retention_row);
    general_page.add(&gen_group);

    let watch_group = adw::PreferencesGroup::builder()
        .title("实时监控参数")
        .build();

    let interval_row = adw::SpinRow::with_range(150.0, 5000.0, 50.0);
    interval_row.set_title("采样间隔 (ms)");
    interval_row.set_value(initial_cfg.watch.interval_ms as f64);

    let diff_row = adw::SpinRow::with_range(0.005, 0.50, 0.005);
    diff_row.set_digits(3);
    diff_row.set_title("像素变化触发阈值");
    diff_row.set_value(initial_cfg.watch.diff_threshold as f64);

    let debounce_row = adw::SpinRow::with_range(50.0, 2000.0, 50.0);
    debounce_row.set_title("打字机稳定防抖 (ms)");
    debounce_row.set_value(initial_cfg.watch.debounce_ms as f64);

    let watch_mode_row = adw::ComboRow::builder().title("默认实时输出形态").build();
    watch_mode_row.set_model(Some(&gtk4::StringList::new(&[
        "置顶字幕条 (Subtitle)",
        "原地覆盖 (Overlay)",
    ])));
    watch_mode_row.set_selected(match initial_cfg.watch.output_mode {
        WatchOutputMode::Subtitle => 0,
        WatchOutputMode::Overlay => 1,
    });

    let ctx_turns_row = adw::SpinRow::with_range(0.0, 20.0, 1.0);
    ctx_turns_row.set_title("对话上下文记忆句数");
    ctx_turns_row.set_value(initial_cfg.watch.context_turns as f64);

    watch_group.add(&interval_row);
    watch_group.add(&diff_row);
    watch_group.add(&debounce_row);
    watch_group.add(&watch_mode_row);
    watch_group.add(&ctx_turns_row);
    general_page.add(&watch_group);

    // -------------------------------------------------------------------------
    // Page 2: Engines, OCR & Network
    // -------------------------------------------------------------------------
    let engines_page = adw::PreferencesPage::builder()
        .name("engines")
        .title("引擎与网络")
        .icon_name("network-server-symbolic")
        .build();

    let net_group = adw::PreferencesGroup::builder()
        .title("网络与代理")
        .build();

    let proxy_mode_row = adw::ComboRow::builder().title("代理模式").build();
    proxy_mode_row.set_model(Some(&gtk4::StringList::new(&[
        "跟随系统环境变量",
        "直连 (禁用代理)",
        "自定义代理地址",
    ])));
    proxy_mode_row.set_selected(match initial_cfg.network.proxy_mode {
        ProxyMode::System => 0,
        ProxyMode::Direct => 1,
        ProxyMode::Custom => 2,
    });

    let proxy_url_row = adw::EntryRow::builder()
        .title("自定义代理 (http:// 或 socks5://)")
        .text(initial_cfg.network.proxy_url.as_deref().unwrap_or(""))
        .build();

    let timeout_row = adw::SpinRow::with_range(5.0, 180.0, 5.0);
    timeout_row.set_title("请求超时时间 (秒)");
    timeout_row.set_value(initial_cfg.network.request_timeout_secs as f64);

    let mirror_row = adw::EntryRow::builder()
        .title("OCR 模型下载镜像源")
        .text(&initial_cfg.network.model_mirror)
        .build();

    net_group.add(&proxy_mode_row);
    net_group.add(&proxy_url_row);
    net_group.add(&timeout_row);
    net_group.add(&mirror_row);
    engines_page.add(&net_group);

    let ocr_group = adw::PreferencesGroup::builder()
        .title("本地 PP-OCR 引擎")
        .build();

    let ocr_dev_row = adw::ComboRow::builder().title("推理设备").build();
    ocr_dev_row.set_model(Some(&gtk4::StringList::new(&[
        "CPU (零显存占用)",
        "CUDA (RTX GPU，需带 cuda 特性编译)",
    ])));
    ocr_dev_row.set_selected(match initial_cfg.ocr.device {
        OcrDevice::Cpu => 0,
        OcrDevice::Cuda => 1,
    });

    let ocr_threads_row = adw::SpinRow::with_range(1.0, 16.0, 1.0);
    ocr_threads_row.set_title("CPU 推理线程数");
    ocr_threads_row.set_value(initial_cfg.ocr.threads as f64);

    let vert_ratio_row = adw::SpinRow::with_range(1.05, 2.50, 0.05);
    vert_ratio_row.set_digits(2);
    vert_ratio_row.set_title("竖排判定高宽比阈值");
    vert_ratio_row.set_value(initial_cfg.ocr.vertical_ratio_thresh as f64);

    let mgr = ModelManager::new(models_dir(), &initial_cfg.ocr.model_pack);
    let model_st = mgr.status();
    let model_row = adw::ActionRow::builder()
        .title(format!("模型包: {}", model_st.pack))
        .subtitle(if model_st.ready {
            "状态: 已就绪".to_string()
        } else {
            format!("缺失: {:?}", model_st.missing)
        })
        .build();
    let dl_btn = gtk4::Button::with_label("下载缺失模型");
    dl_btn.set_valign(gtk4::Align::Center);
    model_row.add_suffix(&dl_btn);

    ocr_group.add(&ocr_dev_row);
    ocr_group.add(&ocr_threads_row);
    ocr_group.add(&vert_ratio_row);
    ocr_group.add(&model_row);
    engines_page.add(&ocr_group);

    // Backend editor group
    let backend_group = adw::PreferencesGroup::builder()
        .title("翻译 / VLM 后端档案配置")
        .build();

    let b_pick_row = adw::ComboRow::builder().title("选择要编辑的后端").build();
    b_pick_row.set_model(Some(&gtk4::StringList::new(&backend_names)));
    b_pick_row.set_selected(0);

    let b_enabled_row = adw::SwitchRow::builder().title("启用该后端").build();
    let b_vlm_row = adw::SwitchRow::builder().title("支持 VLM 识图精翻").build();
    let b_url_row = adw::EntryRow::builder().title("Base URL").build();
    let b_key_row = adw::PasswordEntryRow::builder().title("API Key").build();
    let b_model_row = adw::EntryRow::builder().title("Model 名称").build();
    let b_prompt_row = adw::EntryRow::builder().title("自定义 System Prompt（留空用默认）").build();

    let active_backend_idx = Rc::new(RefCell::new(0usize));
    let load_backend_fields = {
        let working_cfg = working_cfg.clone();
        let b_enabled = b_enabled_row.clone();
        let b_vlm = b_vlm_row.clone();
        let b_url = b_url_row.clone();
        let b_key = b_key_row.clone();
        let b_model = b_model_row.clone();
        let b_prompt = b_prompt_row.clone();
        move |idx: usize| {
            let cfg = working_cfg.borrow();
            if let Some(b) = cfg.backends.get(idx) {
                b_enabled.set_active(b.enabled);
                b_vlm.set_active(b.supports_vlm);
                b_url.set_text(b.base_url.as_deref().unwrap_or(""));
                b_key.set_text(b.api_key.as_deref().unwrap_or(""));
                b_model.set_text(b.model.as_deref().unwrap_or(""));
                b_prompt.set_text(b.system_prompt.as_deref().unwrap_or(""));
            }
        }
    };
    let flush_backend_fields = {
        let working_cfg = working_cfg.clone();
        let b_enabled = b_enabled_row.clone();
        let b_vlm = b_vlm_row.clone();
        let b_url = b_url_row.clone();
        let b_key = b_key_row.clone();
        let b_model = b_model_row.clone();
        let b_prompt = b_prompt_row.clone();
        move |idx: usize| {
            let mut cfg = working_cfg.borrow_mut();
            if let Some(b) = cfg.backends.get_mut(idx) {
                b.enabled = b_enabled.is_active();
                b.supports_vlm = b_vlm.is_active();
                b.base_url = non_empty(b_url.text().as_str());
                b.api_key = non_empty(b_key.text().as_str());
                b.model = non_empty(b_model.text().as_str());
                b.system_prompt = non_empty(b_prompt.text().as_str());
            }
        }
    };

    load_backend_fields(0);
    {
        let idx_ref = active_backend_idx.clone();
        let flush = flush_backend_fields.clone();
        let load = load_backend_fields.clone();
        b_pick_row.connect_selected_notify(move |row| {
            let old = *idx_ref.borrow();
            flush(old);
            let next = row.selected() as usize;
            *idx_ref.borrow_mut() = next;
            load(next);
        });
    }

    backend_group.add(&b_pick_row);
    backend_group.add(&b_enabled_row);
    backend_group.add(&b_vlm_row);
    backend_group.add(&b_url_row);
    backend_group.add(&b_key_row);
    backend_group.add(&b_model_row);
    backend_group.add(&b_prompt_row);
    engines_page.add(&backend_group);

    // Save button action row on both Page 1 and Page 2 for easy access
    let save_group_1 = adw::PreferencesGroup::new();
    let save_btn_1 = gtk4::Button::with_label("保存全部设置并即时生效");
    save_btn_1.add_css_class("suggested-action");
    save_btn_1.add_css_class("pill");
    save_group_1.add(&save_btn_1);
    general_page.add(&save_group_1);

    let save_group_2 = adw::PreferencesGroup::new();
    let save_btn_2 = gtk4::Button::with_label("保存全部设置并即时生效");
    save_btn_2.add_css_class("suggested-action");
    save_btn_2.add_css_class("pill");
    save_group_2.add(&save_btn_2);
    engines_page.add(&save_group_2);

    let do_save = {
        let working_cfg = working_cfg.clone();
        let active_backend_idx = active_backend_idx.clone();
        let flush_backend_fields = flush_backend_fields.clone();
        let win = win.clone();
        let on_saved = on_saved.clone();
        let backend_ids = backend_ids.clone();

        let src_row = src_row.clone();
        let tgt_row = tgt_row.clone();
        let text_backend_row = text_backend_row.clone();
        let vlm_backend_row = vlm_backend_row.clone();
        let auto_copy_row = auto_copy_row.clone();
        let tray_row = tray_row.clone();
        let retention_row = retention_row.clone();

        let interval_row = interval_row.clone();
        let diff_row = diff_row.clone();
        let debounce_row = debounce_row.clone();
        let watch_mode_row = watch_mode_row.clone();
        let ctx_turns_row = ctx_turns_row.clone();

        let proxy_mode_row = proxy_mode_row.clone();
        let proxy_url_row = proxy_url_row.clone();
        let timeout_row = timeout_row.clone();
        let mirror_row = mirror_row.clone();

        let ocr_dev_row = ocr_dev_row.clone();
        let ocr_threads_row = ocr_threads_row.clone();
        let vert_ratio_row = vert_ratio_row.clone();

        Rc::new(move || {
            let cur_idx = *active_backend_idx.borrow();
            flush_backend_fields(cur_idx);

            let new_cfg = {
                let mut cfg = working_cfg.borrow_mut();
                cfg.general.default_source_lang = LANG_OPTIONS
                    .get(src_row.selected() as usize)
                    .map(|(c, _)| (*c).to_string())
                    .unwrap_or_else(|| "auto".into());
                cfg.general.default_target_lang = TARGET_LANG_OPTIONS
                    .get(tgt_row.selected() as usize)
                    .map(|(c, _)| (*c).to_string())
                    .unwrap_or_else(|| "zh-CN".into());
                if let Some(id) = backend_ids.get(text_backend_row.selected() as usize) {
                    cfg.general.default_text_backend = id.clone();
                }
                if let Some(id) = backend_ids.get(vlm_backend_row.selected() as usize) {
                    cfg.general.default_vlm_backend = id.clone();
                }
                cfg.general.auto_copy = auto_copy_row.is_active();
                cfg.general.enable_tray = tray_row.is_active();
                cfg.general.history_retention_days = retention_row.value().round() as u32;

                cfg.watch.interval_ms = interval_row.value().round() as u64;
                cfg.watch.diff_threshold = diff_row.value() as f32;
                cfg.watch.debounce_ms = debounce_row.value().round() as u64;
                cfg.watch.output_mode = if watch_mode_row.selected() == 1 {
                    WatchOutputMode::Overlay
                } else {
                    WatchOutputMode::Subtitle
                };
                cfg.watch.context_turns = ctx_turns_row.value().round() as usize;

                cfg.network.proxy_mode = match proxy_mode_row.selected() {
                    1 => ProxyMode::Direct,
                    2 => ProxyMode::Custom,
                    _ => ProxyMode::System,
                };
                cfg.network.proxy_url = non_empty(proxy_url_row.text().as_str());
                cfg.network.request_timeout_secs = timeout_row.value().round() as u64;
                let mirror = mirror_row.text().trim().to_string();
                if !mirror.is_empty() {
                    cfg.network.model_mirror = mirror;
                }

                cfg.ocr.device = if ocr_dev_row.selected() == 1 {
                    OcrDevice::Cuda
                } else {
                    OcrDevice::Cpu
                };
                cfg.ocr.threads = ocr_threads_row.value().round() as usize;
                cfg.ocr.vertical_ratio_thresh = vert_ratio_row.value() as f32;
                cfg.clone()
            };

            match save_config(&config_path(), &new_cfg) {
                Ok(()) => {
                    on_saved(new_cfg);
                    win.add_toast(adw::Toast::new("设置已保存并生效"));
                }
                Err(e) => {
                    win.add_toast(adw::Toast::new(&format!("保存失败: {e}")));
                }
            }
        })
    };

    let s1 = do_save.clone();
    save_btn_1.connect_clicked(move |_| s1());
    let s2 = do_save.clone();
    save_btn_2.connect_clicked(move |_| s2());

    // Download missing OCR models handler
    {
        let working_cfg = working_cfg.clone();
        let mirror_row = mirror_row.clone();
        let model_row = model_row.clone();
        let rt = rt.clone();
        dl_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            model_row.set_subtitle("正在下载模型...");
            let mut net = working_cfg.borrow().network.clone();
            let mirror = mirror_row.text().trim().to_string();
            if !mirror.is_empty() {
                net.model_mirror = mirror;
            }
            let pack = working_cfg.borrow().ocr.model_pack.clone();
            let mr = model_row.clone();
            let b = btn.clone();
            let rt_bg = rt.clone();
            glib::spawn_future_local(async move {
                let res = rt_bg
                    .spawn(async move {
                        let mgr = ModelManager::new(models_dir(), pack);
                        mgr.download_missing(&net, None, |_| {}).await
                    })
                    .await;
                b.set_sensitive(true);
                match res {
                    Ok(Ok(st)) if st.ready => mr.set_subtitle("状态: 已就绪"),
                    Ok(Ok(st)) => mr.set_subtitle(&format!("仍缺失: {:?}", st.missing)),
                    Ok(Err(e)) => mr.set_subtitle(&format!("下载失败: {e}")),
                    Err(e) => mr.set_subtitle(&format!("下载异常: {e}")),
                }
            });
        });
    }

    // -------------------------------------------------------------------------
    // Page 3: Glossary Management
    // -------------------------------------------------------------------------
    let glossary_page = build_glossary_page(db, &win);

    win.add(&general_page);
    win.add(&engines_page);
    win.add(&glossary_page);

    if let Some(page_name) = initial_page {
        win.set_visible_page_name(page_name);
    }

    win.present();
}

fn build_glossary_page(db: Arc<StorageDb>, win: &adw::PreferencesWindow) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .name("glossary")
        .title("术语表")
        .icon_name("accessories-dictionary-symbolic")
        .build();

    let prof_group = adw::PreferencesGroup::builder()
        .title("术语表方案（自动匹配注入 LLM / VLM 提示词）")
        .build();

    let active_row = adw::ComboRow::builder().title("当前激活方案").build();
    let new_prof_row = adw::EntryRow::builder().title("新建方案名称").build();
    let create_prof_btn = gtk4::Button::with_label("新建");
    create_prof_btn.set_valign(gtk4::Align::Center);
    new_prof_row.add_suffix(&create_prof_btn);

    let del_prof_btn = gtk4::Button::with_label("删除当前激活方案");
    del_prof_btn.add_css_class("destructive-action");

    prof_group.add(&active_row);
    prof_group.add(&new_prof_row);
    prof_group.add(&del_prof_btn);
    page.add(&prof_group);

    let add_group = adw::PreferencesGroup::builder()
        .title("向当前激活方案添加词条")
        .build();
    let src_term_row = adw::EntryRow::builder().title("原文术语（如：桜）").build();
    let tgt_term_row = adw::EntryRow::builder().title("目标译名（如：小樱）").build();
    let note_row = adw::EntryRow::builder().title("设定备注（可选，如：女主）").build();
    let add_term_btn = gtk4::Button::with_label("添加词条");
    add_term_btn.add_css_class("suggested-action");

    add_group.add(&src_term_row);
    add_group.add(&tgt_term_row);
    add_group.add(&note_row);
    add_group.add(&add_term_btn);
    page.add(&add_group);

    let terms_group = adw::PreferencesGroup::builder()
        .title("词条列表")
        .build();
    let terms_list = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .build();
    terms_list.add_css_class("boxed-list");
    terms_group.add(&terms_list);
    page.add(&terms_group);

    let profile_ids: Rc<RefCell<Vec<Option<i64>>>> = Rc::new(RefCell::new(vec![None]));
    let syncing_combo = Rc::new(RefCell::new(false));

    let refresh_terms: Rc<dyn Fn(Option<i64>)> = {
        let db = db.clone();
        let terms_list = terms_list.clone();
        Rc::new(move |active_id| {
            while let Some(ch) = terms_list.first_child() {
                terms_list.remove(&ch);
            }
            let Some(pid) = active_id else {
                return;
            };
            let terms = db.glossary_list_terms(pid).unwrap_or_default();
            for term in terms {
                let row = adw::ActionRow::builder()
                    .title(format!("{} → {}", term.source_term, term.target_term))
                    .subtitle(term.note.as_deref().unwrap_or(""))
                    .build();
                let del_btn = gtk4::Button::with_label("删除");
                del_btn.set_valign(gtk4::Align::Center);
                let db_del = db.clone();
                let tid = term.id;
                let lb = terms_list.clone();
                let row_ref = row.clone();
                del_btn.connect_clicked(move |_| {
                    if db_del.glossary_delete_term(tid).is_ok() {
                        lb.remove(&row_ref);
                    }
                });
                row.add_suffix(&del_btn);
                terms_list.append(&row);
            }
        })
    };

    let refresh_profiles: Rc<dyn Fn()> = {
        let db = db.clone();
        let active_row = active_row.clone();
        let profile_ids = profile_ids.clone();
        let syncing = syncing_combo.clone();
        let refresh_terms = refresh_terms.clone();
        Rc::new(move || {
            *syncing.borrow_mut() = true;
            let profiles = db.glossary_list_profiles().unwrap_or_default();
            let mut ids = vec![None];
            let mut labels = vec!["不启用术语表".to_string()];
            let mut selected_idx = 0u32;
            let mut active_id = None;

            for p in profiles {
                if p.is_active {
                    selected_idx = ids.len() as u32;
                    active_id = Some(p.id);
                }
                ids.push(Some(p.id));
                labels.push(p.name);
            }
            *profile_ids.borrow_mut() = ids;
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            active_row.set_model(Some(&gtk4::StringList::new(&refs)));
            active_row.set_selected(selected_idx);
            *syncing.borrow_mut() = false;
            refresh_terms(active_id);
        })
    };

    refresh_profiles();

    {
        let db = db.clone();
        let profile_ids = profile_ids.clone();
        let syncing = syncing_combo.clone();
        let refresh_terms = refresh_terms.clone();
        active_row.connect_selected_notify(move |row| {
            if *syncing.borrow() {
                return;
            }
            let pid = profile_ids
                .borrow()
                .get(row.selected() as usize)
                .copied()
                .flatten();
            let _ = db.glossary_set_active_profile(pid);
            refresh_terms(pid);
        });
    }

    {
        let db = db.clone();
        let new_prof = new_prof_row.clone();
        let refresh = refresh_profiles.clone();
        let win_t = win.clone();
        create_prof_btn.connect_clicked(move |_| {
            let name = new_prof.text().trim().to_string();
            if name.is_empty() {
                return;
            }
            match db.glossary_create_profile(&name) {
                Ok(pid) => {
                    let _ = db.glossary_set_active_profile(Some(pid));
                    new_prof.set_text("");
                    refresh();
                }
                Err(e) => win_t.add_toast(adw::Toast::new(&format!("创建失败: {e}"))),
            }
        });
    }

    {
        let db = db.clone();
        let profile_ids = profile_ids.clone();
        let active_row = active_row.clone();
        let refresh = refresh_profiles.clone();
        del_prof_btn.connect_clicked(move |_| {
            let pid = profile_ids
                .borrow()
                .get(active_row.selected() as usize)
                .copied()
                .flatten();
            if let Some(id) = pid {
                let _ = db.glossary_delete_profile(id);
                refresh();
            }
        });
    }

    {
        let db = db.clone();
        let profile_ids = profile_ids.clone();
        let active_row = active_row.clone();
        let src_r = src_term_row.clone();
        let tgt_r = tgt_term_row.clone();
        let note_r = note_row.clone();
        let refresh_terms = refresh_terms.clone();
        let win_t = win.clone();
        add_term_btn.connect_clicked(move |_| {
            let pid = profile_ids
                .borrow()
                .get(active_row.selected() as usize)
                .copied()
                .flatten();
            let Some(id) = pid else {
                win_t.add_toast(adw::Toast::new("请先新建并选中一个术语表方案"));
                return;
            };
            let s = src_r.text().to_string();
            let t = tgt_r.text().to_string();
            let n = note_r.text().to_string();
            match db.glossary_add_term(id, &s, &t, Some(&n)) {
                Ok(_) => {
                    src_r.set_text("");
                    tgt_r.set_text("");
                    note_r.set_text("");
                    refresh_terms(Some(id));
                }
                Err(e) => win_t.add_toast(adw::Toast::new(&format!("添加失败: {e}"))),
            }
        });
    }

    page
}

fn non_empty(s: &str) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}
