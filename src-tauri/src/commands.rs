//! Comandos expostos ao frontend via `invoke`.

use std::path::PathBuf;

use tauri::{AppHandle, State};
use tauri_plugin_autostart::ManagerExt;

use crate::env_check::{self, ToolStatus};
use crate::git;
use crate::models::*;
use crate::scheduler;
use crate::settings::Settings;
use crate::state::AppState;
use crate::verify;

type CmdResult<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    format!("{e:#}")
}

fn view(state: &AppState, repo: Repo, s: &Settings) -> RepoView {
    let (open_prs, active_jobs, last_job_status) = state.db.repo_stats(repo.id).unwrap_or((0, 0, None));
    let next = (repo.enabled && repo.scan_enabled && !s.paused)
        .then(|| scheduler::next_scan_at(&repo, s.scan_weekday, s.scan_hour));
    RepoView { repo, open_prs, active_jobs, last_job_status, next_scan_at: next }
}

#[tauri::command]
pub fn list_repos(state: State<'_, AppState>) -> CmdResult<Vec<RepoView>> {
    let s = state.settings();
    Ok(state.db.list_repos().map_err(err)?.into_iter().map(|r| view(&state, r, &s)).collect())
}

#[tauri::command]
pub async fn add_repo(state: State<'_, AppState>, path: String, scan_now: bool) -> CmdResult<RepoView> {
    let info = git::inspect(&PathBuf::from(path.trim())).await.map_err(err)?;
    let top = info.toplevel.to_string_lossy().into_owned();
    if state.db.find_repo_by_path(&top).map_err(err)?.is_some() {
        return Err(format!("{top} já está cadastrado"));
    }
    if info.remote_url.is_none() {
        return Err("o repositório não tem remote `origin`; sem ele não dá para abrir PRs".into());
    }
    let test = verify::suggest_test_command(&info.toplevel);
    let repo = state
        .db
        .insert_repo(&info.name, &top, info.remote_url.as_deref(), info.provider, info.default_branch.as_deref(), test.as_deref())
        .map_err(err)?;
    if scan_now {
        state.queue.enqueue_scan(&repo, Trigger::Manual).map_err(err)?;
    }
    state.events.repos_changed();
    let repo = state.db.get_repo(repo.id).map_err(err)?;
    Ok(view(&state, repo, &state.settings()))
}

#[tauri::command]
pub fn update_repo(state: State<'_, AppState>, id: i64, patch: RepoPatch) -> CmdResult<RepoView> {
    let repo = state.db.update_repo(id, patch).map_err(err)?;
    state.events.repos_changed();
    Ok(view(&state, repo, &state.settings()))
}

#[tauri::command]
pub fn remove_repo(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    if state.queue.has_running_for_repo(id) {
        return Err("há um job rodando neste repositório; cancele-o antes de remover".into());
    }
    state.db.delete_repo(id).map_err(err)?;
    state.events.repos_changed();
    Ok(())
}

#[tauri::command]
pub fn scan_repo(state: State<'_, AppState>, id: i64) -> CmdResult<Option<Job>> {
    let repo = state.db.get_repo(id).map_err(err)?;
    state.queue.enqueue_scan(&repo, Trigger::Manual).map_err(err)
}

#[tauri::command]
pub fn scan_all(state: State<'_, AppState>) -> CmdResult<usize> {
    Ok(crate::tray::scan_all(&state))
}

#[tauri::command]
pub fn create_request(
    state: State<'_, AppState>,
    repo_id: i64,
    kind: JobKind,
    title: String,
    description: String,
) -> CmdResult<Job> {
    if kind == JobKind::VulnScan {
        return Err("use scan_repo para varreduras".into());
    }
    let title = title.trim().to_string();
    if title.is_empty() {
        return Err("informe um título".into());
    }
    state.db.get_repo(repo_id).map_err(err)?;
    state
        .queue
        .enqueue(NewJob {
            repo_id,
            kind,
            trigger: Trigger::Request,
            title,
            description: Some(description.trim().to_string()).filter(|d| !d.is_empty()),
        })
        .map_err(err)
}

#[tauri::command]
pub fn list_jobs(state: State<'_, AppState>, repo_id: Option<i64>, limit: Option<u32>) -> CmdResult<Vec<Job>> {
    state.db.list_jobs(repo_id, limit.unwrap_or(200).min(1000)).map_err(err)
}

#[tauri::command]
pub fn get_job(state: State<'_, AppState>, id: i64) -> CmdResult<Job> {
    state.db.get_job(id).map_err(err)
}

#[tauri::command]
pub fn get_job_logs(state: State<'_, AppState>, id: i64, after_id: Option<i64>) -> CmdResult<Vec<LogLine>> {
    state.db.logs(id, after_id.unwrap_or(0), 5000).map_err(err)
}

#[tauri::command]
pub fn cancel_job(state: State<'_, AppState>, id: i64) -> CmdResult<bool> {
    state.queue.cancel(id).map_err(err)
}

#[tauri::command]
pub fn retry_job(state: State<'_, AppState>, id: i64) -> CmdResult<Job> {
    let old = state.db.get_job(id).map_err(err)?;
    if !old.status.is_terminal() {
        return Err("o job ainda está na fila ou rodando".into());
    }
    state
        .queue
        .enqueue(NewJob {
            repo_id: old.repo_id,
            kind: old.kind,
            trigger: Trigger::Retry,
            title: old.title,
            description: old.description,
        })
        .map_err(err)
}

#[tauri::command]
pub fn delete_job(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    let job = state.db.get_job(id).map_err(err)?;
    if !job.status.is_terminal() {
        return Err("cancele o job antes de removê-lo do histórico".into());
    }
    state.db.delete_job(id).map_err(err)?;
    state.events.repos_changed();
    Ok(())
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state.settings()
}

#[tauri::command]
pub fn save_settings(state: State<'_, AppState>, settings: Settings) -> CmdResult<Settings> {
    let s = state.save_settings(settings).map_err(err)?;
    state.events.repos_changed();
    Ok(s)
}

#[tauri::command]
pub fn get_autostart(app: AppHandle) -> CmdResult<bool> {
    app.autolaunch().is_enabled().map_err(err)
}

#[tauri::command]
pub fn set_autostart(app: AppHandle, enabled: bool) -> CmdResult<bool> {
    let al = app.autolaunch();
    if enabled { al.enable() } else { al.disable() }.map_err(err)?;
    al.is_enabled().map_err(err)
}

#[tauri::command]
pub async fn check_environment(state: State<'_, AppState>) -> CmdResult<Vec<ToolStatus>> {
    Ok(env_check::check(&state.settings()).await)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub data_dir: String,
    pub running_jobs: usize,
}

#[tauri::command]
pub fn app_info(app: AppHandle, state: State<'_, AppState>) -> AppInfo {
    AppInfo {
        version: app.package_info().version.to_string(),
        data_dir: state.paths.data_dir.to_string_lossy().into_owned(),
        running_jobs: state.queue.running_count(),
    }
}
