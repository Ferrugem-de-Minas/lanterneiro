//! Comandos expostos ao frontend via `invoke`.

use std::path::PathBuf;

use tauri::{AppHandle, State};
use tauri_plugin_autostart::ManagerExt;

use crate::env_check::{self, ToolStatus};
use crate::git;
use crate::models::*;
use crate::providers::{self, Issue, PrChecks};
use crate::queue::FirstMessage;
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
    attachments: Vec<String>,
    issue_url: Option<String>,
    plan_first: bool,
) -> CmdResult<Job> {
    if kind == JobKind::VulnScan {
        return Err("use scan_repo para varreduras".into());
    }
    let title = title.trim().to_string();
    if title.is_empty() {
        return Err("informe um título".into());
    }
    state.db.get_repo(repo_id).map_err(err)?;
    let description = Some(description.trim().to_string()).filter(|d| !d.is_empty());
    let text = match &description {
        // A interface tira o título do começo do próprio texto.
        Some(d) if d.starts_with(title.trim_end_matches('…')) => d.clone(),
        Some(d) => format!("{title}\n\n{d}"),
        None => title.clone(),
    };
    let first = FirstMessage { text, attachments: own_attachments(&state, attachments)? };
    let new = NewJob { repo_id, kind, trigger: Trigger::Request, title, description, issue_url, plan_first };
    state.queue.enqueue_request(new, first).map_err(err)
}

/// Só aceita anexos que o próprio app guardou.
fn own_attachments(state: &AppState, paths: Vec<String>) -> CmdResult<Vec<String>> {
    let dir = state.paths.attachments_dir.canonicalize().unwrap_or_else(|_| state.paths.attachments_dir.clone());
    for p in &paths {
        if !PathBuf::from(p).canonicalize().is_ok_and(|p| p.starts_with(&dir)) {
            return Err(format!("anexo não encontrado: {p}"));
        }
    }
    Ok(paths)
}

/// Guarda uma imagem colada ou escolhida e devolve o caminho dela.
#[tauri::command]
pub fn save_attachment(state: State<'_, AppState>, request: tauri::ipc::Request<'_>) -> CmdResult<String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let bytes: Vec<u8> = match request.body() {
        tauri::ipc::InvokeBody::Raw(b) => b.clone(),
        tauri::ipc::InvokeBody::Json(v) => serde_json::from_value(v.clone()).map_err(err)?,
    };
    if bytes.len() > 10 * 1024 * 1024 {
        return Err("a imagem passa de 10 MB".into());
    }
    let ext = image_type(&bytes).ok_or("só imagens PNG, JPEG, GIF ou WebP")?;
    std::fs::create_dir_all(&state.paths.attachments_dir).map_err(err)?;
    let name = format!("{}-{}.{ext}", chrono::Utc::now().timestamp_millis(), N.fetch_add(1, Ordering::Relaxed));
    let path = state.paths.attachments_dir.join(name);
    std::fs::write(&path, bytes).map_err(err)?;
    Ok(path.to_string_lossy().into_owned())
}

