//! Ciclo de vida de um job:
//!
//! preparar worktree → (auditar) → Claude corrige → verificar (testes +
//! nova auditoria) → nova rodada se necessário → commit → push → PR.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use chrono::Utc;

use crate::audit::{self, AuditDiff};
use crate::claude::{self, ClaudeRequest, SessionGone};
use crate::events::JobCtx;
use crate::git::{self, Start};
use crate::models::{Job, JobKind, Message, Provider, Repo};
use crate::process::program_exists;
use crate::prompts::{self, ClaudeReport, PrContext};
use crate::providers::{self, PrRequest, PrState};
use crate::settings::Settings;
use crate::verify::{self, TestOutcome};

#[derive(Debug, Clone)]
pub enum Outcome {
    /// Auditoria sem achados.
    Clean { summary: String },
    /// O Claude não produziu alterações aproveitáveis.
    NoChanges { summary: String },
    PrOpened { url: String, draft: bool, title: String, summary: String },
    /// Branch enviada, mas o PR precisa ser aberto à mão.
    Pushed { summary: String },
    /// Pedido: o Claude perguntou algo, mostrou um plano ou só respondeu.
    Waiting { summary: String },
    /// Pedido que já tinha PR: o Claude respondeu sem mudar nada.
    Replied { summary: String },
}

struct Work<'a> {
    ctx: &'a JobCtx,
    settings: &'a Settings,
    repo: &'a Repo,
    job: &'a Job,
    wt: PathBuf,
    base: String,
    branch: String,
    provider: Provider,
    start: Start,
    attachments: PathBuf,
}

pub fn branch_name(settings: &Settings, job: &Job) -> String {
    let date = Utc::now().format("%Y%m%d");
    let p = &settings.branch_prefix;
    match job.kind {
        JobKind::VulnScan => format!("{p}security-{date}-{}", job.id),
        JobKind::Feature => format!("{p}feature-{}-{}", git::slugify(&job.title, 40), job.id),
        JobKind::Bugfix => format!("{p}fix-{}-{}", git::slugify(&job.title, 40), job.id),
    }
}

pub async fn run_job(ctx: &JobCtx, settings: &Settings, repo: &Repo, job: &Job, worktrees_dir: &Path) -> Result<Outcome> {
    let repo_path = PathBuf::from(&repo.path);
    if !repo_path.join(".git").exists() {
        bail!("{} não existe mais ou não é um repositório git", repo.path);
    }

    // O remote pode ter mudado desde o cadastro.
    let info = git::inspect(&repo_path).await?;
    if info.remote_url != repo.remote_url || info.provider != repo.provider {
        ctx.db.set_repo_remote(repo.id, info.remote_url.as_deref(), info.provider)?;
    }
    if info.remote_url.is_none() {
        bail!("o repositório não tem remote `origin`; não há para onde enviar o PR");
    }
    let base = match repo.default_branch.clone().or(info.default_branch) {
        Some(b) => b,
        None => bail!("não foi possível detectar a branch padrão; defina-a nas configurações do repositório"),
    };

    let request = job.kind != JobKind::VulnScan;
    let mut branch = match &job.branch {
        // Um pedido continua sempre na mesma branch, mesmo se o prefixo mudar.
        Some(b) if request && b.starts_with(&settings.branch_prefix) => b.clone(),
        _ => branch_name(settings, job),
    };
    if let Some(url) = job.pr_url.as_deref().filter(|_| request) {
        let state = providers::pr_state(info.provider, &repo_path, url).await.context("consultando o PR deste pedido")?;
        if state != PrState::Open {
            // O PR anterior já foi resolvido: o que vier agora sai em um novo.
            branch = format!("{}-{}", branch_name(settings, job), ctx.db.messages(job.id)?.last().map_or(0, |m| m.id));
            ctx.say("app", "text", "O PR anterior já foi encerrado. As novas mudanças vão para um PR novo.", None);
            ctx.update(|j| {
                j.pr_url = None;
                j.pr_draft = false;
            })?;
        }
    }
    git::assert_safe_branch(&branch, &base, &settings.branch_prefix)?;
    let wt = worktrees_dir.join(repo.id.to_string()).join(job.id.to_string());
    ctx.update(|j| {
        j.branch = Some(branch.clone());
        j.worktree_path = Some(wt.to_string_lossy().into_owned());
        j.base_branch = Some(base.clone());
    })?;

    ctx.stage("preparando");
    let start = git::prepare_worktree(ctx, &repo_path, &wt, &branch, &base, request).await?;

    let work = Work {
        ctx,
        settings,
        repo,
        job,
        wt: wt.clone(),
        base,
        branch: branch.clone(),
        provider: info.provider,
        start,
        attachments: worktrees_dir.with_file_name("attachments"),
    };
    let res = match job.kind {
        JobKind::VulnScan => vuln_flow(&work).await,
        JobKind::Feature | JobKind::Bugfix => request_flow(&work).await,
    };

    let keep = match &res {
        // A conversa continua deste ponto, com os arquivos como estão.
        Ok(Outcome::Waiting { .. }) => true,
        Ok(_) => false,
        Err(_) => request || !ctx.cancel.is_cancelled(),
    };
    if !keep {
        git::remove_worktree(Some(ctx), &repo_path, &wt, Some(&branch)).await;
    } else if res.is_err() {
        ctx.warn(format!("Worktree mantido para inspeção em {}", wt.display()));
    }
    res
}

