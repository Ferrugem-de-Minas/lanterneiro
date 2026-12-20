//! Abertura e acompanhamento de PRs/MRs. Usa os CLIs oficiais (`gh` e
//! `glab`), que reaproveitam o login que você já tem no terminal.

use std::path::Path;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use regex::Regex;

use crate::events::JobCtx;
use crate::models::Provider;
use crate::process::{self, CmdSpec};

pub struct PrRequest<'a> {
    pub base: &'a str,
    pub head: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub draft: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrState {
    Open,
    Merged,
    Closed,
}

pub fn cli_for(provider: Provider) -> Option<&'static str> {
    match provider {
        Provider::Github => Some("gh"),
        Provider::Gitlab => Some("glab"),
        Provider::Unknown => None,
    }
}

pub async fn create_pr(ctx: &JobCtx, provider: Provider, worktree: &Path, req: PrRequest<'_>) -> Result<String> {
    let timeout = Duration::from_secs(120);
    match provider {
        Provider::Github => {
            let body_file = std::env::temp_dir().join(format!("lanterneiro-pr-{}.md", ctx.job_id));
            std::fs::write(&body_file, req.body)?;
            let mut spec = CmdSpec::new("gh", worktree)
                .args(["pr", "create", "--base", req.base, "--head", req.head, "--title", req.title])
                .args(["--body-file".to_string(), body_file.to_string_lossy().into_owned()])
                .timeout(timeout);
            if req.draft {
                spec = spec.arg("--draft");
            }
            let res = process::run_ok(Some(ctx), spec).await;
            let _ = std::fs::remove_file(&body_file);
            let out = res.context("gh pr create (rode `gh auth login` se necessário)")?;
            find_url(&out.combined(), r"https://\S+/pull/\d+").ok_or_else(|| anyhow!("URL do PR não encontrada na saída do gh"))
        }
        Provider::Gitlab => {
            let mut spec = CmdSpec::new("glab", worktree)
                .args(["mr", "create", "--source-branch", req.head, "--target-branch", req.base])
                .args(["--title", req.title, "--description", req.body, "--yes", "--remove-source-branch"])
                .timeout(timeout);
            if req.draft {
                spec = spec.arg("--draft");
            }
            let out = process::run_ok(Some(ctx), spec)
                .await
                .context("glab mr create (rode `glab auth login` se necessário)")?;
            find_url(&out.combined(), r"https://\S+/-/merge_requests/\d+")
                .ok_or_else(|| anyhow!("URL do MR não encontrada na saída do glab"))
        }
        Provider::Unknown => bail!("host git não suportado para abrir PR automaticamente"),
    }
}

pub async fn pr_state(provider: Provider, repo: &Path, url: &str) -> Result<PrState> {
    let timeout = Duration::from_secs(60);
    match provider {
        Provider::Github => {
            let out = process::run_ok(
                None,
                CmdSpec::new("gh", repo).args(["pr", "view", url, "--json", "state", "-q", ".state"]).timeout(timeout),
            )
            .await?;
            parse_state(&out.stdout)
        }
        Provider::Gitlab => {
            let iid = url.rsplit('/').next().unwrap_or_default();
            let out = process::run_ok(
                None,
                CmdSpec::new("glab", repo).args(["mr", "view", iid, "--output", "json"]).timeout(timeout),
            )
            .await?;
            let v: serde_json::Value = serde_json::from_str(&out.stdout)?;
            parse_state(v.get("state").and_then(|s| s.as_str()).unwrap_or_default())
        }
        Provider::Unknown => bail!("host não suportado"),
    }
}

/// O PR saiu de rascunho: os testes agora passam.
pub async fn mark_ready(ctx: &JobCtx, provider: Provider, worktree: &Path, url: &str) -> Result<()> {
    let spec = match provider {
        Provider::Github => CmdSpec::new("gh", worktree).args(["pr", "ready", url]),
        Provider::Gitlab => CmdSpec::new("glab", worktree).args(["mr", "update", url.rsplit('/').next().unwrap_or_default(), "--ready"]),
        Provider::Unknown => bail!("host não suportado"),
    };
    process::run_ok(Some(ctx), spec.timeout(Duration::from_secs(60))).await?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub number: i64,
    pub title: String,
    pub body: String,
    pub url: String,
    pub author: String,
    pub labels: Vec<String>,
    pub created_at: String,
}

/// Issues abertas do repositório, as mais novas primeiro.
pub async fn list_issues(provider: Provider, repo: &Path) -> Result<Vec<Issue>> {
    let spec = match provider {
        Provider::Github => CmdSpec::new("gh", repo)
            .args(["issue", "list", "--state", "open", "--limit", "50", "--json", "number,title,body,url,author,labels,createdAt"]),
        Provider::Gitlab => CmdSpec::new("glab", repo).args(["issue", "list", "--per-page", "50", "--output", "json"]),
        Provider::Unknown => bail!("só dá para buscar issues do GitHub e do GitLab"),
    };
    let out = process::run_ok(None, spec.timeout(Duration::from_secs(60))).await?;
    parse_issues(&out.stdout)
}

