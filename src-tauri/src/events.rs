//! Ponte de eventos para o frontend e contexto de execução dos jobs.

use anyhow::{bail, Result};
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio_util::sync::CancellationToken;

use crate::db::Db;
use crate::models::{Job, LogLine, Message};

pub const EV_JOB_UPDATED: &str = "job-updated";
pub const EV_JOB_MESSAGE: &str = "job-message";
pub const EV_JOB_LOG: &str = "job-log";
pub const EV_PREVIEW: &str = "preview-updated";
pub const EV_REPOS_CHANGED: &str = "repos-changed";

/// Emissor opcional: `None` em testes, sem janela.
#[derive(Clone, Default)]
pub struct Events(Option<AppHandle>);

impl Events {
    pub fn new(app: AppHandle) -> Self {
        Self(Some(app))
    }

    pub fn app(&self) -> Option<&AppHandle> {
        self.0.as_ref()
    }

    pub fn emit<S: Serialize + Clone>(&self, event: &str, payload: S) {
        if let Some(app) = &self.0 {
            if let Err(e) = app.emit(event, payload) {
                log::warn!("falha ao emitir {event}: {e}");
            }
        }
    }

    pub fn job_updated(&self, job: &Job) {
        self.emit(EV_JOB_UPDATED, job.clone());
    }

    pub fn repos_changed(&self) {
        self.emit(EV_REPOS_CHANGED, ());
    }
}

/// Tudo que um job precisa enquanto roda: log, eventos e cancelamento.
#[derive(Clone)]
pub struct JobCtx {
    pub job_id: i64,
    pub db: Db,
    pub events: Events,
    pub cancel: CancellationToken,
}

/// Limite por linha para não inflar o banco com saídas enormes.
const MAX_LINE: usize = 4000;

impl JobCtx {
    pub fn log(&self, level: &str, text: impl AsRef<str>) {
        for line in text.as_ref().lines() {
            let line = line.trim_end();
            if line.is_empty() {
                continue;
            }
            let line = truncate(line, MAX_LINE);
            match self.db.append_log(self.job_id, level, &line) {
                Ok(l) => self.events.emit::<LogLine>(EV_JOB_LOG, l),
                Err(e) => log::error!("falha ao gravar log do job {}: {e}", self.job_id),
            }
        }
    }

    pub fn info(&self, text: impl AsRef<str>) {
        self.log("info", text)
    }

    pub fn warn(&self, text: impl AsRef<str>) {
        self.log("warn", text)
    }

    /// Acrescenta uma fala à conversa do pedido.
    pub fn say(&self, role: &str, kind: &str, text: &str, meta: Option<serde_json::Value>) {
        match self.db.add_message(self.job_id, role, kind, text.trim(), &[], meta) {
            Ok(m) => self.events.emit::<Message>(EV_JOB_MESSAGE, m),
            Err(e) => log::error!("falha ao gravar mensagem do job {}: {e}", self.job_id),
        }
    }

    /// Atualiza a etapa visível do job (ex.: "auditando").
    pub fn stage(&self, stage: &str) {
        self.log("stage", stage);
        match self.db.update_job(self.job_id, |j| j.stage = Some(stage.to_string())) {
            Ok(job) => self.events.job_updated(&job),
            Err(e) => log::error!("falha ao atualizar etapa: {e}"),
        }
    }

    pub fn update(&self, f: impl FnOnce(&mut Job)) -> Result<Job> {
        let job = self.db.update_job(self.job_id, f)?;
        self.events.job_updated(&job);
        Ok(job)
    }

    pub fn check_cancel(&self) -> Result<()> {
        if self.cancel.is_cancelled() {
            bail!(Cancelled);
        }
        Ok(())
    }
}

/// Marcador de erro para cancelamento pedido pelo usuário.
#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("cancelado pelo usuário")
    }
}

impl std::error::Error for Cancelled {}

pub fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// Últimas `n` linhas de uma saída, para relatórios e feedback ao Claude.
pub fn tail_lines(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].join("\n")
}