async fn claude_round(w: &Work<'_>, prompt: String, read_only: bool) -> Result<ClaudeReport> {
    let resume = w.ctx.db.get_job(w.job.id)?.session_id;
    let res = claude::run(
        w.ctx,
        w.settings,
        ClaudeRequest {
            prompt,
            cwd: w.wt.clone(),
            resume_session: resume,
            json_schema: Some(claude::result_schema()),
            system_append: prompts::system_append(w.settings, w.job.kind != JobKind::VulnScan),
            read_only,
            extra_dir: w.attachments.is_dir().then(|| w.attachments.clone()),
        },
    )
    .await?;
    w.ctx.update(|j| {
        if res.session_id.is_some() {
            j.session_id = res.session_id.clone();
        }
        if let Some(c) = res.cost_usd {
            j.cost_usd = Some(j.cost_usd.unwrap_or(0.0) + c);
        }
    })?;
    let report = res
        .structured
        .clone()
        .and_then(|v| serde_json::from_value::<ClaudeReport>(v).ok())
        .unwrap_or_else(|| ClaudeReport { pr_body: res.text.clone(), changes_made: true, ..Default::default() });
    if let Some(t) = res.num_turns {
        w.ctx.info(format!("Claude concluiu a rodada em {t} turnos."));
    }
    Ok(report)
}

fn timeout(settings: &Settings) -> Duration {
    Duration::from_secs(settings.command_timeout_minutes * 60)
}

async fn ensure_changes(w: &Work<'_>) -> Result<bool> {
    let ch = git::changes(w.ctx, &w.wt, &w.start.reference).await?;
    // Trazer a branch padrão soma os arquivos dela, que não são deste pedido.
    let merging = git::merging(&w.wt).await;
    if ch.files.len() > w.settings.max_changed_files && !merging {
        bail!(
            "{} arquivos alterados excede o limite de {} (falta .gitignore para pastas geradas?)",
            ch.files.len(),
            w.settings.max_changed_files
        );
    }
    if !ch.is_empty() {
        w.ctx.info(format!("{} arquivo(s) alterado(s).", ch.files.len()));
    }
    Ok(!ch.is_empty() || merging)
}

