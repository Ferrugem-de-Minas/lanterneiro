//! Ícone na bandeja: o app continua rodando com a janela fechada.

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

use crate::db::Db;
use crate::models::{JobStatus, Trigger};
use crate::state::AppState;

pub const TRAY_ID: &str = "main-tray";

pub fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

pub fn create(app: &AppHandle, paused: bool) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Abrir Lanterneiro", true, None::<&str>)?;
    let new = MenuItem::with_id(app, "new_request", "Novo pedido", true, None::<&str>)?;
    let scan = MenuItem::with_id(app, "scan_all", "Verificar segurança agora", true, None::<&str>)?;
    let pause = CheckMenuItem::with_id(app, "pause", "Pausar verificações de segurança", true, paused, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "Sair", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &new, &scan, &pause, &sep, &quit])?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Lanterneiro")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "open" => show_main(app),
            "new_request" => {
                show_main(app);
                app.state::<AppState>().events.emit("new-request", ());
            }
            "scan_all" => {
                let state = app.state::<AppState>();
                let n = scan_all(&state);
                crate::notify::send(Some(app), "Verificação de segurança iniciada", &format!("{n} repositório(s) na fila."));
            }
            "pause" => {
                let state = app.state::<AppState>();
                let mut s = state.settings();
                s.paused = !s.paused;
                let _ = pause.set_checked(s.paused);
                let _ = state.save_settings(s);
                state.events.emit("settings-changed", ());
            }
            "quit" => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let state = app.state::<AppState>();
                    state.previews.shutdown().await;
                    state.queue.shutdown().await;
                    app.exit(0);
                });
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

/// Enfileira varredura nos repositórios ativos que usam a verificação de segurança.
pub fn scan_all(state: &AppState) -> usize {
    let repos = state.db.list_repos().unwrap_or_default();
    repos
        .iter()
        .filter(|r| r.enabled && r.scan_enabled)
        .filter(|r| matches!(state.queue.enqueue_scan(r, Trigger::Manual), Ok(Some(_))))
        .count()
}

/// Mostra no tooltip o que espera por você: perguntas e PRs para revisar.
pub fn refresh(app: &AppHandle, db: &Db) {
    let open = db.count_with_status(JobStatus::PrOpen).unwrap_or(0) + db.count_with_status(JobStatus::WaitingUser).unwrap_or(0);
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let tip = match open {
            0 => "Lanterneiro".to_string(),
            1 => "Lanterneiro: 1 pedido espera por você".to_string(),
            n => format!("Lanterneiro: {n} pedidos esperam por você"),
        };
        let _ = tray.set_tooltip(Some(tip));
    }
}
