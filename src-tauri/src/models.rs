//! Tipos de domínio compartilhados entre o núcleo e o frontend.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Gera um enum serializado como texto, com conversões para o banco.
macro_rules! str_enum {
    ($name:ident { $($variant:ident => $s:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name {
            $(#[serde(rename = $s)] $variant),+
        }

        impl $name {
            pub fn as_str(&self) -> &'static str {
                match self { $(Self::$variant => $s),+ }
            }

            pub fn parse(s: &str) -> Option<Self> {
                match s { $($s => Some(Self::$variant),)+ _ => None }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

str_enum!(Provider {
    Github => "github",
    Gitlab => "gitlab",
    Bitbucket => "bitbucket",
    Unknown => "unknown",
});

str_enum!(JobKind {
    VulnScan => "vuln_scan",
    Feature => "feature",
    Bugfix => "bugfix",
});

str_enum!(JobStatus {
    Queued => "queued",
    Running => "running",
    // O Claude fez uma pergunta (ou mostrou um plano) e espera a sua resposta.
    WaitingUser => "waiting_user",
    // Varredura sem vulnerabilidades acima do limite configurado.
    Clean => "clean",
    // PR/MR aberto e aguardando revisão humana.
    PrOpen => "pr_open",
    // Branch enviada, mas o host não é suportado para abrir PR automaticamente.
    Pushed => "pushed",
    Merged => "merged",
    Closed => "closed",
    // Claude não conseguiu produzir alterações.
    NoChanges => "no_changes",
    Failed => "failed",
    Cancelled => "cancelled",
});

str_enum!(Trigger {
    Schedule => "schedule",
    Manual => "manual",
    Request => "request",
    Retry => "retry",
});

impl JobStatus {
    pub fn is_terminal(&self) -> bool {
        !matches!(self, JobStatus::Queued | JobStatus::Running)
    }
}

impl JobKind {
    /// Pedidos explícitos do usuário passam na frente das varreduras.
    pub fn priority(&self) -> i64 {
        match self {
            JobKind::VulnScan => 0,
            JobKind::Feature | JobKind::Bugfix => 10,
        }
    }

    pub fn label_pt(&self) -> &'static str {
        match self {
            JobKind::VulnScan => "Varredura de vulnerabilidades",
            JobKind::Feature => "Feature",
            JobKind::Bugfix => "Correção de bug",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Repo {
    pub id: i64,
    pub name: String,
    pub path: String,
    pub remote_url: Option<String>,
    pub provider: Provider,
    /// Quando vazio, é detectado a partir de `origin/HEAD` a cada job.
    pub default_branch: Option<String>,
    pub enabled: bool,
    pub scan_enabled: bool,
    pub test_command: Option<String>,
    /// Instruções extras do dono do repositório repassadas ao Claude.
    pub notes: Option<String>,
    /// Comando que abre o projeto, para ver o resultado funcionando.
    pub run_command: Option<String>,
    /// Arquivos fora do git (um por linha, ex.: `.env`) copiados para a prévia.
    pub run_files: Option<String>,
    /// Tirar a imagem de antes e depois sozinho quando um pedido fica pronto.
    pub auto_preview: bool,
    /// Empresa (ou cliente) que agrupa os projetos na interface.
    pub company: Option<String>,
    /// Imagem guardada na pasta do app; vazio quando você tirou o ícone.
    pub icon: Option<String>,
    pub last_scan_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoPatch {
    pub name: Option<String>,
    pub enabled: Option<bool>,
    pub scan_enabled: Option<bool>,
    /// `Some("")` limpa o campo.
    pub test_command: Option<String>,
    pub default_branch: Option<String>,
    pub notes: Option<String>,
    pub run_command: Option<String>,
    pub run_files: Option<String>,
    pub auto_preview: Option<bool>,
    pub company: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: i64,
    pub repo_id: i64,
    pub repo_name: String,
    pub kind: JobKind,
    pub status: JobStatus,
    pub stage: Option<String>,
    pub trigger: Trigger,
    pub title: String,
    pub description: Option<String>,
    pub branch: Option<String>,
    pub worktree_path: Option<String>,
    pub pr_url: Option<String>,
    pub pr_draft: bool,
    pub summary: Option<String>,
    pub error: Option<String>,
    /// Issue do GitHub/GitLab que deu origem ao pedido.
    pub issue_url: Option<String>,
    /// Mostrar um plano e esperar o seu ok antes de mexer no código.
    pub plan_first: bool,
    /// Branch de onde o trabalho saiu, para mostrar as mudanças.
    pub base_branch: Option<String>,
    /// Endereço da página onde a mudança aparece (ex.: `/agenda`).
    pub preview_path: Option<String>,
    pub findings_before: Option<serde_json::Value>,
    pub findings_after: Option<serde_json::Value>,
    pub cost_usd: Option<f64>,
    pub session_id: Option<String>,
    pub restarts: i64,
    /// Não executar antes deste horário (ex.: limite de uso da assinatura).
    pub not_before: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct NewJob {
    pub repo_id: i64,
    pub kind: JobKind,
    pub trigger: Trigger,
    pub title: String,
    pub description: Option<String>,
    pub issue_url: Option<String>,
    pub plan_first: bool,
}

/// Uma fala na conversa de um pedido.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: i64,
    pub job_id: i64,
    pub ts: DateTime<Utc>,
    /// `user` (você), `agent` (Claude) ou `app` (avisos do Lanterneiro).
    pub role: String,
    /// `text`, `plan`, `question`, `tests`, `pr`, `preview` ou `error`. Nas suas:
    /// `review` (comentários do PR) e `conflict` (trazer a branch padrão).
    pub kind: String,
    pub text: String,
    /// Imagens anexadas (caminhos na pasta de dados do app).
    pub attachments: Vec<String>,
    pub meta: Option<serde_json::Value>,
    /// Só para as suas mensagens: o Claude já recebeu.
    pub handled: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogLine {
    pub id: i64,
    pub job_id: i64,
    pub ts: DateTime<Utc>,
    pub level: String,
    pub text: String,
}

/// Repositório com dados agregados para a listagem.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoView {
    #[serde(flatten)]
    pub repo: Repo,
    pub open_prs: i64,
    pub active_jobs: i64,
    pub last_job_status: Option<JobStatus>,
    pub next_scan_at: Option<DateTime<Utc>>,
}