async fn vuln_flow(w: &Work<'_>) -> Result<Outcome> {
    let ctx = w.ctx;
    ctx.stage("auditando dependências");
    let before = audit::run(ctx, &w.wt, w.settings).await?;
    ctx.update(|j| j.findings_before = serde_json::to_value(&before).ok())?;

    if before.findings.is_empty() {
        if !before.targets.is_empty() && before.errors.len() == before.targets.len() {
            bail!("todas as auditorias falharam: {}", before.errors.join("; "));
        }
        let mut summary = format!("Nenhuma vulnerabilidade encontrada ({} alvo(s) auditado(s)).", before.targets.len());
        if !before.skipped.is_empty() {
            summary.push_str(&format!(" Não auditados: {}.", before.skipped.join(", ")));
        }
        if !before.errors.is_empty() {
            summary.push_str(&format!(" Erros: {}.", before.errors.join("; ")));
        }
        return Ok(Outcome::Clean { summary });
    }

    ctx.info(format!("{} vulnerabilidade(s) acima do limite. Pedindo correção ao Claude.", before.findings.len()));
    ctx.stage("corrigindo com Claude");
    let mut report = claude_round(w, prompts::vuln_fix(w.repo, &before, &w.base), false).await?;

    let mut attempt = 1;
    let (test, diff) = loop {
        ctx.check_cancel()?;
        if !ensure_changes(w).await? {
            let reasons: Vec<String> = report.not_fixed.iter().map(|n| format!("{}: {}", n.id, n.reason)).collect();
            let summary = if reasons.is_empty() {
                format!("{} vulnerabilidade(s) encontradas, mas o Claude não fez alterações.", before.findings.len())
            } else {
                format!("Sem correção automática. {}", reasons.join(" | "))
            };
            return Ok(Outcome::NoChanges { summary });
        }
        ctx.stage("verificando");
        let test = verify::run_tests(ctx, &w.wt, w.repo.test_command.as_deref(), timeout(w.settings)).await?;
        ctx.info(test.label_pt());
        ctx.stage("auditando novamente");
        let after = audit::run(ctx, &w.wt, w.settings).await?;
        let diff = audit::diff(&before.findings, &after.findings);
        ctx.update(|j| j.findings_after = serde_json::to_value(&after).ok())?;
        ctx.info(format!(
            "Corrigidas: {} · pendentes: {} · novas: {}",
            diff.fixed.len(),
            diff.remaining.len(),
            diff.introduced.len()
        ));

        // Pendências que o Claude já justificou não motivam nova rodada.
        let explained = |id: &str| report.not_fixed.iter().any(|n| n.id == id);
        let unexplained = diff.remaining.iter().any(|f| !explained(&f.id) && !f.aliases.iter().any(|a| explained(a)));
        let needs_more = test.failed() || unexplained || !diff.introduced.is_empty();
        if !needs_more || attempt > w.settings.max_fix_attempts {
            break (test, diff);
        }
        attempt += 1;
        ctx.stage(&format!("nova rodada de correção ({attempt})"));
        report = claude_round(w, prompts::vuln_feedback(&test, &diff), false).await?;
    };

    if diff.fixed.is_empty() {
        return Ok(Outcome::NoChanges {
            summary: "O Claude alterou arquivos, mas nenhuma vulnerabilidade foi resolvida; nada foi enviado.".into(),
        });
    }
    if report.pr_title.trim().is_empty() {
        report.pr_title = format!("fix(deps): corrige {} vulnerabilidade(s) em dependências", diff.fixed.len());
    }
    let summary = format!(
        "{} corrigida(s), {} pendente(s). {}",
        diff.fixed.len(),
        diff.remaining.len(),
        test.label_pt()
    );
    finalize(w, &report, &test, Some(&diff), attempt, summary).await
}

/// Uma rodada da conversa. Se a sessão anterior sumiu, recomeça com a conversa
/// inteira; só depois que o Claude responde as mensagens contam como entregues.
async fn talk(w: &Work<'_>, prompt: String, delivered: &[Message], plan: bool) -> Result<ClaudeReport> {
    let suffix = if plan { prompts::PLAN_ONLY } else { "" };
    let report = match claude_round(w, format!("{prompt}{suffix}"), plan).await {
        Err(e) if e.downcast_ref::<SessionGone>().is_some() => {
            w.ctx.warn("A sessão anterior do Claude não existe mais; recomeçando com a conversa inteira.");
            w.ctx.update(|j| j.session_id = None)?;
            let full = prompts::request(w.repo, w.job, &w.base, &w.ctx.db.messages(w.job.id)?);
            claude_round(w, format!("{full}{suffix}"), plan).await?
        }
        other => other?,
    };
    w.ctx.db.mark_handled(delivered)?;
    Ok(report)
}

