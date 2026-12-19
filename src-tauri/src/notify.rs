//! Notificações nativas do sistema (Central de Notificações, toast do Windows,
//! libnotify no Linux).

use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

pub fn send(app: Option<&AppHandle>, title: &str, body: &str) {
    let Some(app) = app else { return };
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        log::warn!("falha ao exibir notificação: {e}");
    }
}
