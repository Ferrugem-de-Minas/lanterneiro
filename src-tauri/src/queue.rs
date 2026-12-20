//! Fila de jobs persistida no SQLite com despachante único.
//!
//! - Concorrência global limitada por `maxConcurrentJobs`.
//! - No máximo um job por repositório ao mesmo tempo (trava por repo).
//! - Pedidos do usuário têm prioridade sobre varreduras agendadas.
//! - Limite de uso da assinatura pausa a fila até a liberação.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use anyhow::Result;
use chrono::{DateTime, Utc};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::claude::UsageLimit;
use crate::db::Db;
use crate::events::{Cancelled, Events, JobCtx};
use crate::models::*;
use crate::notify;
use crate::pipeline::{self, Outcome};
use crate::settings::Settings;

struct RunningJob {
    repo_id: i64,
    cancel: CancellationToken,
}

/// Primeira fala da conversa, gravada antes de o pedido poder começar.
pub struct FirstMessage {
    pub text: String,
    pub attachments: Vec<String>,
}

pub struct Queue {
    db: Db,
    events: Events,
    settings: Arc<RwLock<Settings>>,
    worktrees_dir: PathBuf,
    running: Mutex<HashMap<i64, RunningJob>>,
    claude_blocked_until: Mutex<Option<DateTime<Utc>>>,
    shutting_down: AtomicBool,
    wake: Notify,
    /// Avisado sempre que um pedido termina de rodar.
    after: std::sync::OnceLock<Box<dyn Fn(Job) + Send + Sync>>,
}