async fn request_flow(w: &Work<'_>) -> Result<Outcome> {
    let ctx = w.ctx;
    let current = ctx.db.get_job(w.job.id)?;
    let resumed = current.session_id.is_some();
    let work_lost = resumed && !w.start.reused && !w.start.continued;
    let mut pending = ctx.db.pending_messages(w.job.id)?;

    // Retomada depois de uma falha no fim (push, abertura do PR): o trabalho já está pronto.
    let finished = resumed && pending.is_empty() && !w.job.plan_first && (w.start.continued || ensure_changes(w).await?);
    let mut prompt = if finished {
        None
    } else if resumed {
        Some(prompts::follow_up(&pending, work_lost))
    } else {
        Some(prompts::request(w.repo, w.job, &w.base, &ctx.db.messages(w.job.id)?))
    };

    let mut report = ClaudeReport::default();
    let mut attempt = 1;
    let test = loop {
        ctx.check_cancel()?;
        if let Some(mut p) = prompt.take() {
            if pending.iter().any(|m| m.kind == "conflict") {
                ctx.stage("preparando");
                let files = git::start_merge(ctx, &w.wt, &w.base).await?;
                p.push_str(&prompts::merging(&w.base, &files));
            }
            ctx.stage(if w.job.plan_first { "planejando" } else { "trabalhando" });
            report = talk(w, p, &pending, w.job.plan_first).await?;
            if let Some(path) = preview_path(&report.preview_path) {
                ctx.update(|j| j.preview_path = Some(path))?;
            }
            let asked = (!report.questions.is_empty()).then(|| serde_json::json!({ "questions": report.questions }));
            // Se o trabalho já foi feito, a dúvida não segura o PR: aparece junto da resposta.
            if asked.is_some() && !report.changes_made && !w.job.plan_first {
                let text = if report.reply.trim().is_empty() { "Preciso de uma informação para continuar." } else { report.reply.trim() };
                ctx.say("agent", "question", text, asked);
                return Ok(Outcome::Waiting { summary: report.questions[0].question.clone() });
            }
            let reply = [&report.reply, &report.pr_body].into_iter().find(|t| !t.trim().is_empty()).cloned().unwrap_or_default();
            if w.job.plan_first {
                ctx.say("agent", "plan", if reply.is_empty() { "Não consegui montar um plano." } else { &reply }, asked);
                return Ok(Outcome::Waiting { summary: "O plano está pronto para a sua aprovação.".into() });
            }
            if !reply.is_empty() {
                ctx.say("agent", "text", &reply, asked);
            }
        }
        // O que você escreveu enquanto o Claude trabalhava entra antes dos testes.
        pending = ctx.db.pending_messages(w.job.id)?;
        if !pending.is_empty() {
            prompt = Some(prompts::follow_up(&pending, false));
            continue;
        }
        let left = git::unresolved(&w.wt).await?;
        if !left.is_empty() {
            if attempt > w.settings.max_fix_attempts {
                bail!("ainda há conflitos em: {}", left.join(", "));
            }
            attempt += 1;
            prompt = Some(prompts::merging(&w.base, &left));
            continue;
        }
        let changed = ensure_changes(w).await?;
        if !changed && current_pr(w)?.is_some() {
            return Ok(Outcome::Replied { summary: "O Claude respondeu. O PR continua como estava.".into() });
        }
        if !changed && !w.start.continued {
            return Ok(Outcome::Waiting { summary: "O Claude respondeu sem mudar o código.".into() });
        }
        ctx.stage("testando");
        let test = verify::run_tests(ctx, &w.wt, w.repo.test_command.as_deref(), timeout(w.settings)).await?;
        ctx.info(test.label_pt());
        if test.failed() && attempt <= w.settings.max_fix_attempts {
            attempt += 1;
            ctx.stage("corrigindo os testes");
            report = talk(w, prompts::request_feedback(&test), &[], false).await?;
            if report.questions.is_empty() || report.changes_made {
                continue;
            }
            ctx.say("agent", "question", &report.reply, Some(serde_json::json!({ "questions": report.questions })));
            return Ok(Outcome::Waiting { summary: report.questions[0].question.clone() });
        }
        pending = ctx.db.pending_messages(w.job.id)?;
        if pending.is_empty() {
            break test;
        }
        attempt = 1;
        prompt = Some(prompts::follow_up(&pending, false));
    };

    if report.pr_title.trim().is_empty() {
        let prefix = if w.job.kind == JobKind::Bugfix { "fix" } else { "feat" };
        report.pr_title = format!("{prefix}: {}", w.job.title);
    }
    let meta = match &test {
        TestOutcome::Passed => Some(serde_json::json!({ "ok": true })),
        TestOutcome::Failed { tail } => Some(serde_json::json!({ "ok": false, "tail": tail })),
        TestOutcome::NotConfigured => None,
    };
    if let Some(mut meta) = meta {
        meta["command"] = w.repo.test_command.clone().into();
        ctx.say("app", "tests", if test.failed() { "Os testes falharam" } else { "Os testes passaram" }, Some(meta));
    }
    let summary = test.label_pt().to_string();
    let out = finalize(w, &report, &test, None, attempt, summary).await?;
    match &out {
        Outcome::PrOpened { url, draft, .. } => {
            let text = if w.job.pr_url.as_deref() == Some(url) { "Ajuste enviado para o PR" } else { "PR aberto para você revisar" };
            ctx.say("app", "pr", text, Some(serde_json::json!({ "url": url, "draft": draft })));
        }
        Outcome::Pushed { summary } => ctx.say("app", "text", summary.split_once(". ").map_or(summary.as_str(), |(_, s)| s), None),
        _ => {}
    }
    Ok(out)
}

/// Só um caminho dentro do próprio projeto; qualquer outra coisa é descartada.
fn preview_path(raw: &str) -> Option<String> {
    let p = raw.trim();
    let ok = p.starts_with('/') && !p.starts_with("//") && p.len() <= 300 && !p.contains(|c: char| c.is_whitespace() || c.is_control() || c == '\\');
    ok.then(|| p.to_string())
}

fn current_pr(w: &Work<'_>) -> Result<Option<String>> {
    Ok(w.ctx.db.get_job(w.job.id)?.pr_url)
}

