//! Abertura e acompanhamento de PRs/MRs. Usa os CLIs oficiais (`gh` e
//! `glab`), que reaproveitam o login que você já tem no terminal. O Bitbucket
//! não tem um, então usa a API (ver `bitbucket.rs`).

use std::path::Path;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use regex::Regex;

use crate::bitbucket;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PrState {
    Open,
    Merged,
    Closed,
}

/// O que falta para o app abrir e acompanhar PRs neste host.
pub async fn missing(provider: Provider) -> Option<String> {
    let cli = match provider {
        Provider::Github => "gh",
        Provider::Gitlab => "glab",
        Provider::Bitbucket => {
            return match bitbucket::token().await {
                Ok(Some(_)) => None,
                Ok(None) => Some("salve o token do Bitbucket nas configurações para abrir PRs automaticamente".into()),
                Err(e) => Some(format!("{e:#}")),
            }
        }
        Provider::Unknown => return Some("o host não é GitHub, GitLab nem Bitbucket Cloud, abra o PR manualmente".into()),
    };
    (!process::program_exists(cli)).then(|| format!("instale e autentique `{cli}` para abrir PRs automaticamente"))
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
        Provider::Bitbucket => {
            let remote = process::run_ok(None, CmdSpec::new("git", worktree).args(["remote", "get-url", "origin"]).timeout(timeout)).await?;
            let project = bitbucket::project_of(&remote.stdout).ok_or_else(|| anyhow!("endereço do repositório no Bitbucket inesperado"))?;
            bitbucket::client().await?.create(&project, &req).await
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
        Provider::Bitbucket => {
            let (_, project, number) = parse_pr_url(url)?;
            bitbucket::client().await?.state(&project, number).await
        }
        Provider::Unknown => bail!("host não suportado"),
    }
}

