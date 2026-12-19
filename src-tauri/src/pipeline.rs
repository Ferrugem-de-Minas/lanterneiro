//! Ciclo de vida de um job:
//!
//! preparar worktree → (auditar) → Claude corrige → verificar (testes +
//! nova auditoria) → nova rodada se necessário → commit → push → PR.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use chrono::Utc;

use crate::audit::{self, AuditDiff};
use crate::claude::{self, ClaudeRequest};
use crate::events::JobCtx;
use crate::git;
use crate::models::{Job, JobKind, Provider, Repo};
use crate::process::program_exists;
use crate::prompts::{self, ClaudeReport, PrContext};
use crate::providers::{self, PrRequest};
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

    let branch = branch_name(settings, job);
    git::assert_safe_branch(&branch, &base, &settings.branch_prefix)?;
    let wt = worktrees_dir.join(repo.id.to_string()).join(job.id.to_string());
    ctx.update(|j| {
        j.branch = Some(branch.clone());
        j.worktree_path = Some(wt.to_string_lossy().into_owned());
    })?;

    ctx.stage("preparando worktree");
    git::prepare_worktree(ctx, &repo_path, &wt, &branch, &base).await?;

    let work = Work { ctx, settings, repo, job, wt: wt.clone(), base, branch: branch.clone(), provider: info.provider };
    let res = match job.kind {
        JobKind::VulnScan => vuln_flow(&work).await,
        JobKind::Feature | JobKind::Bugfix => request_flow(&work).await,
    };

    let cancelled = ctx.cancel.is_cancelled();
    if res.is_ok() || cancelled {
        git::remove_worktree(Some(ctx), &repo_path, &wt, Some(&branch)).await;
    } else {
        ctx.warn(format!("Worktree mantido para inspeção em {}", wt.display()));
    }
    res
}

async fn claude_round(w: &Work<'_>, prompt: String) -> Result<ClaudeReport> {
    let resume = w.ctx.db.get_job(w.job.id)?.session_id;
    let res = claude::run(
        w.ctx,
        w.settings,
        ClaudeRequest {
            prompt,
            cwd: w.wt.clone(),
            resume_session: resume,
            json_schema: Some(claude::result_schema()),
            system_append: prompts::system_append(w.settings),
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
    let ch = git::changes(w.ctx, &w.wt, &w.base).await?;
    if ch.files.len() > w.settings.max_changed_files {
        bail!(
            "{} arquivos alterados excede o limite de {} (falta .gitignore para pastas geradas?)",
            ch.files.len(),
            w.settings.max_changed_files
        );
    }
    if !ch.is_empty() {
        w.ctx.info(format!("{} arquivo(s) alterado(s).", ch.files.len()));
    }
    Ok(!ch.is_empty())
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
    let mut report = claude_round(w, prompts::vuln_fix(w.repo, &before, &w.base)).await?;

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
        report = claude_round(w, prompts::vuln_feedback(&test, &diff)).await?;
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

async fn request_flow(w: &Work<'_>) -> Result<Outcome> {
    let ctx = w.ctx;
    ctx.stage(if w.job.kind == JobKind::Bugfix { "corrigindo bug com Claude" } else { "implementando com Claude" });
    let mut report = claude_round(w, prompts::request(w.repo, w.job, &w.base)).await?;

    let mut attempt = 1;
    let test = loop {
        ctx.check_cancel()?;
        if !ensure_changes(w).await? {
            let summary = if report.pr_body.trim().is_empty() {
                "O Claude não fez alterações.".to_string()
            } else {
                format!("O Claude não fez alterações: {}", crate::events::truncate(report.pr_body.trim(), 600))
            };
            return Ok(Outcome::NoChanges { summary });
        }
        ctx.stage("verificando");
        let test = verify::run_tests(ctx, &w.wt, w.repo.test_command.as_deref(), timeout(w.settings)).await?;
        ctx.info(test.label_pt());
        if !test.failed() || attempt > w.settings.max_fix_attempts {
            break test;
        }
        attempt += 1;
        ctx.stage(&format!("nova rodada de correção ({attempt})"));
        report = claude_round(w, prompts::request_feedback(&test)).await?;
    };

    if report.pr_title.trim().is_empty() {
        let prefix = if w.job.kind == JobKind::Bugfix { "fix" } else { "feat" };
        report.pr_title = format!("{prefix}: {}", w.job.title);
    }
    let summary = test.label_pt().to_string();
    finalize(w, &report, &test, None, attempt, summary).await
}

/// Commit, push e PR. Nunca faz merge e nunca escreve na branch padrão.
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
    let message = format!("{title}\n\nGerado automaticamente pelo Repo Maintainer com Claude Code.\nJob #{}", w.job.id);
    git::commit_all(ctx, &w.wt, &message).await?;

    ctx.stage("push");
    git::push_branch(ctx, &w.wt, &w.branch, &w.base, &w.settings.branch_prefix).await?;

    let stat = git::diff_stat(&w.wt, &w.base).await;
    let body = prompts::pr_body(&PrContext {
        kind: w.job.kind,
        report,
        test,
        test_command: w.repo.test_command.as_deref(),
        diff,
        diff_stat: &stat,
        attempts,
    });

    let Some(cli) = providers::cli_for(w.provider) else {
        return Ok(Outcome::Pushed {
            summary: format!("{summary} Branch `{}` enviada; o host não é GitHub/GitLab, abra o PR manualmente.", w.branch),
        });
    };
    if !program_exists(cli) {
        return Ok(Outcome::Pushed {
            summary: format!("{summary} Branch `{}` enviada; instale e autentique `{cli}` para abrir PRs automaticamente.", w.branch),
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

    #[tokio::test]
    async fn end_to_end_request_and_vuln_scan() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        script(&bin.join("claude"), FAKE_CLAUDE);
        script(&bin.join("osv-scanner"), FAKE_OSV);
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
        std::env::set_var("PATH", path);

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
        let wt_dir = root.join("worktrees");

        for (kind, expected_file) in [(JobKind::VulnScan, "poetry.lock"), (JobKind::Feature, "hello.txt")] {
            let job = db
                .insert_job(&NewJob { repo_id: repo.id, kind, trigger: Trigger::Manual, title: "Diga olá".into(), description: None })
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
}
