//! Persistência em SQLite. Uma única conexão protegida por mutex é suficiente
//! para a escala de um app desktop; o modo WAL mantém leituras rápidas.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::models::*;
use crate::settings::Settings;

const SCHEMA_V1: &str = r#"
CREATE TABLE repos (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    name            TEXT NOT NULL,
    path            TEXT NOT NULL UNIQUE,
    remote_url      TEXT,
    provider        TEXT NOT NULL DEFAULT 'unknown',
    default_branch  TEXT,
    enabled         INTEGER NOT NULL DEFAULT 1,
    scan_enabled    INTEGER NOT NULL DEFAULT 1,
    test_command    TEXT,
    notes           TEXT,
    last_scan_at    TEXT,
    created_at      TEXT NOT NULL
);

CREATE TABLE jobs (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    repo_id          INTEGER NOT NULL REFERENCES repos(id) ON DELETE CASCADE,
    kind             TEXT NOT NULL,
    status           TEXT NOT NULL,
    stage            TEXT,
    trigger          TEXT NOT NULL,
    priority         INTEGER NOT NULL DEFAULT 0,
    title            TEXT NOT NULL,
    description      TEXT,
    branch           TEXT,
    worktree_path    TEXT,
    pr_url           TEXT,
    pr_draft         INTEGER NOT NULL DEFAULT 0,
    summary          TEXT,
    error            TEXT,
    findings_before  TEXT,
    findings_after   TEXT,
    cost_usd         REAL,
    session_id       TEXT,
    restarts         INTEGER NOT NULL DEFAULT 0,
    not_before       TEXT,
    created_at       TEXT NOT NULL,
    started_at       TEXT,
    finished_at      TEXT
);
CREATE INDEX idx_jobs_status ON jobs(status);
CREATE INDEX idx_jobs_repo ON jobs(repo_id, created_at DESC);

CREATE TABLE job_logs (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    job_id  INTEGER NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    ts      TEXT NOT NULL,
    level   TEXT NOT NULL,
    text    TEXT NOT NULL
);
CREATE INDEX idx_logs_job ON job_logs(job_id, id);

CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#;