/// Commit, push e PR. Não aprova nada: juntar na branch padrão é um comando
/// separado, que só a sua confirmação na interface dispara.
async fn finalize(
    w: &Work<'_>,
    report: &ClaudeReport,
    test: &TestOutcome,
    diff: Option<&AuditDiff>,
    attempts: u32,
    summary: String,
) -> Result<Outcome> {
    let ctx = w.ctx;
    if test.failed() && !w.settings.draft_on_test_failure {
        bail!("a verificação falhou após {attempts} rodada(s); PR não aberto (veja o log)");
    }
    let title = crate::events::truncate(report.pr_title.trim().lines().next().unwrap_or("chore: manutenção"), 120);

    ctx.stage("commit");
    let message = format!("{title}\n\nGerado automaticamente pelo Lanterneiro com Claude Code.\nJob #{}", w.job.id);
    git::commit_all(ctx, &w.wt, &message).await?;

    if let Some(p) = git::patch(&w.wt, &w.base, "HEAD").await {
        ctx.db.set_patch(w.job.id, &p)?;
    }

    ctx.stage("enviando");
    git::push_branch(ctx, &w.wt, &w.branch, &w.base, &w.settings.branch_prefix).await?;

    let existing = ctx.db.get_job(w.job.id)?;
    if let Some(url) = existing.pr_url.filter(|_| w.job.kind != JobKind::VulnScan) {
        let mut draft = existing.pr_draft;
        if draft && !test.failed() {
            match providers::mark_ready(ctx, w.provider, &w.wt, &url).await {
                Ok(()) => draft = false,
                Err(e) => ctx.warn(format!("não foi possível tirar o PR do rascunho: {e:#}")),
            }
        }
        ctx.info(format!("PR atualizado: {url}"));
        return Ok(Outcome::PrOpened { url, draft, title, summary });
    }

    let stat = git::diff_stat(&w.wt, &w.base).await;
    let body = prompts::pr_body(&PrContext {
        kind: w.job.kind,
        report,
        test,
        test_command: w.repo.test_command.as_deref(),
        diff,
        diff_stat: &stat,
        attempts,
        issue_url: w.job.issue_url.as_deref(),
    });

    let Some(cli) = providers::cli_for(w.provider) else {
        return Ok(Outcome::Pushed {
            summary: format!("{summary}. Branch `{}` enviada; o host não é GitHub/GitLab, abra o PR manualmente.", w.branch),
        });
    };
    if !program_exists(cli) {
        return Ok(Outcome::Pushed {
            summary: format!("{summary}. Branch `{}` enviada; instale e autentique `{cli}` para abrir PRs automaticamente.", w.branch),
        });
    }

    ctx.stage("abrindo PR");
    let draft = test.failed();
    let url = providers::create_pr(
        ctx,
        w.provider,
        &w.wt,
        PrRequest { base: &w.base, head: &w.branch, title: &title, body: &body, draft },
    )
    .await
    .context("abrindo PR")?;
    ctx.info(format!("PR aberto: {url}"));
    Ok(Outcome::PrOpened { url, draft, title, summary })
}

#[cfg(all(test, unix))]
mod tests {
    //! Teste de ponta a ponta com git real (remote "bare" local) e
    //! executáveis falsos para `claude` e `osv-scanner`.
    use super::*;
    use crate::db::Db;
    use crate::events::Events;
    use crate::models::{NewJob, Trigger};
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    use tokio_util::sync::CancellationToken;

    fn sh(cwd: &Path, cmd: &str) -> String {
        let out = Command::new("sh").arg("-c").arg(cmd).current_dir(cwd).output().unwrap();
        assert!(out.status.success(), "{cmd}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn script(path: &Path, body: &str) {
        std::fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    const FAKE_CLAUDE: &str = r#"PROMPT=$(cat)
has() { printf '%s' "$PROMPT" | grep -q "$1"; }
answer() { printf '{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"sess-1","structured_output":%s}\n' "$1"; exit 0; }
case "$*" in *"--resume sumiu"*) echo 'No conversation found with session ID: sumiu' >&2; exit 1;; esac
if has 'PLAN ONLY'; then
  case "$*" in *"--permission-mode default"*) ;; *) exit 9;; esac
  answer '{"pr_title":"","pr_body":"","changes_made":false,"reply":"Plano"}'
fi
if has 'have conflict markers'; then
  if has 'NAO RESOLVA'; then answer '{"pr_title":"x","pr_body":"b","changes_made":true}'; fi
  printf 'jinja2 2.4.1 e 3\n' > poetry.lock
  answer '{"pr_title":"fix: resolve conflito","pr_body":"b","changes_made":true,"reply":"Resolvi","preview_path":"/agenda"}'
fi
if has 'review_comments'; then
  echo revisado > revisado.txt
  answer '{"pr_title":"fix: revisão","pr_body":"b","changes_made":true,"reply":"Ajustei","preview_path":"//evil.com"}'
