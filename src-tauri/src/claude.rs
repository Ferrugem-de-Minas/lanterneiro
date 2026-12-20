//! Integração com o Claude Code CLI em modo headless (`claude -p`).
//!
//! A autenticação é a do próprio CLI: quando você faz `claude` → `/login` com a
//! sua conta Pro/Max, o app usa essa assinatura. Para garantir isso, as
//! variáveis `ANTHROPIC_API_KEY`/`ANTHROPIC_AUTH_TOKEN` são removidas do
//! ambiente do processo filho (a menos que `allowApiKey` esteja ligado).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, TimeZone, Utc};
use serde_json::{json, Value};

use crate::events::{truncate, JobCtx};
use crate::process::{self, CmdSpec};
use crate::settings::Settings;

/// Ferramentas liberadas para o Claude dentro do worktree.
const ALLOWED_TOOLS: &[&str] = &["Read", "Edit", "Write", "Glob", "Grep", "Bash", "TodoWrite", "TaskCreate", "TaskUpdate"];

const READ_ONLY_TOOLS: &[&str] = &["Read", "Glob", "Grep", "TodoWrite", "TaskCreate", "TaskUpdate"];

/// Operações reservadas ao app: commit, push e abertura de PR acontecem fora
/// do Claude, depois das verificações.
const DENIED_TOOLS: &[&str] = &[
    "Bash(git push *)",
    "Bash(git push)",
    "Bash(git remote *)",
    "Bash(git commit *)",
    "Bash(git reset --hard *)",
    "Bash(git checkout *)",
    "Bash(git switch *)",
    "Bash(git rebase *)",
    "Bash(git branch -D *)",
    "Bash(git worktree *)",
    "Bash(gh *)",
    "Bash(glab *)",
    "WebFetch",
    "WebSearch",
];

pub struct ClaudeRequest {
    pub prompt: String,
    pub cwd: PathBuf,
    pub resume_session: Option<String>,
    pub json_schema: Option<Value>,
    pub system_append: String,
    /// Só ler: usado para mostrar um plano antes de mexer no código.
    pub read_only: bool,
    /// Pasta extra que o Claude pode ler (imagens anexadas).
    pub extra_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, Default)]
pub struct ClaudeResult {
    pub session_id: Option<String>,
    pub text: String,
    pub structured: Option<Value>,
    pub cost_usd: Option<f64>,
    pub num_turns: Option<u64>,
}

/// A sessão anterior não existe mais (o Claude Code apaga as antigas).
#[derive(Debug)]
pub struct SessionGone;

impl std::fmt::Display for SessionGone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a conversa anterior com o Claude não existe mais")
    }
}

impl std::error::Error for SessionGone {}

/// Limite de uso da assinatura atingido; o job volta para a fila depois.
#[derive(Debug)]
pub struct UsageLimit {
    pub reset_at: Option<DateTime<Utc>>,
}

impl std::fmt::Display for UsageLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.reset_at {
            Some(t) => write!(f, "limite de uso do Claude atingido (libera em {t})"),
            None => write!(f, "limite de uso do Claude atingido"),
        }
    }
}

impl std::error::Error for UsageLimit {}

/// Encontra o executável do Claude Code.
pub fn find_binary(settings: &Settings) -> Option<PathBuf> {
    if let Some(p) = settings.claude_binary.as_deref() {
        let p = PathBuf::from(p);
        return p.exists().then_some(p);
    }
    if let Some(p) = process::resolve_program("claude") {
        return Some(p);
    }
    let home = crate::env_path::home_dir()?;
    let candidates = if cfg!(windows) {
        vec![home.join(".local\\bin\\claude.exe"), home.join("AppData\\Roaming\\npm\\claude.cmd")]
    } else {
        vec![home.join(".local/bin/claude"), home.join(".claude/local/claude")]
    };
    candidates.into_iter().find(|p| p.exists())
}

