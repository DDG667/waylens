use crate::app::UiEvent;
use ksni::TrayMethods;

pub struct WaylensTray {
    tx: async_channel::Sender<UiEvent>,
}

impl WaylensTray {
    fn emit(&self, evt: UiEvent) {
        let _ = self.tx.try_send(evt);
    }
}

impl ksni::Tray for WaylensTray {
    fn id(&self) -> String {
        "io.github.waylens".into()
    }

    fn icon_name(&self) -> String {
        "accessories-dictionary".into()
    }

    fn title(&self) -> String {
        "WayLens 屏幕翻译".into()
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;

        vec![
            StandardItem {
                label: "框选翻译 (Capture)".into(),
                activate: Box::new(|this: &mut Self| this.emit(UiEvent::Capture)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "选词直译 (Selection)".into(),
                activate: Box::new(|this: &mut Self| this.emit(UiEvent::Selection)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "原地覆盖 (Overlay)".into(),
                activate: Box::new(|this: &mut Self| this.emit(UiEvent::Overlay)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "钉住实时监控 (Watch)".into(),
                activate: Box::new(|this: &mut Self| this.emit(UiEvent::Watch)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "暂停 / 继续监控".into(),
                activate: Box::new(|this: &mut Self| this.emit(UiEvent::ToggleWatchPause)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "停止监控 / 关闭覆盖".into(),
                activate: Box::new(|this: &mut Self| {
                    this.emit(UiEvent::StopWatch);
                    this.emit(UiEvent::CloseOverlay);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "翻译历史与缓存".into(),
                activate: Box::new(|this: &mut Self| this.emit(UiEvent::OpenHistory)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "偏好设置".into(),
                activate: Box::new(|this: &mut Self| this.emit(UiEvent::OpenSettings)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "术语表管理".into(),
                activate: Box::new(|this: &mut Self| this.emit(UiEvent::OpenGlossary)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "重载配置".into(),
                activate: Box::new(|this: &mut Self| this.emit(UiEvent::ReloadConfig)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "退出 WayLens".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|this: &mut Self| this.emit(UiEvent::Shutdown)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

pub async fn spawn_tray(tx: async_channel::Sender<UiEvent>) -> Option<ksni::Handle<WaylensTray>> {
    let tray = WaylensTray { tx };
    match tray.spawn().await {
        Ok(handle) => {
            tracing::info!("StatusNotifierItem system tray registered");
            Some(handle)
        }
        Err(err) => {
            tracing::warn!(error = %err, "failed to register StatusNotifierItem tray; continuing headless");
            None
        }
    }
}
