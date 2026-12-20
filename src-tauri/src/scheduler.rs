//! Agendador: varredura semanal por repositório, acompanhamento dos PRs
//! abertos e limpeza de worktrees antigos.
//!
//! A varredura fica "devida" no primeiro horário semanal configurado depois
//! da última varredura. Se o computador estava desligado nesse horário, ela
//! roda assim que o app voltar (recuperação de horários perdidos).

use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, Datelike, Local, NaiveTime, TimeZone, Utc};

use crate::git;
use crate::models::*;
use crate::process::program_exists;
use crate::providers::{self, PrState};
use crate::state::AppState;

/// Primeiro instante `weekday`/`hour` (hora local) estritamente depois de `after`.
pub fn next_slot_after(after: DateTime<Utc>, weekday: u32, hour: u32) -> DateTime<Utc> {
    let local = after.with_timezone(&Local);
    let time = NaiveTime::from_hms_opt(hour.min(23), 0, 0).unwrap_or_default();
    for offset in 0..=8 {
        let date = local.date_naive() + chrono::Duration::days(offset);
        if date.weekday().num_days_from_monday() != weekday.min(6) {
            continue;
        }
        // `earliest` resolve horários ambíguos/inexistentes no horário de verão.
        let candidate = Local
            .from_local_datetime(&date.and_time(time))
            .earliest()
            .unwrap_or_else(|| Local.from_utc_datetime(&date.and_time(time)));
        let candidate = candidate.with_timezone(&Utc);
        if candidate > after {
            return candidate;
        }
    }
    after + chrono::Duration::days(7)
}

pub fn next_scan_at(repo: &Repo, weekday: u32, hour: u32) -> DateTime<Utc> {
    next_slot_after(repo.last_scan_at.unwrap_or(repo.created_at), weekday, hour)
}

pub fn start(state: AppState) {
    tauri::async_runtime::spawn(async move {
        let mut tick: u64 = 0;
        loop {
            schedule_scans(&state);
            if tick.is_multiple_of(5) {
                watch_prs(&state).await;
            }
            if tick.is_multiple_of(360) {
                housekeeping(&state).await;
            }
            tick += 1;
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    });
}

fn schedule_scans(state: &AppState) {
    let settings = state.settings();
    if settings.paused {
        return;
    }
    let now = Utc::now();
    let repos = match state.db.list_repos() {
        Ok(r) => r,
        Err(e) => return log::error!("agendador: {e:#}"),
    };
    for repo in repos.iter().filter(|r| r.enabled && r.scan_enabled) {
        if now < next_scan_at(repo, settings.scan_weekday, settings.scan_hour) {
            continue;
        }
        if settings.skip_if_open_security_pr && state.db.has_open_security_pr(repo.id).unwrap_or(false) {
            // O PR da semana anterior ainda não foi revisado: evita PRs duplicados.
            log::info!("{}: PR de segurança ainda aberto; varredura adiada para a próxima semana", repo.name);
            let _ = state.db.set_last_scan(repo.id, now);
            continue;
        }
        match state.queue.enqueue_scan(repo, Trigger::Schedule) {
            Ok(Some(job)) => log::info!("{}: varredura semanal enfileirada (job {})", repo.name, job.id),
            Ok(None) => {}
            Err(e) => log::error!("{}: falha ao enfileirar varredura: {e:#}", repo.name),
        }
    }
}

/// Atualiza o estado dos PRs abertos (merge/fechamento feitos por você).
async fn watch_prs(state: &AppState) {
    let jobs = state.db.jobs_with_status(JobStatus::PrOpen).unwrap_or_default();
    for job in jobs {
        let (Some(url), Ok(repo)) = (job.pr_url.clone(), state.db.get_repo(job.repo_id)) else { continue };
        let Some(cli) = providers::cli_for(repo.provider) else { continue };
        if !program_exists(cli) {
            continue;
        }
        match providers::pr_state(repo.provider, &PathBuf::from(&repo.path), &url).await {
            Ok(PrState::Open) => {}
            Ok(s) => {
                if resolve(state, job.id, s) {
                    state.previews.clean(&PathBuf::from(&repo.path), job.id).await;
                }
            }
            Err(e) => log::warn!("não foi possível consultar {url}: {e:#}"),
        }
    }
}

/// O PR foi aceito ou fechado. Devolve `false` se o pedido já tinha mudado de estado.
pub fn resolve(state: &AppState, job: i64, pr: PrState) -> bool {
    // Uma nova mensagem pode ter posto o pedido de volta na fila durante a consulta.
    if state.db.get_job(job).map_or(true, |j| j.status != JobStatus::PrOpen) {
        return false;
    }
    let status = if pr == PrState::Merged { JobStatus::Merged } else { JobStatus::Closed };
    let update = state.db.update_job(job, |j| {
        j.status = status;
        j.finished_at = Some(Utc::now());
    });
    let Ok(j) = update else { return false };
    let _ = state.db.append_log(job, "info", &format!("PR {}.", if status == JobStatus::Merged { "mergeado" } else { "fechado" }));
    state.events.job_updated(&j);
    state.events.repos_changed();
    if let Some(app) = state.events.app() {
        crate::tray::refresh(app, &state.db);
    }
    true
}

/// Remove worktrees de jobs com falha depois do prazo de inspeção.
async fn housekeeping(state: &AppState) {
    let days = state.settings().keep_failed_worktrees_days as i64;
    let limit = Utc::now() - chrono::Duration::days(days);
    let stopped = [JobStatus::Failed, JobStatus::Cancelled].into_iter().flat_map(|s| state.db.jobs_with_status(s).unwrap_or_default());
    for job in stopped {
        let (Some(wt), Some(done)) = (job.worktree_path.clone(), job.finished_at) else { continue };
        if done > limit || state.queue.has_running_for_repo(job.repo_id) {
            continue;
        }
        let wt = PathBuf::from(wt);
        if let Ok(repo) = state.db.get_repo(job.repo_id) {
            if wt.exists() {
                git::remove_worktree(None, &PathBuf::from(&repo.path), &wt, job.branch.as_deref()).await;
            }
        }
        let _ = state.db.update_job(job.id, |j| j.worktree_path = None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_slot_is_weekly_and_after() {
        let now = Utc::now();
        for wd in 0..7 {
            let slot = next_slot_after(now, wd, 9);
            assert!(slot > now);
            assert!(slot - now <= chrono::Duration::days(7) + chrono::Duration::hours(2));
            let local = slot.with_timezone(&Local);
            assert_eq!(local.weekday().num_days_from_monday(), wd);
            let next = next_slot_after(slot, wd, 9);
            let gap = (next - slot).num_hours();
            assert!((167..=169).contains(&gap), "intervalo semanal, obtido {gap}h");
        }
    }
}