fn base_spec(settings: &Settings, cwd: &Path) -> Result<CmdSpec> {
    let bin = find_binary(settings).ok_or_else(|| {
        anyhow!("Claude Code CLI não encontrado. Instale com `npm i -g @anthropic-ai/claude-code` ou pelo instalador oficial e faça login com `claude`.")
    })?;
    let mut spec = CmdSpec::new(bin.to_string_lossy(), cwd);
    if !settings.allow_api_key {
        spec.env_remove = vec!["ANTHROPIC_API_KEY".into(), "ANTHROPIC_AUTH_TOKEN".into()];
    }
    Ok(spec)
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthStatus {
    pub logged_in: bool,
    pub auth_method: Option<String>,
    pub raw: Option<Value>,
}

/// `claude auth status --json`, sem iniciar uma sessão.
pub async fn auth_status(settings: &Settings) -> Result<AuthStatus> {
    let cwd = std::env::temp_dir();
    let spec = base_spec(settings, &cwd)?.args(["auth", "status", "--json"]).timeout(Duration::from_secs(30));
    let out = process::run(None, spec).await?;
    let v: Value = serde_json::from_str(out.stdout.trim()).map_err(|_| anyhow!("resposta inesperada: {}", out.combined().trim()))?;
    Ok(AuthStatus {
        logged_in: v.get("loggedIn").and_then(Value::as_bool).unwrap_or(false),
        auth_method: v.get("authMethod").and_then(Value::as_str).map(String::from),
        raw: Some(v),
    })
}

pub async fn version(settings: &Settings) -> Option<String> {
    let spec = base_spec(settings, &std::env::temp_dir()).ok()?.arg("--version").timeout(Duration::from_secs(20));
    let out = process::run(None, spec).await.ok()?;
    out.success().then(|| out.stdout.trim().to_string())
}

/// Roda uma sessão headless do Claude no worktree, transmitindo o progresso
/// para o log do job.
pub async fn run(ctx: &JobCtx, settings: &Settings, req: ClaudeRequest) -> Result<ClaudeResult> {
    let mut spec = base_spec(settings, &req.cwd)?;
    spec.args = vec!["-p".into(), "--output-format".into(), "stream-json".into(), "--verbose".into()];
    if let Some(dir) = &req.extra_dir {
        spec.args.extend(["--add-dir".into(), dir.to_string_lossy().into_owned()]);
    }
    spec.args.extend(["--permission-mode".into(), if req.read_only { "default" } else { "acceptEdits" }.into()]);
    spec.args.push("--allowedTools".into());
    spec.args.extend(if req.read_only { READ_ONLY_TOOLS } else { ALLOWED_TOOLS }.iter().map(|s| s.to_string()));
    spec.args.push("--disallowedTools".into());
    spec.args.extend(DENIED_TOOLS.iter().map(|s| s.to_string()));
    if req.read_only {
        // Uma permissão no settings.json do usuário não pode liberar a escrita aqui.
        spec.args.extend(["Edit", "Write", "NotebookEdit", "Bash"].map(String::from));
    }
    if let Some(m) = &settings.claude_model {
        spec.args.extend(["--model".into(), m.clone()]);
    }
    if let Some(e) = &settings.claude_effort {
        spec.args.extend(["--effort".into(), e.clone()]);
    }
    if let Some(s) = &req.resume_session {
        spec.args.extend(["--resume".into(), s.clone()]);
    }
    if let Some(schema) = &req.json_schema {
        spec.args.extend(["--json-schema".into(), schema.to_string()]);
    }
    if !req.system_append.is_empty() {
        spec.args.extend(["--append-system-prompt".into(), req.system_append.clone()]);
    }
    // O prompt vai pelo stdin: evita o limite de tamanho da linha de comando no Windows.
    spec.stdin = Some(req.prompt.clone());
    spec.timeout = Duration::from_secs(settings.claude_timeout_minutes * 60);
    spec.log_stdout = false;

    let state = Arc::new(Mutex::new(StreamState::default()));
    let handler_state = state.clone();
    let handler_ctx = ctx.clone();
    spec.on_stdout = Some(Arc::new(move |line: &str| {
        let mut st = handler_state.lock().unwrap_or_else(|e| e.into_inner());
        handle_stream_line(&handler_ctx, &mut st, line);
    }));

    ctx.info(if req.resume_session.is_some() { "Retomando a sessão do Claude…" } else { "Iniciando o Claude…" });
    let out = process::run(Some(ctx), spec).await?;
    let st = state.lock().unwrap_or_else(|e| e.into_inner()).clone();

    let Some(result) = st.result else {
        let all = out.combined();
        check_session(&all)?;
        check_usage_limit(&all)?;
        let code = out.code.map(|c| c.to_string()).unwrap_or_else(|| "encerrado por sinal".into());
        bail!("o Claude terminou sem resultado (código {code}). {}", auth_hint(&all));
    };
    let text = result.get("result").and_then(Value::as_str).unwrap_or_default().to_string();
    let is_error = result.get("is_error").and_then(Value::as_bool).unwrap_or(false)
        || result.get("subtype").and_then(Value::as_str).is_some_and(|s| s != "success");
    if is_error {
        check_session(&format!("{text}\n{}\n{}", result.get("errors").map(Value::to_string).unwrap_or_default(), out.stderr))?;
        check_usage_limit(&text)?;
        bail!("o Claude retornou erro: {} {}", truncate(&text, 400), auth_hint(&text));
    }
    Ok(ClaudeResult {
        session_id: result.get("session_id").and_then(Value::as_str).map(String::from).or(st.session_id),
        structured: result.get("structured_output").cloned().filter(|v| !v.is_null()),
        cost_usd: result.get("total_cost_usd").and_then(Value::as_f64),
        num_turns: result.get("num_turns").and_then(Value::as_u64),
        text,
    })
}

#[derive(Default, Clone)]
struct StreamState {
    session_id: Option<String>,
    result: Option<Value>,
}

fn handle_stream_line(ctx: &JobCtx, st: &mut StreamState, line: &str) {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        if !line.trim().is_empty() {
            ctx.log("claude", line);
        }
        return;
    };
    match v.get("type").and_then(Value::as_str) {
        Some("system") if v.get("subtype").and_then(Value::as_str) == Some("init") => {
            st.session_id = v.get("session_id").and_then(Value::as_str).map(String::from);
            let model = v.get("model").and_then(Value::as_str).unwrap_or("?");
            ctx.log("claude", format!("Sessão iniciada (modelo {model})"));
        }
        Some("assistant") => {
            for block in v.pointer("/message/content").and_then(Value::as_array).into_iter().flatten() {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        let t = block.get("text").and_then(Value::as_str).unwrap_or_default();
                        ctx.log("claude", truncate(t, 1500));
                    }
                    Some("tool_use") => {
                        let name = block.get("name").and_then(Value::as_str).unwrap_or("?");
                        let input = block.get("input").cloned().unwrap_or_default();
                        if matches!(name, "TodoWrite" | "TaskCreate" | "TaskUpdate") {
                            ctx.log("todo", json!({ "tool": name, "input": input }).to_string());
                            continue;
                        }
                        if matches!(name, "StructuredOutput" | "ToolSearch") {
                            continue;
                        }
                        ctx.log("tool", format!("{name}: {}", describe_tool_input(&input)));
                    }
                    _ => {}
                }
            }
        }
        Some("user") => {
            for block in v.pointer("/message/content").and_then(Value::as_array).into_iter().flatten() {
                if block.get("is_error").and_then(Value::as_bool) == Some(true) {
                    let content = match block.get("content") {
                        Some(Value::String(s)) => s.clone(),
                        Some(other) => other.to_string(),
                        None => String::new(),
                    };
                    ctx.log("warn", format!("↳ {}", truncate(&content, 600)));
                }
            }
        }
        Some("result") => st.result = Some(v),
        _ => {}
    }
}

