//! Configurações globais, persistidas como JSON na tabela `settings`.

use serde::{Deserialize, Serialize};

use crate::audit::Severity;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Dia da varredura semanal: 0 = segunda ... 6 = domingo.
    pub scan_weekday: u32,
    /// Hora local (0-23) a partir da qual a varredura semanal fica devida.
    pub scan_hour: u32,
    /// Pausa somente as varreduras automáticas; pedidos manuais continuam rodando.
    pub paused: bool,
    pub max_concurrent_jobs: usize,

    /// Caminho do executável `claude`. Vazio = procurar no PATH.
    pub claude_binary: Option<String>,
    pub claude_model: Option<String>,
    /// low | medium | high | xhigh | max
    pub claude_effort: Option<String>,
    pub claude_timeout_minutes: u64,
    /// Por padrão o app remove ANTHROPIC_API_KEY do ambiente para garantir que
    /// o Claude Code use o login da assinatura (claude.ai).
    pub allow_api_key: bool,

    pub command_timeout_minutes: u64,
    /// Rodadas extras do Claude quando testes falham ou vulnerabilidades sobram.
    pub max_fix_attempts: u32,
    pub min_severity: Severity,
    /// Inclui achados do govulncheck em código que não é chamado.
    pub include_unreachable_go: bool,

    pub branch_prefix: String,
    /// Se os testes falharem, abre o PR como rascunho (true) ou descarta (false).
    pub draft_on_test_failure: bool,
    /// Não abre um novo PR de segurança enquanto o anterior não for revisado.
    pub skip_if_open_security_pr: bool,
    /// Proteção contra commits gigantes (ex.: node_modules sem .gitignore).
    pub max_changed_files: usize,
    /// Idioma dos títulos/descrições dos PRs.
    pub pr_language: String,

    pub notify_on_clean: bool,
    pub keep_failed_worktrees_days: u32,
    /// Diretórios extras adicionados ao PATH (separados por `;` ou `:` conforme o SO).
    pub extra_path: Option<String>,
    /// Marca que o início automático já foi configurado na primeira execução.
    pub autostart_initialized: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            scan_weekday: 0,
            scan_hour: 9,
            paused: false,
            max_concurrent_jobs: 2,
            claude_binary: None,
            claude_model: None,
            claude_effort: None,
            claude_timeout_minutes: 60,
            allow_api_key: false,
            command_timeout_minutes: 30,
            max_fix_attempts: 2,
            min_severity: Severity::Low,
            include_unreachable_go: false,
            branch_prefix: "ai-maintainer/".into(),
            draft_on_test_failure: true,
            skip_if_open_security_pr: true,
            max_changed_files: 300,
            pr_language: "português do Brasil".into(),
            notify_on_clean: false,
            keep_failed_worktrees_days: 7,
            extra_path: None,
            autostart_initialized: false,
        }
    }
}

impl Settings {
    /// Corrige valores fora de faixa vindos da interface.
    pub fn sanitized(mut self) -> Self {
        self.scan_weekday = self.scan_weekday.min(6);
        self.scan_hour = self.scan_hour.min(23);
        self.max_concurrent_jobs = self.max_concurrent_jobs.clamp(1, 8);
        self.claude_timeout_minutes = self.claude_timeout_minutes.clamp(5, 24 * 60);
        self.command_timeout_minutes = self.command_timeout_minutes.clamp(1, 6 * 60);
        self.max_fix_attempts = self.max_fix_attempts.min(5);
        self.max_changed_files = self.max_changed_files.max(10);
        let prefix = self.branch_prefix.trim().trim_start_matches('/').to_string();
        self.branch_prefix = if prefix.is_empty() {
            "ai-maintainer/".into()
        } else if prefix.ends_with('/') || prefix.ends_with('-') {
            prefix
        } else {
            format!("{prefix}/")
        };
        for opt in [&mut self.claude_binary, &mut self.claude_model, &mut self.claude_effort, &mut self.extra_path] {
            if opt.as_deref().map(str::trim).is_some_and(str::is_empty) {
                *opt = None;
            }
        }
        if self.pr_language.trim().is_empty() {
            self.pr_language = Settings::default().pr_language;
        }
        self
    }
}
