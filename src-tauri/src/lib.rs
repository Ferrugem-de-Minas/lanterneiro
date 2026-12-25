//! Lanterneiro: núcleo em Rust do app Tauri.

pub mod audit;
pub mod claude;
pub mod commands;
pub mod db;
pub mod env_check;
pub mod env_path;
pub mod events;
pub mod git;
pub mod mcp;
pub mod icons;
pub mod models;
pub mod notify;
pub mod pipeline;
pub mod preview;
pub mod process;
pub mod prompts;
pub mod providers;
pub mod bitbucket;
pub mod queue;
pub mod scheduler;
pub mod settings;
pub mod state;
pub mod tray;
pub mod updater;
pub mod verify;

use std::sync::{Arc, RwLock};

use tauri::{Manager, RunEvent, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};

use crate::db::Db;
use crate::events::Events;
use crate::preview::Previews;
use crate::queue::Queue;
use crate::state::{AppState, Paths};

/// Argumento passado pelo início automático: abre direto na bandeja.
pub const MINIMIZED_ARG: &str = "--minimized";

pub fn run() {
    tauri::Builder::default()
        // Precisa ser o primeiro plugin: uma segunda instância só foca a janela
        // (dois agendadores no mesmo banco duplicariam os jobs).
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| tray::show_main(app)))
        .plugin(
            tauri_plugin_log::Builder::new()
                .level(log::LevelFilter::Info)
                .target(tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::LogDir { file_name: None }))
                .target(tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout))
                .build(),
        )
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec![MINIMIZED_ARG])))
        .setup(|app| {
            let handle = app.handle().clone();
            let data_dir = app.path().app_data_dir()?;
            let worktrees_dir = data_dir.join("worktrees");
            std::fs::create_dir_all(&worktrees_dir)?;

            let db = Db::open(&data_dir.join("maintainer.db"))?;
            let mut settings = db.load_settings()?;
            env_path::fix_path(settings.extra_path.as_deref());

            let recovered = db.recover_interrupted()?;
            if recovered > 0 {
                log::info!("{recovered} job(s) interrompido(s) recuperado(s)");
            }

            // Primeira execução: liga o início automático com o sistema.
            if !settings.autostart_initialized {
                if let Err(e) = handle.autolaunch().enable() {
                    log::warn!("não foi possível ativar o início automático: {e}");
                }
                settings.autostart_initialized = true;
                db.save_settings(&settings)?;
            }

            let events = Events::new(handle.clone());
            let shared = Arc::new(RwLock::new(settings.clone()));
            let queue = Queue::new(db.clone(), events.clone(), shared.clone(), worktrees_dir.clone());
            let paths = Paths { attachments_dir: data_dir.join("attachments"), icons_dir: data_dir.join("icons"), data_dir, worktrees_dir };
            let previews = Previews::new(db.clone(), events.clone(), paths.data_dir.join("previews"), paths.attachments_dir.clone());
            let watcher = previews.clone();
            queue.on_finished(move |job| {
                let p = watcher.clone();
                tauri::async_runtime::spawn(async move { p.after_job(job).await });
            });
            let state = AppState { db: db.clone(), events, settings: shared, queue: queue.clone(), previews, paths };
            app.manage(state.clone());
            icons::fill_missing(&state);

            app.manage(mcp::McpState::default());
            mcp::start(&handle);
            tray::create(&handle, settings.paused)?;
            tray::refresh(&handle, &db);
            queue.start();
            scheduler::start(state);
            updater::start(&handle);

            let minimized = std::env::args().any(|a| a == MINIMIZED_ARG);
            if !minimized {
                tray::show_main(&handle);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Fechar a janela só esconde: o agendador continua na bandeja.
            match event {
                WindowEvent::CloseRequested { api, .. } if window.label() == "main" => {
                    api.prevent_close();
                    let _ = window.hide();
                }
                WindowEvent::Destroyed => {
                    if let Some(state) = window.try_state::<AppState>() {
                        state.previews.window_closed(window.label());
                    }
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_repos,
            commands::add_repo,
            commands::update_repo,
            commands::remove_repo,
            commands::scan_repo,
            commands::scan_all,
            commands::create_request,
            commands::save_attachment,
            commands::read_attachment,
            commands::paste_image,
            commands::read_image,
            commands::get_messages,
            commands::send_message,
            commands::approve_plan,
            commands::get_diff,
            commands::list_issues,
            commands::pr_info,
            commands::merge_pr,
            commands::resolve_comments,
            commands::resolve_conflicts,
            commands::get_preview,
            commands::start_preview,
            commands::stop_preview,
            commands::open_preview,
            commands::capture_preview,
            commands::suggest_run,
            commands::rename_company,
            commands::repo_icon,
            commands::set_repo_icon,
            commands::list_jobs,
            commands::get_job,
            commands::get_job_logs,
            commands::cancel_job,
            commands::retry_job,
            commands::delete_job,
            commands::get_settings,
            commands::save_settings,
            commands::get_autostart,
            commands::set_autostart,
            commands::check_environment,
            commands::set_bitbucket_token,
            commands::app_info,
            mcp::mcp_command,
            mcp::mcp_attention,
            mcp::mcp_ready,
            mcp::mcp_reply,
        ])
        .build(tauri::generate_context!())
        .expect("erro ao iniciar o Lanterneiro")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                mcp::stop();
                if let Some(state) = app.try_state::<AppState>() {
                    state.previews.kill_now();
                }
                updater::install_on_exit(app);
            }
            // Sem janelas visíveis o app continua vivo na bandeja; só sai pelo menu "Sair".
            if let RunEvent::ExitRequested { api, code, .. } = event {
                if code.is_none() {
                    api.prevent_exit();
                }
            }
        });
}