impl Queue {
    pub fn new(db: Db, events: Events, settings: Arc<RwLock<Settings>>, worktrees_dir: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            db,
            events,
            settings,
            worktrees_dir,
            running: Mutex::new(HashMap::new()),
            claude_blocked_until: Mutex::new(None),
            shutting_down: AtomicBool::new(false),
            wake: Notify::new(),
            after: Default::default(),
        })
    }

    pub fn on_finished(&self, f: impl Fn(Job) + Send + Sync + 'static) {
        let _ = self.after.set(Box::new(f));
    }

    pub fn start(self: &Arc<Self>) {
        let q = self.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                q.dispatch();
                tokio::select! {
                    _ = q.wake.notified() => {}
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                }
            }
        });
    }

    pub fn kick(&self) {
        self.wake.notify_one();
    }

    fn settings(&self) -> Settings {
        self.settings.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn running(&self) -> std::sync::MutexGuard<'_, HashMap<i64, RunningJob>> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn running_count(&self) -> usize {
        self.running().len()
    }

    pub fn enqueue(&self, new: NewJob) -> Result<Job> {
        let job = self.db.insert_job(&new)?;
        self.announce(&new, job)
    }

    pub fn enqueue_request(&self, new: NewJob, first: FirstMessage) -> Result<Job> {
        // O despachante precisa do mesmo lock para escolher o próximo job.
        let running = self.running();
        let job = self.db.insert_job(&new)?;
        self.db.add_message(job.id, "user", "text", &first.text, &first.attachments, None)?;
        drop(running);
        self.announce(&new, job)
    }

    fn announce(&self, new: &NewJob, job: Job) -> Result<Job> {
        self.db.append_log(job.id, "info", &format!("Job criado ({}).", new.trigger))?;
        self.events.job_updated(&job);
        self.events.repos_changed();
        self.kick();
        Ok(job)
    }

    /// Enfileira uma varredura, a menos que já exista uma pendente.
    pub fn enqueue_scan(&self, repo: &Repo, trigger: Trigger) -> Result<Option<Job>> {
        if self.db.has_active_job(repo.id, JobKind::VulnScan)? {
            return Ok(None);
        }
        self.db.set_last_scan(repo.id, Utc::now())?;
        let job = self.enqueue(NewJob {
            repo_id: repo.id,
            kind: JobKind::VulnScan,
            trigger,
            title: format!("Varredura de vulnerabilidades — {}", Utc::now().format("%d/%m/%Y")),
            description: None,
            issue_url: None,
            plan_first: false,
        })?;
        Ok(Some(job))
    }

    fn dispatch(self: &Arc<Self>) {
        if self.shutting_down.load(Ordering::SeqCst) {
            return;
        }
        let now = Utc::now();
        {
            let mut blocked = self.claude_blocked_until.lock().unwrap_or_else(|e| e.into_inner());
            match *blocked {
                Some(t) if t > now => return,
                Some(_) => *blocked = None,
                None => {}
            }
        }
        let max = self.settings().max_concurrent_jobs.max(1);
        let mut running = self.running();
        let jobs = match self.db.runnable_jobs(now) {
            Ok(j) => j,
            Err(e) => {
                log::error!("falha ao ler a fila: {e:#}");
                return;
            }
        };
        for job in jobs {
            if running.len() >= max {
                break;
            }
            if running.contains_key(&job.id) || running.values().any(|r| r.repo_id == job.repo_id) {
                continue;
            }
            let cancel = CancellationToken::new();
            running.insert(job.id, RunningJob { repo_id: job.repo_id, cancel: cancel.clone() });
            let q = self.clone();
            tauri::async_runtime::spawn(async move {
                let id = job.id;
                q.execute(job, cancel).await;
                q.running().remove(&id);
                q.kick();
            });
        }
    }

    async fn execute(&self, job: Job, cancel: CancellationToken) {
        let ctx = JobCtx { job_id: job.id, db: self.db.clone(), events: self.events.clone(), cancel };
        let job = match ctx.update(|j| {
            j.status = JobStatus::Running;
            j.started_at = Some(Utc::now());
            j.finished_at = None;
            j.stage = Some("iniciando".into());
            j.error = None;
            j.not_before = None;
        }) {
            Ok(j) => j,
            Err(e) => {
                log::error!("não foi possível iniciar o job {}: {e:#}", job.id);
                return;
            }
        };
        self.events.repos_changed();
        let settings = self.settings();
        let result = match self.db.get_repo(job.repo_id) {
            Ok(repo) => {
                ctx.info(format!("Iniciando {} em {}", job.kind.label_pt(), repo.path));
                pipeline::run_job(&ctx, &settings, &repo, &job, &self.worktrees_dir).await
            }
            Err(e) => Err(e),
        };
        self.complete(&ctx, &job, &settings, result);
        // Mensagem que chegou no instante em que a rodada terminava.
        let late = self.db.get_job(job.id).is_ok_and(|j| {
            matches!(j.status, JobStatus::WaitingUser | JobStatus::PrOpen | JobStatus::Pushed)
                && self.db.pending_messages(j.id).is_ok_and(|m| !m.is_empty())
        });
        if late {
            let _ = self.resume(job.id);
        } else if let (Some(f), Ok(j)) = (self.after.get(), self.db.get_job(job.id)) {
            f(j);
        }
    }

    /// Continua um pedido parado (nova mensagem, plano aprovado ou nova tentativa).
    pub fn resume(&self, job_id: i64) -> Result<Job> {
        self.db.requeue(job_id)?;
        let job = self.db.get_job(job_id)?;
        self.events.job_updated(&job);
        self.events.repos_changed();
        self.kick();
        Ok(job)
    }

    fn complete(&self, ctx: &JobCtx, job: &Job, settings: &Settings, result: Result<Outcome>) {
        let app = self.events.app();
        let repo = job.repo_name.clone();
        let now = Utc::now();
        let update = match result {
            Ok(Outcome::Clean { summary }) => {
                ctx.info(&summary);
                if settings.notify_on_clean {
                    notify::send(app, &format!("{repo}: tudo certo"), &summary);
                }
                ctx.update(|j| {
                    j.status = JobStatus::Clean;
                    j.summary = Some(summary);
                })
            }
            Ok(Outcome::NoChanges { summary }) => {
                ctx.warn(&summary);
                notify::send(app, &format!("{repo}: precisa da sua atenção"), &summary);
                ctx.update(|j| {
                    j.status = JobStatus::NoChanges;
                    j.summary = Some(summary);
                })
            }
            Ok(Outcome::PrOpened { url, draft, title, summary }) => {
                let head = if draft { "PR em rascunho para revisar" } else { "PR pronto para revisão" };
                notify::send(app, &format!("{repo}: {head}"), &title);
                ctx.update(|j| {
                    j.status = JobStatus::PrOpen;
                    j.pr_url = Some(url);
                    j.pr_draft = draft;
                    j.summary = Some(summary);
                })
            }
            Ok(Outcome::Pushed { summary }) => {
                notify::send(app, &format!("{repo}: branch enviada"), &summary);
                ctx.update(|j| {
                    j.status = JobStatus::Pushed;
                    j.summary = Some(summary);
                })
            }
            Ok(Outcome::Waiting { summary }) => {
                notify::send(app, &format!("{repo}: o Claude espera você"), &format!("{}\n{summary}", job.title));
                ctx.update(|j| {
                    j.status = JobStatus::WaitingUser;
                    j.summary = Some(summary);
                })
            }
            Ok(Outcome::Replied { summary }) => {
                notify::send(app, &format!("{repo}: o Claude respondeu"), &job.title);
                ctx.update(|j| {
                    j.status = JobStatus::PrOpen;
                    j.summary = Some(summary);
                })
            }
            Err(e) if e.downcast_ref::<Cancelled>().is_some() || ctx.cancel.is_cancelled() => {
                if self.shutting_down.load(Ordering::SeqCst) {
                    // Encerramento do app: volta para a fila e retoma na próxima abertura.
                    ctx.warn("App encerrado durante o job; ele será retomado na próxima inicialização.");
                    ctx.update(|j| {
                        j.status = JobStatus::Queued;
                        j.restarts += 1;
                        j.started_at = None;
                    })
                } else {
                    ctx.warn("Job cancelado.");
                    ctx.update(|j| j.status = JobStatus::Cancelled)
                }
            }
            Err(e) if e.downcast_ref::<UsageLimit>().is_some() => {
                let until = e
                    .downcast_ref::<UsageLimit>()
                    .and_then(|u| u.reset_at)
                    .filter(|t| *t > now)
                    .unwrap_or(now + chrono::Duration::hours(1));
                *self.claude_blocked_until.lock().unwrap_or_else(|e| e.into_inner()) = Some(until);
                ctx.warn(format!("{e}. O job volta para a fila e roda de novo após {until}."));
                ctx.update(|j| {
                    j.status = JobStatus::Queued;
                    j.not_before = Some(until);
                    j.started_at = None;
                })
            }
            Err(e) => {
                let msg = format!("{e:#}");
                ctx.log("error", &msg);
                if job.kind != JobKind::VulnScan {
                    ctx.say("app", "error", &msg, None);
                }
                notify::send(app, &format!("{repo}: falha em {}", job.kind.label_pt().to_lowercase()), &crate::events::truncate(&msg, 200));
                ctx.update(|j| {
                    j.status = JobStatus::Failed;
                    j.error = Some(msg);
                })
            }
        };
        if let Ok(j) = &update {
            if j.status.is_terminal() {
                let _ = ctx.update(|j| {
                    j.finished_at = Some(now);
                    j.stage = None;
                });
            }
        }
        self.events.repos_changed();
        if let Some(app) = app {
            crate::tray::refresh(app, &self.db);
        }
    }

    /// Cancela um job em execução (mata os processos) ou remove da fila.
    pub fn cancel(&self, job_id: i64) -> Result<bool> {
        if let Some(r) = self.running().get(&job_id) {
            r.cancel.cancel();
            return Ok(true);
        }
        let job = self.db.get_job(job_id)?;
        if matches!(job.status, JobStatus::Queued | JobStatus::WaitingUser) {
            let j = self.db.update_job(job_id, |j| {
                j.status = JobStatus::Cancelled;
                j.finished_at = Some(Utc::now());
            })?;
            self.db.append_log(job_id, "warn", "Cancelado.")?;
            self.events.job_updated(&j);
            self.events.repos_changed();
            return Ok(true);
        }
        Ok(false)
    }

    /// Para tudo antes de sair: os jobs em andamento voltam para a fila.
    pub async fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        for r in self.running().values() {
            r.cancel.cancel();
        }
        for _ in 0..50 {
            if self.running_count() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub fn has_running_for_repo(&self, repo_id: i64) -> bool {
        self.running().values().any(|r| r.repo_id == repo_id)
    }
}