fn image_type(b: &[u8]) -> Option<&'static str> {
    match b {
        [0x89, b'P', b'N', b'G', ..] => Some("png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("jpg"),
        [b'G', b'I', b'F', b'8', ..] => Some("gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("webp"),
        _ => None,
    }
}

#[tauri::command]
pub fn read_attachment(state: State<'_, AppState>, path: String) -> CmdResult<tauri::ipc::Response> {
    let path = own_attachments(&state, vec![path])?.remove(0);
    Ok(tauri::ipc::Response::new(std::fs::read(path).map_err(err)?))
}

#[tauri::command]
pub fn get_messages(state: State<'_, AppState>, id: i64) -> CmdResult<Vec<Message>> {
    state.db.messages(id).map_err(err)
}

/// Escreve na conversa do pedido. Se ele está parado, o trabalho continua; se
/// está rodando, o Claude lê a mensagem assim que terminar a rodada atual.
#[tauri::command]
pub fn send_message(state: State<'_, AppState>, id: i64, text: String, attachments: Vec<String>) -> CmdResult<Job> {
    let job = state.db.get_job(id).map_err(err)?;
    if job.kind == JobKind::VulnScan {
        return Err("a verificação de segurança não tem conversa".into());
    }
    if text.trim().is_empty() && attachments.is_empty() {
        return Err("escreva uma mensagem".into());
    }
    let attachments = own_attachments(&state, attachments)?;
    let m = state.db.add_message(id, "user", "text", text.trim(), &attachments, None).map_err(err)?;
    state.events.emit(crate::events::EV_JOB_MESSAGE, m);
    state.queue.resume(id).map_err(err)
}

#[tauri::command]
pub fn approve_plan(state: State<'_, AppState>, id: i64) -> CmdResult<Job> {
    let job = state.db.get_job(id).map_err(err)?;
    if !job.plan_first || job.status != JobStatus::WaitingUser {
        return Err("não há plano esperando aprovação".into());
    }
    state.db.set_plan_first(id, false).map_err(err)?;
    send_message(state, id, "Plano aprovado, pode fazer.".into(), Vec::new())
}

/// Mudanças do pedido em formato de diff; ao vivo enquanto há trabalho em andamento.
#[tauri::command]
pub async fn get_diff(state: State<'_, AppState>, id: i64) -> CmdResult<String> {
    let job = state.db.get_job(id).map_err(err)?;
    if let (Some(wt), Some(base)) = (&job.worktree_path, &job.base_branch) {
        let wt = PathBuf::from(wt);
        if wt.join(".git").exists() {
            if let Some(p) = git::live_patch(&wt, base).await {
                return Ok(p);
            }
        }
    }
    Ok(state.db.patch(id).map_err(err)?.unwrap_or_default())
}

#[tauri::command]
pub async fn list_issues(state: State<'_, AppState>, repo_id: i64) -> CmdResult<Vec<Issue>> {
    let repo = state.db.get_repo(repo_id).map_err(err)?;
    providers::list_issues(repo.provider, &PathBuf::from(&repo.path)).await.map_err(err)
}

#[tauri::command]
pub async fn pr_checks(state: State<'_, AppState>, id: i64) -> CmdResult<Option<PrChecks>> {
    let job = state.db.get_job(id).map_err(err)?;
    let Some(url) = job.pr_url else { return Ok(None) };
    let repo = state.db.get_repo(job.repo_id).map_err(err)?;
    providers::pr_checks(repo.provider, &PathBuf::from(&repo.path), &url).await.map(Some).map_err(err)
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
    if old.kind != JobKind::VulnScan {
        // Um pedido continua a própria conversa em vez de virar outro.
        return state.queue.resume(id).map_err(err);
    }
    state
        .queue
        .enqueue(NewJob {
            repo_id: old.repo_id,
            kind: old.kind,
            trigger: Trigger::Retry,
            title: old.title,
            description: old.description,
            issue_url: None,
            plan_first: false,
        })
        .map_err(err)
}

#[tauri::command]
pub async fn delete_job(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    let job = state.db.get_job(id).map_err(err)?;
    if !job.status.is_terminal() {
        return Err("cancele o job antes de removê-lo do histórico".into());
    }
    if let (Some(wt), Ok(repo)) = (&job.worktree_path, state.db.get_repo(job.repo_id)) {
        if PathBuf::from(wt).exists() {
            git::remove_worktree(None, &PathBuf::from(&repo.path), &PathBuf::from(wt), job.branch.as_deref()).await;
        }
    }
    let messages = state.db.messages(id).map_err(err)?;
    state.db.delete_job(id).map_err(err)?;
    for a in messages.iter().flat_map(|m| &m.attachments) {
        let _ = std::fs::remove_file(a);
    }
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
