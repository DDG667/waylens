use gtk4::gdk;

const WAYLENS_CSS: &str = r#"
window.waylens-transparent {
    background-color: transparent;
    background-image: none;
    box-shadow: none;
}

.waylens-pill {
    background-color: rgba(15, 23, 42, 0.90);
    color: #f8fafc;
    border-radius: 999px;
    border: 1px solid rgba(148, 163, 184, 0.35);
    padding: 4px 10px;
}

.waylens-subtitle-box {
    background-color: rgba(10, 15, 28, 0.86);
    color: #f8fafc;
    border-radius: 12px;
    border: 1px solid rgba(148, 163, 184, 0.28);
    padding: 10px 16px;
}

.waylens-pill button,
.waylens-subtitle-box button {
    min-height: 24px;
    padding: 2px 8px;
}

.waylens-subtitle-source {
    color: rgba(203, 213, 225, 0.85);
    font-size: 12px;
}

.waylens-subtitle-text {
    color: #f8fafc;
    font-size: 18px;
    font-weight: 600;
}

.waylens-status-label {
    color: rgba(148, 163, 184, 0.95);
    font-size: 11px;
}
"#;

pub fn install_css() {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let provider = gtk4::CssProvider::new();
    provider.load_from_string(WAYLENS_CSS);
    gtk4::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}