/// Conversa de cada pedido, plano antes de começar, issue de origem e mudanças guardadas.
const SCHEMA_V2: &str = r#"
CREATE TABLE messages (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    job_id       INTEGER NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    ts           TEXT NOT NULL,
    role         TEXT NOT NULL,
    kind         TEXT NOT NULL,
    text         TEXT NOT NULL,
    attachments  TEXT NOT NULL DEFAULT '[]',
    meta         TEXT,
    handled      INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX idx_messages_job ON messages(job_id, id);
ALTER TABLE jobs ADD COLUMN issue_url TEXT;
ALTER TABLE jobs ADD COLUMN plan_first INTEGER NOT NULL DEFAULT 0;
ALTER TABLE jobs ADD COLUMN base_branch TEXT;
ALTER TABLE jobs ADD COLUMN patch TEXT;
INSERT INTO messages(job_id, ts, role, kind, text)
    SELECT id, created_at, 'user', 'text', title || COALESCE(char(10) || char(10) || description, '')
    FROM jobs WHERE kind <> 'vuln_scan';
"#;

/// Ver o resultado funcionando (como abrir o projeto e onde a mudança aparece),
/// empresa e ícone dos projetos.
const SCHEMA_V3: &str = r#"
ALTER TABLE repos ADD COLUMN run_command TEXT;
ALTER TABLE repos ADD COLUMN run_files TEXT;
ALTER TABLE repos ADD COLUMN auto_preview INTEGER NOT NULL DEFAULT 1;
ALTER TABLE repos ADD COLUMN company TEXT;
ALTER TABLE repos ADD COLUMN icon TEXT;
ALTER TABLE jobs ADD COLUMN preview_path TEXT;
"#;

/// Migrações em ordem; o índice + 1 é a `user_version` resultante.
const MIGRATIONS: &[&str] = &[SCHEMA_V1, SCHEMA_V2, SCHEMA_V3];

#[derive(Clone)]
pub struct Db(Arc<Mutex<Connection>>);

const JOB_COLUMNS: &str = "j.id, j.repo_id, r.name, j.kind, j.status, j.stage, j.trigger, j.title, \
     j.description, j.branch, j.worktree_path, j.pr_url, j.pr_draft, j.summary, j.error, \
     j.findings_before, j.findings_after, j.cost_usd, j.session_id, j.restarts, j.not_before, \
     j.created_at, j.started_at, j.finished_at, j.issue_url, j.plan_first, j.base_branch, j.preview_path";

const REPO_COLUMNS: &str = "id, name, path, remote_url, provider, default_branch, enabled, \
     scan_enabled, test_command, notes, last_scan_at, created_at, run_command, run_files, auto_preview, company, icon";

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path).with_context(|| format!("abrindo {}", path.display()))?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let db = Db(Arc::new(Mutex::new(conn)));
        db.migrate()?;
        Ok(db)
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        // Um pânico com o lock seguro não deve derrubar o app inteiro.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn migrate(&self) -> Result<()> {
        let mut conn = self.conn();
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version.max(0) as usize) {
            let tx = conn.transaction()?;
            tx.execute_batch(sql).with_context(|| format!("migração {}", i + 1))?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        Ok(())
    }

    // ---------------------------------------------------------------- settings

    pub fn load_settings(&self) -> Result<Settings> {
        let raw: Option<String> = self
            .conn()
            .query_row("SELECT value FROM settings WHERE key = 'app'", [], |r| r.get(0))
            .optional()?;
        Ok(match raw {
            Some(s) => serde_json::from_str::<Settings>(&s).unwrap_or_default().sanitized(),
            None => Settings::default(),
        })
    }

    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        self.conn().execute(
            "INSERT INTO settings(key, value) VALUES('app', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![serde_json::to_string(s)?],
        )?;
        Ok(())
    }

    // ------------------------------------------------------------------- repos

    fn row_to_repo(r: &Row) -> rusqlite::Result<Repo> {
        let provider: String = r.get(4)?;
        Ok(Repo {
            id: r.get(0)?,
            name: r.get(1)?,
            path: r.get(2)?,
            remote_url: r.get(3)?,
            provider: Provider::parse(&provider).unwrap_or(Provider::Unknown),
            default_branch: r.get(5)?,
            enabled: r.get(6)?,
            scan_enabled: r.get(7)?,
            test_command: r.get(8)?,
            notes: r.get(9)?,
            last_scan_at: r.get(10)?,
            created_at: r.get(11)?,
            run_command: r.get(12)?,
            run_files: r.get(13)?,
            auto_preview: r.get(14)?,
            company: r.get(15)?,
            icon: r.get(16)?,
        })
    }

    pub fn list_repos(&self) -> Result<Vec<Repo>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!("SELECT {REPO_COLUMNS} FROM repos ORDER BY name COLLATE NOCASE"))?;
        let rows = stmt.query_map([], Self::row_to_repo)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_repo(&self, id: i64) -> Result<Repo> {
        self.conn()
            .query_row(&format!("SELECT {REPO_COLUMNS} FROM repos WHERE id = ?1"), [id], Self::row_to_repo)
            .optional()?
            .ok_or_else(|| anyhow!("repositório {id} não encontrado"))
    }

    pub fn find_repo_by_path(&self, path: &str) -> Result<Option<Repo>> {
        Ok(self
            .conn()
            .query_row(&format!("SELECT {REPO_COLUMNS} FROM repos WHERE path = ?1"), [path], Self::row_to_repo)
            .optional()?)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_repo(
        &self,
        name: &str,
        path: &str,
        remote_url: Option<&str>,
        provider: Provider,
        default_branch: Option<&str>,
        test_command: Option<&str>,
    ) -> Result<Repo> {
        let id = {
            let conn = self.conn();
            conn.execute(
                // A varredura de segurança é opcional: começa desligada em cada projeto.
                "INSERT INTO repos(name, path, remote_url, provider, default_branch, test_command, created_at, scan_enabled)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, 0)",
                params![name, path, remote_url, provider.as_str(), default_branch, test_command, Utc::now()],
            )?;
            conn.last_insert_rowid()
        };
        self.get_repo(id)
    }

    pub fn update_repo(&self, id: i64, patch: RepoPatch) -> Result<Repo> {
        let mut repo = self.get_repo(id)?;
        let clean = |s: String| {
            let t = s.trim().to_string();
            (!t.is_empty()).then_some(t)
        };
        if let Some(name) = patch.name.and_then(clean) {
            repo.name = name;
        }
        if let Some(v) = patch.enabled {
            repo.enabled = v;
        }
        if let Some(v) = patch.scan_enabled {
            repo.scan_enabled = v;
        }
        if let Some(v) = patch.test_command {
            repo.test_command = clean(v);
        }
        if let Some(v) = patch.default_branch {
            repo.default_branch = clean(v);
        }
        if let Some(v) = patch.notes {
            repo.notes = clean(v);
        }
        if let Some(v) = patch.run_command {
            repo.run_command = clean(v);
        }
        if let Some(v) = patch.run_files {
            repo.run_files = clean(v);
        }
        if let Some(v) = patch.auto_preview {
            repo.auto_preview = v;
        }
        if let Some(v) = patch.company {
            repo.company = clean(v);
        }
        self.conn().execute(
            "UPDATE repos SET name=?2, enabled=?3, scan_enabled=?4, test_command=?5, default_branch=?6, notes=?7,
                run_command=?8, run_files=?9, auto_preview=?10, company=?11
             WHERE id=?1",
            params![
                id,
                repo.name,
                repo.enabled,
                repo.scan_enabled,
                repo.test_command,
                repo.default_branch,
                repo.notes,
                repo.run_command,
                repo.run_files,
                repo.auto_preview,
                repo.company
            ],
        )?;
        Ok(repo)
    }

    pub fn set_repo_remote(&self, id: i64, remote_url: Option<&str>, provider: Provider) -> Result<()> {
        self.conn().execute(
            "UPDATE repos SET remote_url=?2, provider=?3 WHERE id=?1",
            params![id, remote_url, provider.as_str()],
        )?;
        Ok(())
    }

    pub fn set_repo_icon(&self, id: i64, icon: &str) -> Result<()> {
        self.conn().execute("UPDATE repos SET icon=?2 WHERE id=?1", params![id, icon])?;
        Ok(())
    }

    /// Troca o nome de uma empresa em todos os projetos dela; vazio desfaz o grupo.
    pub fn rename_company(&self, from: &str, to: &str) -> Result<usize> {
        let to = Some(to.trim()).filter(|t| !t.is_empty());
        Ok(self.conn().execute("UPDATE repos SET company=?2 WHERE company=?1", params![from, to])?)
    }

    pub fn set_last_scan(&self, id: i64, at: DateTime<Utc>) -> Result<()> {
        self.conn().execute("UPDATE repos SET last_scan_at=?2 WHERE id=?1", params![id, at])?;
        Ok(())
    }

    pub fn delete_repo(&self, id: i64) -> Result<()> {
        self.conn().execute("DELETE FROM repos WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn repo_stats(&self, repo_id: i64) -> Result<(i64, i64, Option<JobStatus>)> {
        let conn = self.conn();
        let open: i64 = conn.query_row(
            "SELECT COUNT(*) FROM jobs WHERE repo_id=?1 AND status='pr_open'",
            [repo_id],
            |r| r.get(0),
        )?;
        let active: i64 = conn.query_row(
            "SELECT COUNT(*) FROM jobs WHERE repo_id=?1 AND status IN ('queued','running')",
            [repo_id],
            |r| r.get(0),
        )?;
        let last: Option<String> = conn
            .query_row(
                "SELECT status FROM jobs WHERE repo_id=?1 ORDER BY created_at DESC, id DESC LIMIT 1",
                [repo_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok((open, active, last.and_then(|s| JobStatus::parse(&s))))
    }

    // -------------------------------------------------------------------- jobs

    fn row_to_job(r: &Row) -> rusqlite::Result<Job> {
        let kind: String = r.get(3)?;
        let status: String = r.get(4)?;
        let trigger: String = r.get(6)?;
        let json = |idx: usize| -> rusqlite::Result<Option<serde_json::Value>> {
            let s: Option<String> = r.get(idx)?;
            Ok(s.and_then(|s| serde_json::from_str(&s).ok()))
        };
        Ok(Job {
            id: r.get(0)?,
            repo_id: r.get(1)?,
            repo_name: r.get(2)?,
            kind: JobKind::parse(&kind).unwrap_or(JobKind::VulnScan),
            status: JobStatus::parse(&status).unwrap_or(JobStatus::Failed),
            stage: r.get(5)?,
            trigger: Trigger::parse(&trigger).unwrap_or(Trigger::Manual),
            title: r.get(7)?,
            description: r.get(8)?,
            branch: r.get(9)?,
            worktree_path: r.get(10)?,
            pr_url: r.get(11)?,
            pr_draft: r.get(12)?,
            summary: r.get(13)?,
            error: r.get(14)?,
            findings_before: json(15)?,
            findings_after: json(16)?,
            cost_usd: r.get(17)?,
            session_id: r.get(18)?,
            restarts: r.get(19)?,
            not_before: r.get(20)?,
            created_at: r.get(21)?,
            started_at: r.get(22)?,
            finished_at: r.get(23)?,
            issue_url: r.get(24)?,
            plan_first: r.get(25)?,
            base_branch: r.get(26)?,
            preview_path: r.get(27)?,
        })
    }

    fn query_jobs(&self, where_sql: &str, params: impl rusqlite::Params) -> Result<Vec<Job>> {
        let conn = self.conn();
        let sql = format!("SELECT {JOB_COLUMNS} FROM jobs j JOIN repos r ON r.id = j.repo_id {where_sql}");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params, Self::row_to_job)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn insert_job(&self, job: &NewJob) -> Result<Job> {
        let id = {
            let conn = self.conn();
            conn.execute(
                "INSERT INTO jobs(repo_id, kind, status, trigger, priority, title, description, created_at, issue_url, plan_first)
                 VALUES(?1, ?2, 'queued', ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    job.repo_id,
                    job.kind.as_str(),
                    job.trigger.as_str(),
                    job.kind.priority(),
                    job.title,
                    job.description,
                    Utc::now(),
                    job.issue_url,
                    job.plan_first
                ],
            )?;
            conn.last_insert_rowid()
        };
        self.get_job(id)
    }

    pub fn get_job(&self, id: i64) -> Result<Job> {
        self.query_jobs("WHERE j.id = ?1", [id])?
            .pop()
            .ok_or_else(|| anyhow!("job {id} não encontrado"))
    }

    pub fn list_jobs(&self, repo_id: Option<i64>, limit: u32) -> Result<Vec<Job>> {
        match repo_id {
            Some(rid) => self.query_jobs(
                "WHERE j.repo_id = ?1 ORDER BY j.created_at DESC, j.id DESC LIMIT ?2",
                params![rid, limit],
            ),
            None => self.query_jobs("ORDER BY j.created_at DESC, j.id DESC LIMIT ?1", params![limit]),
        }
    }

    /// Jobs prontos para rodar, na ordem em que o despachante deve tentá-los.
    pub fn runnable_jobs(&self, now: DateTime<Utc>) -> Result<Vec<Job>> {
        self.query_jobs(
            "WHERE j.status = 'queued' AND r.enabled = 1 AND (j.not_before IS NULL OR j.not_before <= ?1)
             ORDER BY j.priority DESC, j.created_at ASC, j.id ASC",
            params![now],
        )
    }

    pub fn jobs_with_status(&self, status: JobStatus) -> Result<Vec<Job>> {
        self.query_jobs("WHERE j.status = ?1 ORDER BY j.id", params![status.as_str()])
    }

    pub fn has_active_job(&self, repo_id: i64, kind: JobKind) -> Result<bool> {
        let n: i64 = self.conn().query_row(
            "SELECT COUNT(*) FROM jobs WHERE repo_id=?1 AND kind=?2 AND status IN ('queued','running')",
            params![repo_id, kind.as_str()],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    pub fn has_open_security_pr(&self, repo_id: i64) -> Result<bool> {
        let n: i64 = self.conn().query_row(
            "SELECT COUNT(*) FROM jobs WHERE repo_id=?1 AND kind='vuln_scan' AND status IN ('pr_open','pushed')",
            [repo_id],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    pub fn count_with_status(&self, status: JobStatus) -> Result<i64> {
        Ok(self
            .conn()
            .query_row("SELECT COUNT(*) FROM jobs WHERE status=?1", [status.as_str()], |r| r.get(0))?)
    }

    /// Grava todos os campos mutáveis de um job.
    pub fn save_job(&self, j: &Job) -> Result<()> {
        let json = |v: &Option<serde_json::Value>| v.as_ref().map(|v| v.to_string());
        self.conn().execute(
            "UPDATE jobs SET status=?2, stage=?3, branch=?4, worktree_path=?5, pr_url=?6, pr_draft=?7,
                summary=?8, error=?9, findings_before=?10, findings_after=?11, cost_usd=?12, session_id=?13,
                restarts=?14, not_before=?15, started_at=?16, finished_at=?17, base_branch=?18, preview_path=?19
             WHERE id=?1",
            params![
                j.id,
                j.status.as_str(),
                j.stage,
                j.branch,
                j.worktree_path,
                j.pr_url,
                j.pr_draft,
                j.summary,
                j.error,
                json(&j.findings_before),
                json(&j.findings_after),
                j.cost_usd,
                j.session_id,
                j.restarts,
                j.not_before,
                j.started_at,
                j.finished_at,
                j.base_branch,
                j.preview_path
            ],
        )?;
        Ok(())
    }

    /// Lê, altera e grava um job; devolve a versão atualizada.
    pub fn update_job(&self, id: i64, f: impl FnOnce(&mut Job)) -> Result<Job> {
        let mut job = self.get_job(id)?;
        f(&mut job);
        self.save_job(&job)?;
        Ok(job)
    }

    /// Na inicialização: jobs que estavam rodando quando o app fechou voltam
    /// para a fila uma vez; na segunda interrupção, falham.
    pub fn recover_interrupted(&self) -> Result<usize> {
        let jobs = self.jobs_with_status(JobStatus::Running)?;
        let n = jobs.len();
        for mut job in jobs {
            if job.restarts < 1 {
                job.status = JobStatus::Queued;
                job.restarts += 1;
                job.stage = None;
                job.started_at = None;
            } else {
                job.status = JobStatus::Failed;
                job.error = Some("Interrompido duas vezes pelo encerramento do app.".into());
                job.finished_at = Some(Utc::now());
            }
            self.save_job(&job)?;
            self.append_log(job.id, "warn", "Job interrompido pelo encerramento do app.")?;
        }
        Ok(n)
    }

    pub fn delete_job(&self, id: i64) -> Result<()> {
        self.conn().execute("DELETE FROM jobs WHERE id=?1", [id])?;
        Ok(())
    }

    /// Põe de volta na fila um pedido parado. Não mexe em quem já está na fila ou rodando.
    pub fn requeue(&self, id: i64) -> Result<bool> {
        let n = self.conn().execute(
            "UPDATE jobs SET status='queued', stage=NULL, error=NULL, not_before=NULL, restarts=0, finished_at=NULL
             WHERE id=?1 AND status NOT IN ('queued','running')",
            [id],
        )?;
        Ok(n > 0)
    }

    pub fn set_plan_first(&self, id: i64, plan: bool) -> Result<()> {
        self.conn().execute("UPDATE jobs SET plan_first=?2 WHERE id=?1", params![id, plan])?;
        Ok(())
    }

    pub fn set_patch(&self, id: i64, patch: &str) -> Result<()> {
        self.conn().execute("UPDATE jobs SET patch=?2 WHERE id=?1", params![id, patch])?;
        Ok(())
    }

    pub fn patch(&self, id: i64) -> Result<Option<String>> {
        Ok(self.conn().query_row("SELECT patch FROM jobs WHERE id=?1", [id], |r| r.get(0)).optional()?.flatten())
    }

    // ---------------------------------------------------------------- messages

    fn row_to_message(r: &Row) -> rusqlite::Result<Message> {
        let attachments: String = r.get(6)?;
        let meta: Option<String> = r.get(7)?;
        Ok(Message {
            id: r.get(0)?,
            job_id: r.get(1)?,
            ts: r.get(2)?,
            role: r.get(3)?,
            kind: r.get(4)?,
            text: r.get(5)?,
            attachments: serde_json::from_str(&attachments).unwrap_or_default(),
            meta: meta.and_then(|m| serde_json::from_str(&m).ok()),
            handled: r.get(8)?,
        })
    }

    pub fn add_message(
        &self,
        job_id: i64,
        role: &str,
        kind: &str,
        text: &str,
        attachments: &[String],
        meta: Option<serde_json::Value>,
    ) -> Result<Message> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO messages(job_id, ts, role, kind, text, attachments, meta, handled) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                job_id,
                Utc::now(),
                role,
                kind,
                text,
                serde_json::to_string(attachments)?,
                meta.map(|m| m.to_string()),
                role != "user"
            ],
        )?;
        let id = conn.last_insert_rowid();
        Ok(conn.query_row(
            "SELECT id, job_id, ts, role, kind, text, attachments, meta, handled FROM messages WHERE id=?1",
            [id],
            Self::row_to_message,
        )?)
    }

    pub fn messages(&self, job_id: i64) -> Result<Vec<Message>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, job_id, ts, role, kind, text, attachments, meta, handled FROM messages WHERE job_id=?1 ORDER BY id",
        )?;
        let rows = stmt.query_map([job_id], Self::row_to_message)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Mensagens suas que o Claude ainda não recebeu.
    pub fn pending_messages(&self, job_id: i64) -> Result<Vec<Message>> {
        Ok(self.messages(job_id)?.into_iter().filter(|m| m.role == "user" && !m.handled).collect())
    }

    pub fn mark_handled(&self, messages: &[Message]) -> Result<()> {
        let conn = self.conn();
        for m in messages {
            conn.execute("UPDATE messages SET handled=1 WHERE id=?1", [m.id])?;
        }
        Ok(())
    }

    // -------------------------------------------------------------------- logs

    pub fn append_log(&self, job_id: i64, level: &str, text: &str) -> Result<LogLine> {
        let ts = Utc::now();
        let conn = self.conn();
        conn.execute(
            "INSERT INTO job_logs(job_id, ts, level, text) VALUES(?1, ?2, ?3, ?4)",
            params![job_id, ts, level, text],
        )?;
        Ok(LogLine { id: conn.last_insert_rowid(), job_id, ts, level: level.into(), text: text.into() })
    }

    pub fn logs(&self, job_id: i64, after_id: i64, limit: u32) -> Result<Vec<LogLine>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, job_id, ts, level, text FROM job_logs WHERE job_id=?1 AND id>?2 ORDER BY id LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![job_id, after_id, limit], |r| {
            Ok(LogLine { id: r.get(0)?, job_id: r.get(1)?, ts: r.get(2)?, level: r.get(3)?, text: r.get(4)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(db: &Db) -> Repo {
        db.insert_repo("demo", "/tmp/demo", Some("git@github.com:a/b.git"), Provider::Github, None, None)
            .unwrap()
    }

    #[test]
    fn repo_crud_and_patch() {
        let db = Db::open_in_memory().unwrap();
        let r = repo(&db);
        assert_eq!(r.provider, Provider::Github);
        let r = db
            .update_repo(r.id, RepoPatch { test_command: Some("npm test".into()), ..Default::default() })
            .unwrap();
        assert_eq!(r.test_command.as_deref(), Some("npm test"));
        let r = db.update_repo(r.id, RepoPatch { test_command: Some("  ".into()), ..Default::default() }).unwrap();
        assert_eq!(r.test_command, None);
        assert_eq!(db.list_repos().unwrap().len(), 1);

        db.update_repo(r.id, RepoPatch { company: Some(" Cogna ".into()), run_command: Some("npm start".into()), ..Default::default() }).unwrap();
        assert_eq!(db.rename_company("Cogna", "Cogna Educação").unwrap(), 1);
        let r = db.get_repo(r.id).unwrap();
        assert_eq!((r.company.as_deref(), r.run_command.as_deref(), r.auto_preview), (Some("Cogna Educação"), Some("npm start"), true));
        db.rename_company("Cogna Educação", " ").unwrap();
        assert_eq!(db.get_repo(r.id).unwrap().company, None);
    }

    #[test]
    fn queue_order_and_recovery() {
        let db = Db::open_in_memory().unwrap();
        let r = repo(&db);
        let scan = db
            .insert_job(&NewJob {
                repo_id: r.id,
                kind: JobKind::VulnScan,
                trigger: Trigger::Schedule,
                title: "scan".into(),
                description: None,
                issue_url: None,
                plan_first: false,
            })
            .unwrap();
        let feat = db
            .insert_job(&NewJob {
                repo_id: r.id,
                kind: JobKind::Feature,
                trigger: Trigger::Request,
                title: "feat".into(),
                description: Some("x".into()),
                issue_url: None,
                plan_first: false,
            })
            .unwrap();
        let runnable = db.runnable_jobs(Utc::now()).unwrap();
        assert_eq!(runnable[0].id, feat.id, "pedidos têm prioridade");
        assert!(db.has_active_job(r.id, JobKind::VulnScan).unwrap());

        db.update_job(scan.id, |j| j.status = JobStatus::Running).unwrap();
        assert_eq!(db.recover_interrupted().unwrap(), 1);
        let j = db.get_job(scan.id).unwrap();
        assert_eq!(j.status, JobStatus::Queued);
        assert_eq!(j.restarts, 1);

        db.update_job(scan.id, |j| j.status = JobStatus::Running).unwrap();
        db.recover_interrupted().unwrap();
        assert_eq!(db.get_job(scan.id).unwrap().status, JobStatus::Failed);
        assert!(!db.logs(scan.id, 0, 100).unwrap().is_empty());
    }

    #[test]
    fn upgrades_old_database_keeping_requests() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.execute_batch(
            "INSERT INTO repos(name, path, created_at) VALUES('a', '/a', '2026-01-01T00:00:00Z');
             INSERT INTO jobs(repo_id, kind, status, trigger, title, description, created_at)
                 VALUES(1, 'feature', 'pr_open', 'request', 'Exportar', 'em CSV', '2026-01-01T00:00:00Z');
             INSERT INTO jobs(repo_id, kind, status, trigger, title, created_at)
                 VALUES(1, 'vuln_scan', 'clean', 'schedule', 'Varredura', '2026-01-01T00:00:00Z');",
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        let db = Db::init(conn).unwrap();
        assert!(db.get_repo(1).unwrap().scan_enabled, "quem já usava a varredura continua com ela");
        let m = db.messages(1).unwrap();
        assert_eq!(m.len(), 1);
        assert!(m[0].handled && m[0].text.contains("em CSV"));
        assert!(db.messages(2).unwrap().is_empty());
    }

    #[test]
    fn conversation_and_requeue() {
        let db = Db::open_in_memory().unwrap();
        let r = repo(&db);
        assert!(!r.scan_enabled, "segurança começa desligada");
        let job = db
            .insert_job(&NewJob {
                repo_id: r.id,
                kind: JobKind::Bugfix,
                trigger: Trigger::Request,
                title: "bug".into(),
                description: None,
                issue_url: Some("https://github.com/a/b/issues/7".into()),
                plan_first: true,
            })
            .unwrap();
        assert!(job.plan_first && job.issue_url.is_some());
        db.add_message(job.id, "user", "text", "oi", &["/x.png".into()], None).unwrap();
        db.add_message(job.id, "agent", "text", "olá", &[], None).unwrap();
        let pending = db.pending_messages(job.id).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].attachments, ["/x.png"]);
        db.mark_handled(&pending).unwrap();
        assert!(db.pending_messages(job.id).unwrap().is_empty());

        assert!(!db.requeue(job.id).unwrap(), "já está na fila");
        db.update_job(job.id, |j| j.status = JobStatus::WaitingUser).unwrap();
        assert!(db.requeue(job.id).unwrap());
        assert_eq!(db.get_job(job.id).unwrap().status, JobStatus::Queued);
    }

    #[test]
    fn settings_roundtrip() {
        let db = Db::open_in_memory().unwrap();
        let mut s = db.load_settings().unwrap();
        s.scan_hour = 30;
        db.save_settings(&s.clone().sanitized()).unwrap();
        assert_eq!(db.load_settings().unwrap().scan_hour, 23);
    }
}