/// O PR saiu de rascunho: os testes agora passam.
pub async fn mark_ready(ctx: &JobCtx, provider: Provider, worktree: &Path, url: &str) -> Result<()> {
    let spec = match provider {
        Provider::Github => CmdSpec::new("gh", worktree).args(["pr", "ready", url]),
        Provider::Gitlab => CmdSpec::new("glab", worktree).args(["mr", "update", url.rsplit('/').next().unwrap_or_default(), "--ready"]),
        Provider::Bitbucket => {
            let (_, project, number) = parse_pr_url(url)?;
            return bitbucket::client().await?.mark_ready(&project, number).await;
        }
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
        Provider::Bitbucket => bail!("o Bitbucket não tem mais issues"),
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

/// Tudo que a tela de revisão precisa saber sobre o PR.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrInfo {
    pub state: PrState,
    pub draft: bool,
    /// Commit que está no servidor; a aprovação só vale para ele.
    pub head: String,
    pub base: String,
    /// `clean`, `conflict`, `blocked` (regra do repositório) ou `unknown`.
    pub merge: &'static str,
    pub checks: PrChecks,
    pub comments: Vec<PrComment>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrComment {
    pub id: String,
    pub author: String,
    pub body: String,
    /// Arquivo e linha, quando o comentário é sobre um trecho.
    pub place: Option<String>,
    pub url: String,
    pub created_at: String,
}

/// `https://host/dono/repo/pull/42` → host, `dono/repo` e 42.
fn parse_pr_url(url: &str) -> Result<(String, String, u64)> {
    let re = Regex::new(r"^https?://([^/]+)/(.+?)(?:/-)?/(?:pull|merge_requests|pull-requests)/(\d+)/?$")?;
    let c = re.captures(url).ok_or_else(|| anyhow!("endereço de PR inesperado: {url}"))?;
    Ok((c[1].to_string(), c[2].to_string(), c[3].parse()?))
}

async fn json(repo: &Path, program: &str, args: &[&str]) -> Result<serde_json::Value> {
    let out = process::run_ok(None, CmdSpec::new(program, repo).args(args.iter().copied()).timeout(Duration::from_secs(60))).await?;
    let text = out.stdout.trim();
    serde_json::from_str(if text.is_empty() { "null" } else { text }).with_context(|| format!("resposta inesperada de `{program}`"))
}

pub async fn pr_info(provider: Provider, repo: &Path, url: &str) -> Result<PrInfo> {
    let (host, project, number) = parse_pr_url(url)?;
    match provider {
        Provider::Github => {
            let fields = "state,isDraft,mergeable,mergeStateStatus,headRefOid,baseRefName,statusCheckRollup,comments,reviews";
            let inline = format!("repos/{project}/pulls/{number}/comments?per_page=100");
            let (pr_args, inline_args) = (["pr", "view", url, "--json", fields], ["api", "--hostname", &host, &inline]);
            let (pr, inline) = tokio::join!(json(repo, "gh", &pr_args), json(repo, "gh", &inline_args));
            github_info(&pr?, &inline.unwrap_or_else(no_comments))
        }
        Provider::Gitlab => {
            let mr = format!("projects/{}/merge_requests/{number}", project.replace('/', "%2F"));
            let notes = format!("{mr}/notes?sort=asc&order_by=created_at&per_page=100");
            let (mr_args, notes_args) = (["api", "--hostname", &host, &mr], ["api", "--hostname", &host, &notes]);
            let (mr, notes) = tokio::join!(json(repo, "glab", &mr_args), json(repo, "glab", &notes_args));
            gitlab_info(&mr?, &notes.unwrap_or_else(no_comments), url)
        }
        Provider::Bitbucket => bitbucket::client().await?.info(&project, number).await,
        Provider::Unknown => bail!("host não suportado"),
    }
}

/// Sem os comentários a revisão ainda é possível; o motivo fica no log do app.
fn no_comments(e: anyhow::Error) -> serde_json::Value {
    log::warn!("não foi possível ler os comentários do PR: {e:#}");
    serde_json::Value::Null
}

pub(crate) fn text(v: &serde_json::Value, pointer: &str) -> String {
    v.pointer(pointer).and_then(|x| x.as_str()).unwrap_or_default().to_string()
}

fn items(v: &serde_json::Value) -> &[serde_json::Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn github_info(pr: &serde_json::Value, inline: &serde_json::Value) -> Result<PrInfo> {
    let draft = pr["isDraft"].as_bool().unwrap_or_default();
    let merge = match (text(pr, "/mergeable").as_str(), text(pr, "/mergeStateStatus").as_str()) {
        ("CONFLICTING", _) | (_, "DIRTY") => "conflict",
        // Rascunho também aparece como bloqueado, mas tem aviso próprio.
        (_, "BLOCKED") if !draft => "blocked",
        ("MERGEABLE", _) => "clean",
        _ => "unknown",
    };
    let mut comments: Vec<PrComment> = Vec::new();
    for (list, date) in [(&pr["comments"], "/createdAt"), (&pr["reviews"], "/submittedAt")] {
        comments.extend(items(list).iter().map(|c| PrComment {
            id: text(c, "/id"),
            author: text(c, "/author/login"),
            body: text(c, "/body"),
            place: None,
            url: text(c, "/url"),
            created_at: text(c, date),
        }));
    }
    comments.extend(items(inline).iter().map(|c| PrComment {
        id: c["id"].as_i64().map(|i| i.to_string()).unwrap_or_default(),
        author: text(c, "/user/login"),
        body: text(c, "/body"),
        place: place(&text(c, "/path"), c["line"].as_i64().or_else(|| c["original_line"].as_i64())),
        url: text(c, "/html_url"),
        created_at: text(c, "/created_at"),
    }));
    Ok(PrInfo {
        state: parse_state(&text(pr, "/state"))?,
        draft,
        head: text(pr, "/headRefOid"),
        base: text(pr, "/baseRefName"),
        merge,
        checks: parse_checks(pr),
        comments: tidy(comments),
    })
}

fn gitlab_info(mr: &serde_json::Value, notes: &serde_json::Value, url: &str) -> Result<PrInfo> {
    let status = text(mr, "/detailed_merge_status");
    let merge = match status.as_str() {
        _ if mr["has_conflicts"].as_bool().unwrap_or_default() => "conflict",
        "mergeable" => "clean",
        "not_approved" | "requested_changes" | "blocked_status" | "discussions_not_resolved" | "ci_must_pass" | "policies_denied" => "blocked",
        _ if text(mr, "/merge_status") == "can_be_merged" => "clean",
        _ => "unknown",
    };
    let comments = items(notes)
        .iter()
        .filter(|n| !n["system"].as_bool().unwrap_or_default() && !n["resolved"].as_bool().unwrap_or_default())
        .map(|n| {
            let id = n["id"].as_i64().map(|i| i.to_string()).unwrap_or_default();
            PrComment {
                author: text(n, "/author/username"),
                body: text(n, "/body"),
                place: place(&text(n, "/position/new_path"), n.pointer("/position/new_line").and_then(|l| l.as_i64())),
                url: format!("{url}#note_{id}"),
                created_at: text(n, "/created_at"),
                id,
            }
        })
        .collect();
    Ok(PrInfo {
        state: parse_state(&text(mr, "/state"))?,
        draft: mr["draft"].as_bool().unwrap_or_default(),
        head: text(mr, "/sha"),
        base: text(mr, "/target_branch"),
        merge,
        checks: parse_checks(mr),
        comments: tidy(comments),
    })
}

pub(crate) fn place(path: &str, line: Option<i64>) -> Option<String> {
    (!path.is_empty()).then(|| line.map_or(path.to_string(), |l| format!("{path}:{l}")))
}

/// Tira os vazios (aprovações sem texto) e põe em ordem de chegada.
pub(crate) fn tidy(mut list: Vec<PrComment>) -> Vec<PrComment> {
    list.retain(|c| !c.body.trim().is_empty() && !c.id.is_empty());
    list.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    list
}

/// Junta o PR na branch dele. Só vale para o commit que a pessoa viu (`head`)
/// e respeita as regras do repositório: nunca usa poderes de administrador.
pub async fn merge_pr(provider: Provider, repo: &Path, url: &str, head: &str) -> Result<PrState> {
    if head.len() < 7 || !head.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("commit inválido");
    }
    let (host, project, number) = parse_pr_url(url)?;
    let minutes = |n: u64| Duration::from_secs(n * 60);
    match provider {
        Provider::Github => {
            let allowed = json(
                repo,
                "gh",
                &["repo", "view", &format!("{host}/{project}"), "--json", "squashMergeAllowed,mergeCommitAllowed,rebaseMergeAllowed"],
            )
            .await?;
            let spec = CmdSpec::new("gh", repo).args(["pr", "merge", url, merge_method(&allowed), "--match-head-commit", head]);
            process::run_ok(None, spec.timeout(minutes(3))).await.context("o GitHub não aceitou juntar o PR")?;
        }
        Provider::Gitlab => {
            let path = format!("projects/{}/merge_requests/{number}/merge", project.replace('/', "%2F"));
            let spec = CmdSpec::new("glab", repo).args(["api", "--hostname", &host, "--method", "PUT", &path, "-f", &format!("sha={head}")]);
            process::run_ok(None, spec.timeout(minutes(3))).await.context("o GitLab não aceitou juntar o MR")?;
        }
        Provider::Bitbucket => bitbucket::client().await?.merge(&project, number, head).await.context("o Bitbucket não aceitou juntar o PR")?,
        Provider::Unknown => bail!("host não suportado"),
    }
    pr_state(provider, repo, url).await
}

fn merge_method(allowed: &serde_json::Value) -> &'static str {
    let yes = |k: &str| allowed[k].as_bool().unwrap_or_default();
    if yes("squashMergeAllowed") {
        "--squash"
    } else if yes("mergeCommitAllowed") || !yes("rebaseMergeAllowed") {
        "--merge"
    } else {
        "--rebase"
    }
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
    fn review_info_from_both_hosts() {
        assert_eq!(parse_pr_url("https://github.com/o/r/pull/42").unwrap(), ("github.com".into(), "o/r".into(), 42));
        assert_eq!(parse_pr_url("https://git.x.com/a/b/c/-/merge_requests/7").unwrap(), ("git.x.com".into(), "a/b/c".into(), 7));
        assert_eq!(parse_pr_url("https://bitbucket.org/w/r/pull-requests/9").unwrap(), ("bitbucket.org".into(), "w/r".into(), 9));
        assert!(parse_pr_url("https://github.com/o/r").is_err());

        let pr = serde_json::json!({"state":"OPEN","isDraft":false,"mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","headRefOid":"abc1234","baseRefName":"main",
            "comments":[{"id":"IC_1","author":{"login":"ana"},"body":"faltou o acento","createdAt":"2026-01-03T00:00:00Z","url":"u"}],
            "reviews":[{"id":"R_1","author":{"login":"ana"},"body":"","submittedAt":"2026-01-01T00:00:00Z"}]});
        let inline = serde_json::json!([{"id":9,"user":{"login":"bia"},"body":"e se for nulo?","path":"src/a.ts","line":null,"original_line":12,"html_url":"h","created_at":"2026-01-02T00:00:00Z"}]);
        let i = github_info(&pr, &inline).unwrap();
        assert_eq!((i.state, i.merge, i.head.as_str(), i.base.as_str()), (PrState::Open, "clean", "abc1234", "main"));
        assert_eq!(i.comments.iter().map(|c| c.author.as_str()).collect::<Vec<_>>(), ["bia", "ana"]);
        assert_eq!(i.comments[0].place.as_deref(), Some("src/a.ts:12"));
        let state = |m: &str, s: &str| github_info(&serde_json::json!({"state":"OPEN","mergeable":m,"mergeStateStatus":s}), &serde_json::Value::Null).unwrap().merge;
        assert_eq!([state("CONFLICTING", "DIRTY"), state("MERGEABLE", "BLOCKED"), state("UNKNOWN", "UNKNOWN")], ["conflict", "blocked", "unknown"]);

        let mr = serde_json::json!({"state":"opened","draft":true,"sha":"def5678","target_branch":"main","has_conflicts":false,"detailed_merge_status":"mergeable"});
        let notes = serde_json::json!([{"id":1,"system":true,"body":"mudou o título"},{"id":2,"body":"ok?","author":{"username":"ana"},"created_at":"2026-01-01T00:00:00Z","position":{"new_path":"a.rs","new_line":3}}]);
        let i = gitlab_info(&mr, &notes, "https://gitlab.com/o/r/-/merge_requests/7").unwrap();
        assert_eq!((i.draft, i.merge, i.comments.len()), (true, "clean", 1));
        assert_eq!(i.comments[0].place.as_deref(), Some("a.rs:3"));
    }

    /// Só leitura, num PR público: `cargo test real_github -- --ignored`.
    #[tokio::test]
    #[ignore = "consulta o GitHub com o seu login"]
    async fn real_github() {
        let i = pr_info(Provider::Github, Path::new("."), "https://github.com/cli/cli/pull/9000").await.unwrap();
        assert_ne!(i.state, PrState::Open);
        assert_eq!((i.base.as_str(), i.head.len()), ("trunk", 40));
        assert!(i.comments.iter().any(|c| c.place.is_some()) && i.comments.iter().any(|c| c.place.is_none()));
    }

    #[test]
    fn merge_follows_repository_rules() {
        let m = |s: bool, c: bool, r: bool| merge_method(&serde_json::json!({"squashMergeAllowed":s,"mergeCommitAllowed":c,"rebaseMergeAllowed":r}));
        assert_eq!([m(true, true, true), m(false, true, true), m(false, false, true)], ["--squash", "--merge", "--rebase"]);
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
