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
            let body_file = std::env::temp_dir().join(format!("repo-maintainer-pr-{}.md", ctx.job_id));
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