fn parse_issues(json: &str) -> Result<Vec<Issue>> {
    if json.trim().is_empty() {
        return Ok(Vec::new());
    }
    let list: Vec<serde_json::Value> = serde_json::from_str(json.trim()).context("lista de issues em formato inesperado")?;
    let text = |v: &serde_json::Value, keys: &[&str]| {
        keys.iter().find_map(|k| v.pointer(k).and_then(|x| x.as_str())).unwrap_or_default().to_string()
    };
    Ok(list
        .iter()
        .filter_map(|v| {
            Some(Issue {
                number: v.get("number").or_else(|| v.get("iid"))?.as_i64()?,
                title: text(v, &["/title"]),
                body: text(v, &["/body", "/description"]),
                url: text(v, &["/url", "/web_url"]),
                author: text(v, &["/author/login", "/author/username"]),
                labels: v
                    .get("labels")
                    .and_then(|l| l.as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|l| l.as_str().or_else(|| l.get("name")?.as_str()).map(String::from))
                    .collect(),
                created_at: text(v, &["/createdAt", "/created_at"]),
            })
        })
        .collect())
}

/// Verificações automáticas (CI) que rodam no host sobre o PR.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrChecks {
    pub passed: usize,
    pub running: usize,
    pub failed: Vec<String>,
}

pub async fn pr_checks(provider: Provider, repo: &Path, url: &str) -> Result<PrChecks> {
    let spec = match provider {
        Provider::Github => CmdSpec::new("gh", repo).args(["pr", "view", url, "--json", "statusCheckRollup"]),
        Provider::Gitlab => CmdSpec::new("glab", repo).args(["mr", "view", url.rsplit('/').next().unwrap_or_default(), "--output", "json"]),
        Provider::Unknown => bail!("host não suportado"),
    };
    let out = process::run_ok(None, spec.timeout(Duration::from_secs(60))).await?;
    Ok(parse_checks(&serde_json::from_str(&out.stdout)?))
}

fn parse_checks(v: &serde_json::Value) -> PrChecks {
    let mut c = PrChecks::default();
    let mut add = |state: &str, name: &str| match state.to_lowercase().as_str() {
        "success" | "neutral" | "skipped" => c.passed += 1,
        "failure" | "failed" | "error" | "timed_out" | "startup_failure" | "action_required" | "cancelled" | "canceled" => c.failed.push(name.into()),
        _ => c.running += 1,
    };
    let s = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or_default().to_string();
    if let Some(list) = v.get("statusCheckRollup").and_then(|x| x.as_array()) {
        for x in list {
            // CheckRun traz `conclusion` (vazia enquanto roda); StatusContext traz `state`.
            let (state, name) = if x.get("context").is_some() { (s(x, "state"), s(x, "context")) } else { (s(x, "conclusion"), s(x, "name")) };
            add(&state, &name);
        }
    } else if let Some(p) = v.get("head_pipeline").filter(|p| !p.is_null()) {
        add(&s(p, "status"), "pipeline");
    }
    c
}

fn parse_state(s: &str) -> Result<PrState> {
    match s.trim().to_lowercase().as_str() {
        "open" | "opened" | "draft" => Ok(PrState::Open),
        "merged" => Ok(PrState::Merged),
        "closed" | "locked" => Ok(PrState::Closed),
        other => bail!("estado de PR desconhecido: {other}"),
    }
}

fn find_url(text: &str, pattern: &str) -> Option<String> {
    let re = Regex::new(pattern).ok()?;
    re.find_iter(text).last().map(|m| m.as_str().trim_end_matches(['.', ',', ')']).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issues_from_both_hosts() {
        let gh = r#"[{"number":7,"title":"Quebra","body":"ao salvar","url":"https://github.com/o/r/issues/7","author":{"login":"ana"},"labels":[{"name":"bug"}],"createdAt":"2026-01-01T00:00:00Z"}]"#;
        let gl = r#"[{"iid":7,"title":"Quebra","description":"ao salvar","web_url":"https://gitlab.com/o/r/-/issues/7","author":{"username":"ana"},"labels":["bug"],"created_at":"2026-01-01T00:00:00Z"}]"#;
        let (a, b) = (parse_issues(gh).unwrap().remove(0), parse_issues(gl).unwrap().remove(0));
        assert_eq!((a.number, &a.body, &a.author, &a.labels), (b.number, &b.body, &b.author, &b.labels));
        assert!(a.url.ends_with("/7") && b.url.ends_with("/7"));
        assert!(parse_issues("").unwrap().is_empty());
    }

    #[test]
    fn checks_from_both_hosts() {
        let gh = serde_json::json!({"statusCheckRollup":[
            {"name":"test","status":"COMPLETED","conclusion":"FAILURE"},
            {"name":"lint","status":"COMPLETED","conclusion":"SUCCESS"},
            {"name":"build","status":"IN_PROGRESS","conclusion":""},
            {"context":"deploy","state":"PENDING"}]});
        assert_eq!(parse_checks(&gh), PrChecks { passed: 1, running: 2, failed: vec!["test".into()] });
        let gl = serde_json::json!({"head_pipeline":{"status":"success"}});
        assert_eq!(parse_checks(&gl).passed, 1);
        assert_eq!(parse_checks(&serde_json::json!({"head_pipeline":null})), PrChecks::default());
    }

    #[test]
    fn urls_and_states() {
        let gh = "Creating pull request for x into main\n\nhttps://github.com/o/r/pull/42\n";
        assert_eq!(find_url(gh, r"https://\S+/pull/\d+").as_deref(), Some("https://github.com/o/r/pull/42"));
        let gl = "!7 fix(deps): x (ai-maintainer/a)\n https://gitlab.com/o/r/-/merge_requests/7\n";
        assert_eq!(
            find_url(gl, r"https://\S+/-/merge_requests/\d+").as_deref(),
            Some("https://gitlab.com/o/r/-/merge_requests/7")
        );
        assert_eq!(parse_state("MERGED\n").unwrap(), PrState::Merged);
        assert_eq!(parse_state("opened").unwrap(), PrState::Open);
    }
}