fi
if has 'AJUSTE'; then
  echo ajuste > ajuste.txt
  answer '{"pr_title":"feat: ajuste","pr_body":"b","changes_made":true,"reply":"Ajustei"}'
fi
if has 'PERGUNTE'; then
  answer '{"pr_title":"","pr_body":"","changes_made":false,"questions":[{"question":"Qual cor?","options":["azul","verde"]}]}'
fi
if printf '%s' "$PROMPT" | grep -q 'Findings (JSON)'; then
  printf 'jinja2 2.10.1\n' > poetry.lock
  TITLE="fix(deps): atualiza jinja2"
else
  echo hello > hello.txt
  TITLE="feat: adiciona hello"
fi
echo '{"type":"system","subtype":"init","session_id":"sess-1","model":"fake"}'
echo '{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Edit","input":{"file_path":"x"}}]}}'
printf '{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"sess-1","total_cost_usd":0.01,"num_turns":2,"structured_output":{"pr_title":"%s","pr_body":"Corpo","changes_made":true}}\n' "$TITLE"
"#;

    // Reporta jinja2 vulnerável enquanto o lockfile tiver a versão 2.4.1.
    const FAKE_OSV: &str = r#"LOCK=""
while [ $# -gt 0 ]; do [ "$1" = "-L" ] && LOCK="$2"; shift; done
if grep -q '2.4.1' "$LOCK"; then
  printf '{"results":[{"source":{"path":"%s"},"packages":[{"package":{"name":"jinja2","version":"2.4.1","ecosystem":"PyPI"},"vulnerabilities":[{"id":"GHSA-462w-v97r-4m45","summary":"sandbox escape","affected":[{"package":{"name":"jinja2"},"ranges":[{"events":[{"introduced":"0"},{"fixed":"2.10.1"}]}]}]}],"groups":[{"ids":["GHSA-462w-v97r-4m45"],"max_severity":"8.6"}]}]}]}\n' "$LOCK"
else
  echo '{"results":[]}'
fi
"#;

    /// Remote "bare", clone do usuário e os executáveis falsos.
    async fn setup(root: &Path) -> (Db, Repo, Settings, PathBuf) {
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        script(&bin.join("claude"), FAKE_CLAUDE);
        script(&bin.join("osv-scanner"), FAKE_OSV);

        sh(root, "git init -q --bare -b main remote.git");
        sh(root, "git clone -q remote.git work 2>/dev/null");
        let work = root.join("work");
        sh(&work, "git config user.email t@example.com && git config user.name Teste");
        sh(&work, "printf 'jinja2 2.4.1\\n' > poetry.lock && echo '# demo' > README.md && git add -A && git commit -qm init && git push -q origin main");
        sh(&work, "git remote set-head origin main");

        let db = Db::open_in_memory().unwrap();
        let info = git::inspect(&work).await.unwrap();
        assert_eq!(info.default_branch.as_deref(), Some("main"));
        let repo = db
            .insert_repo(
                "work",
                &info.toplevel.to_string_lossy(),
                info.remote_url.as_deref(),
                info.provider,
                None,
                Some("test -f README.md"),
            )
            .unwrap();
        let settings = Settings { claude_binary: Some(bin.join("claude").to_string_lossy().into_owned()), ..Default::default() };
        (db, repo, settings, work)
    }

    #[tokio::test]
    async fn end_to_end_request_and_vuln_scan() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let (db, repo, settings, work) = setup(root).await;
        // Só este teste procura o osv-scanner no PATH.
        std::env::set_var("PATH", format!("{}:{}", root.join("bin").display(), std::env::var("PATH").unwrap_or_default()));
        let wt_dir = root.join("worktrees");

        for (kind, expected_file) in [(JobKind::VulnScan, "poetry.lock"), (JobKind::Feature, "hello.txt")] {
            let job = db
                .insert_job(&NewJob { repo_id: repo.id, kind, trigger: Trigger::Manual, title: "Diga olá".into(), description: None, issue_url: None, plan_first: false })
                .unwrap();
            let ctx = JobCtx { job_id: job.id, db: db.clone(), events: Events::default(), cancel: CancellationToken::new() };
            let outcome = run_job(&ctx, &settings, &repo, &job, &wt_dir).await;
            let logs: Vec<String> = db.logs(job.id, 0, 1000).unwrap().into_iter().map(|l| l.text).collect();
            let outcome = outcome.unwrap_or_else(|e| panic!("{e:#}\n{}", logs.join("\n")));
            assert!(matches!(outcome, Outcome::Pushed { .. }), "{outcome:?}\n{}", logs.join("\n"));

            let job = db.get_job(job.id).unwrap();
            let branch = job.branch.clone().unwrap();
            assert!(branch.starts_with("ai-maintainer/"));
            assert_eq!(job.session_id.as_deref(), Some("sess-1"));
            // A branch chegou ao remote com o arquivo alterado; a main não mudou.
            let files = sh(root, &format!("git --git-dir remote.git show --name-only --format= {branch}"));
            assert!(files.contains(expected_file), "{files}");
            assert_eq!(sh(root, "git --git-dir remote.git rev-list --count main"), "1");
            assert!(!wt_dir.join(repo.id.to_string()).join(job.id.to_string()).exists(), "worktree removido");
            if kind == JobKind::VulnScan {
                assert!(job.findings_before.is_some() && job.findings_after.is_some());
                let msg = sh(root, &format!("git --git-dir remote.git log -1 --format=%s {branch}"));
                assert_eq!(msg, "fix(deps): atualiza jinja2");
            }
        }
        // O checkout do usuário continua intacto na main.
        assert_eq!(sh(&work, "git rev-parse --abbrev-ref HEAD"), "main");
        assert_eq!(sh(&work, "git status --porcelain"), "");
        assert_eq!(sh(&work, "cat poetry.lock"), "jinja2 2.4.1");
    }

    async fn go(db: &Db, settings: &Settings, repo: &Repo, id: i64, wt_dir: &Path) -> Result<Outcome> {
        let ctx = JobCtx { job_id: id, db: db.clone(), events: Events::default(), cancel: CancellationToken::new() };
        run_job(&ctx, settings, repo, &db.get_job(id).unwrap(), wt_dir).await
    }

    /// Plano → aprovação → pergunta → resposta → código → ajuste na mesma branch.
    #[tokio::test]
    async fn conversation_keeps_branch_and_work() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let (db, repo, settings, _) = setup(root).await;
        let wt_dir = root.join("worktrees");
        let job = db
            .insert_job(&NewJob {
                repo_id: repo.id,
                kind: JobKind::Feature,
                trigger: Trigger::Request,
                title: "Conversa".into(),
                description: None,
                issue_url: None,
                plan_first: true,
            })
            .unwrap();
        let say = |t: &str| db.add_message(job.id, "user", "text", t, &[], None).unwrap();
        let last = || db.messages(job.id).unwrap().pop().unwrap();

        say("Conversa");
        assert!(matches!(go(&db, &settings, &repo, job.id, &wt_dir).await.unwrap(), Outcome::Waiting { .. }));
        assert_eq!(last().kind, "plan");
        assert!(db.pending_messages(job.id).unwrap().is_empty());

        db.set_plan_first(job.id, false).unwrap();
        say("PERGUNTE");
        assert!(matches!(go(&db, &settings, &repo, job.id, &wt_dir).await.unwrap(), Outcome::Waiting { .. }));
        let q = last();
        assert_eq!(q.kind, "question");
        assert_eq!(q.meta.unwrap()["questions"][0]["options"][0], "azul");

        say("azul");
        let branch = db.get_job(job.id).unwrap().branch.unwrap();
        assert!(matches!(go(&db, &settings, &repo, job.id, &wt_dir).await.unwrap(), Outcome::Pushed { .. }));
        assert!(db.patch(job.id).unwrap().unwrap().contains("+hello"));

        // A sessão antiga sumiu: recomeça com a conversa inteira, na mesma branch.
        db.update_job(job.id, |j| j.session_id = Some("sumiu".into())).unwrap();
        say("AJUSTE");
        go(&db, &settings, &repo, job.id, &wt_dir).await.unwrap();
        let after = db.get_job(job.id).unwrap();
        assert_eq!(after.branch.as_deref(), Some(branch.as_str()));
        assert_eq!(after.session_id.as_deref(), Some("sess-1"));
        assert_eq!(sh(root, &format!("git --git-dir remote.git rev-list --count main..{branch}")), "2");
        let patch = db.patch(job.id).unwrap().unwrap();
        assert!(patch.contains("hello.txt") && patch.contains("ajuste.txt"), "{patch}");
        assert_eq!(sh(root, "git --git-dir remote.git rev-list --count main"), "1");
    }

    /// A branch padrão mudou o mesmo trecho: o app traz, o Claude resolve e o
    /// commit junta as duas histórias. Depois, um comentário de revisão.
    #[tokio::test]
    async fn conflicts_and_review_comments() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let (db, repo, mut settings, work) = setup(root).await;
        settings.max_fix_attempts = 1;
        let wt_dir = root.join("worktrees");
        let job = db
            .insert_job(&NewJob { repo_id: repo.id, kind: JobKind::Feature, trigger: Trigger::Request, title: "Olá".into(), description: None, issue_url: None, plan_first: false })
            .unwrap();
        db.add_message(job.id, "user", "text", "Olá", &[], None).unwrap();
        go(&db, &settings, &repo, job.id, &wt_dir).await.unwrap();
        let branch = db.get_job(job.id).unwrap().branch.unwrap();
        sh(&work, &format!("git fetch -q && git switch -q {branch} && printf 'jinja2 3\\n' > poetry.lock && git commit -qam pedido && git push -q origin {branch}"));
        sh(&work, "git switch -q main && printf 'jinja2 2.4.1 novo\\n' > poetry.lock && echo x > outro.txt && git add -A && git commit -qm main && git push -q origin main");
        sh(&work, &format!("git branch -qD {branch}"));

        db.add_message(job.id, "user", "conflict", "NAO RESOLVA", &[], None).unwrap();
        let e = go(&db, &settings, &repo, job.id, &wt_dir).await;
        // Na segunda rodada o texto do pedido não vai mais junto, então o Claude falso resolve.
        e.unwrap();
        let git = |a: &str| sh(root, &format!("git --git-dir remote.git {a}"));
        assert_eq!(git(&format!("show {branch}:poetry.lock")), "jinja2 2.4.1 e 3");
        assert_eq!(git(&format!("show {branch}:outro.txt")), "x");
        assert_eq!(git(&format!("merge-base main {branch}")), git("rev-parse main"), "o conflito acabou de verdade");
        let patch = db.patch(job.id).unwrap().unwrap();
        assert!(patch.contains("hello.txt") && !patch.contains("outro.txt"), "{patch}");
        assert_eq!(db.get_job(job.id).unwrap().preview_path.as_deref(), Some("/agenda"));

        db.add_message(job.id, "user", "review", "ana em a.ts:1:\nfaltou", &[], None).unwrap();
        go(&db, &settings, &repo, job.id, &wt_dir).await.unwrap();
        assert!(git(&format!("show {branch}:revisado.txt")).contains("revisado"));
        assert_eq!(db.get_job(job.id).unwrap().preview_path.as_deref(), Some("/agenda"), "endereço de fora do projeto é recusado");
        assert_eq!(git("rev-list --count main"), "2");
    }

    /// Com o Claude Code de verdade: `cargo test real_claude -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "usa a sua assinatura do Claude"]
    async fn real_claude() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let (db, repo, mut settings, _) = setup(root).await;
        settings.claude_binary = None;
        settings.claude_model = Some("haiku".into());
        let wt_dir = root.join("worktrees");
        let image = root.join("attachments/cor.png");
        std::fs::create_dir_all(image.parent().unwrap()).unwrap();
        std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/icons/32x32.png"), &image).unwrap();
        let job = db
            .insert_job(&NewJob {
                repo_id: repo.id,
                kind: JobKind::Feature,
                trigger: Trigger::Request,
                title: "Script de saudação".into(),
                description: None,
                issue_url: None,
                plan_first: true,
            })
            .unwrap();
        let show = |step: &str, out: Result<Outcome>| {
            println!("\n===== {step}: {out:?}");
            for m in db.messages(job.id).unwrap() {
                println!("[{}/{}] {} {:?}", m.role, m.kind, m.text, m.meta);
            }
            out.unwrap()
        };
        let say = |t: &str, a: &[String]| db.add_message(job.id, "user", "text", t, a, None).unwrap();

        say("Crie saudacao.sh que recebe um nome e imprime 'Olá, NOME'. Crie também um teste simples em teste.sh. Use uma lista de tarefas.", &[]);
        let out = go(&db, &settings, &repo, job.id, &wt_dir).await;
        assert!(matches!(show("plano", out), Outcome::Waiting { .. }));
        assert!(!wt_dir.join(format!("{}/{}/saudacao.sh", repo.id, job.id)).exists(), "o plano não pode escrever");

        db.set_plan_first(job.id, false).unwrap();
        say("Plano aprovado, pode fazer.", &[]);
        let out = go(&db, &settings, &repo, job.id, &wt_dir).await;
        assert!(matches!(show("código", out), Outcome::Pushed { .. }));

        say("Crie objeto.txt com uma palavra que diz qual objeto aparece na imagem.", &[image.to_string_lossy().into_owned()]);
        show("ajuste", go(&db, &settings, &repo, job.id, &wt_dir).await);
        println!("{}", db.patch(job.id).unwrap().unwrap());
        for l in db.logs(job.id, 0, 5000).unwrap() {
            if matches!(l.level.as_str(), "todo" | "tool" | "warn" | "error" | "stage") {
                println!("{:>6} {}", l.level, crate::events::truncate(&l.text, 220));
            }
        }
    }
}