fn describe_tool_input(input: &Value) -> String {
    for key in ["command", "file_path", "pattern", "path", "description"] {
        if let Some(s) = input.get(key).and_then(Value::as_str) {
            return truncate(s, 300);
        }
    }
    truncate(&input.to_string(), 200)
}

fn auth_hint(text: &str) -> &'static str {
    let t = text.to_lowercase();
    if t.contains("login") || t.contains("not logged") || t.contains("invalid api key") || t.contains("authentication") || t.contains("oauth") {
        "Abra um terminal, rode `claude` e use /login com a sua conta Claude."
    } else {
        ""
    }
}

fn check_session(text: &str) -> Result<()> {
    if text.contains("No conversation found") {
        return Err(SessionGone.into());
    }
    Ok(())
}

/// Detecta mensagens como "Claude AI usage limit reached|1734567890".
fn check_usage_limit(text: &str) -> Result<()> {
    let lower = text.to_lowercase();
    if !(lower.contains("usage limit") || lower.contains("rate limit") || lower.contains("limit reached")) {
        return Ok(());
    }
    let reset_at = text
        .split('|')
        .nth(1)
        .and_then(|s| s.trim().chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse::<i64>().ok())
        .and_then(|ts| Utc.timestamp_opt(ts, 0).single());
    Err(UsageLimit { reset_at }.into())
}

/// Esquema da resposta estruturada pedida ao Claude ao final de cada sessão.
pub fn result_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "pr_title": {"type": "string", "description": "Título do PR no estilo conventional commits"},
            "pr_body": {"type": "string", "description": "Descrição do PR em markdown"},
            "changes_made": {"type": "boolean", "description": "true se algum arquivo foi alterado"},
            "tests_run": {"type": "string", "description": "Comandos de teste executados e resultado"},
            "fixed": {"type": "array", "items": {"type": "string"}, "description": "IDs das vulnerabilidades corrigidas"},
            "not_fixed": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {"id": {"type": "string"}, "reason": {"type": "string"}},
                    "required": ["id", "reason"]
                }
            },
            "assumptions": {"type": "array", "items": {"type": "string"}},
            "reply": {"type": "string", "description": "Message shown to the person in the app's chat: short, plain language, markdown"},
            "preview_path": {"type": "string", "description": "If the change can be seen on a page when the project runs in a browser, the path of the page that shows it best, starting with / (e.g. /orders?tab=open). Empty when no page shows it"},
            "questions": {
                "type": "array",
                "description": "Only when essential information is missing; leave empty otherwise",
                "items": {
                    "type": "object",
                    "properties": {
                        "question": {"type": "string"},
                        "options": {"type": "array", "items": {"type": "string"}, "description": "Short suggested answers, if any"}
                    },
                    "required": ["question"]
                }
            }
        },
        "required": ["pr_title", "pr_body", "changes_made"]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_limit_detection() {
        let err = check_usage_limit("Claude AI usage limit reached|1767225600").unwrap_err();
        let ul = err.downcast_ref::<UsageLimit>().expect("UsageLimit");
        assert_eq!(ul.reset_at.unwrap().timestamp(), 1767225600);
        assert!(check_usage_limit("tudo certo").is_ok());
    }
}
