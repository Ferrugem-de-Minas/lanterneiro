//! Operações git. O app nunca mexe no checkout de trabalho do usuário: cada
//! job roda num `git worktree` próprio criado a partir de `origin/<padrão>`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};

use crate::events::JobCtx;
use crate::models::Provider;
use crate::process::{self, CmdSpec};

/// Branches que o app jamais usa como destino de push.
const PROTECTED: &[&str] = &["main", "master", "develop", "development", "dev", "trunk", "production", "prod", "staging", "release"];

/// Pastas que nunca devem entrar num commit automático.
const EXCLUDED_PATHSPECS: &[&str] = &[
    ":(glob,exclude)**/node_modules/**",
    ":(glob,exclude)**/.venv/**",
    ":(glob,exclude)**/venv/**",
    ":(glob,exclude)**/__pycache__/**",
    ":(glob,exclude)**/.pytest_cache/**",
    ":(glob,exclude)**/target/debug/**",
    ":(glob,exclude)**/target/release/**",
    ":(glob,exclude)**/.DS_Store",
];

fn spec(cwd: &Path, args: &[&str]) -> CmdSpec {
    CmdSpec::new("git", cwd)
        .args(args.iter().copied())
        .timeout(Duration::from_secs(10 * 60))
        .quiet()
}

/// Roda git e devolve o stdout sem espaços nas pontas.
pub async fn git(ctx: Option<&JobCtx>, cwd: &Path, args: &[&str]) -> Result<String> {
    let out = process::run_ok(ctx, spec(cwd, args)).await?;
    Ok(out.stdout.trim().to_string())
}

/// Como `git`, mas devolve `None` em vez de erro quando o comando falha.
async fn git_opt(cwd: &Path, args: &[&str]) -> Option<String> {
    let out = process::run(None, spec(cwd, args).silent()).await.ok()?;
    out.success().then(|| out.stdout.trim().to_string())
}

#[derive(Debug, Clone)]
pub struct RepoInfo {
    pub toplevel: PathBuf,
    pub name: String,
    pub remote_url: Option<String>,
    pub provider: Provider,
    pub default_branch: Option<String>,
}

/// Valida um diretório e coleta dados para o cadastro.
pub async fn inspect(path: &Path) -> Result<RepoInfo> {
    if !path.is_dir() {
        bail!("{} não é um diretório", path.display());
    }
    let top = git_opt(path, &["rev-parse", "--show-toplevel"])
        .await
        .with_context(|| format!("{} não é um repositório git", path.display()))?;
    let toplevel = PathBuf::from(&top);
    let remote_url = git_opt(&toplevel, &["remote", "get-url", "origin"]).await;
    let provider = remote_url.as_deref().map(detect_provider).unwrap_or(Provider::Unknown);
    let default_branch = if remote_url.is_some() { detect_default_branch(&toplevel).await } else { None };
    let name = toplevel
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| top.clone());
    Ok(RepoInfo { toplevel, name, remote_url, provider, default_branch })
}

pub fn detect_provider(url: &str) -> Provider {
    let host = remote_host(url).unwrap_or_default().to_lowercase();
    if host == "github.com" || host.ends_with(".github.com") || host.contains("github") {
        Provider::Github
    } else if host.contains("gitlab") {
        Provider::Gitlab
    } else if host == "bitbucket.org" || host.ends_with(".bitbucket.org") {
        // O Bitbucket Data Center, instalado na empresa, tem outra API.
        Provider::Bitbucket
    } else {
        Provider::Unknown
    }
}

/// Extrai o host de `https://host/…`, `ssh://git@host:22/…` ou `git@host:org/repo`.
pub fn remote_host(url: &str) -> Option<String> {
    let url = url.trim();
    if let Some(rest) = url.split_once("://").map(|(_, r)| r) {
        let authority = rest.split('/').next()?;
        let host = authority.rsplit('@').next()?;
        return Some(host.split(':').next()?.to_string());
    }
    // Sintaxe scp: [user@]host:path
    let (left, _) = url.split_once(':')?;
    Some(left.rsplit('@').next()?.to_string())
}

/// Dono do repositório (`org` em `git@host:org/grupo/repo.git`).
pub fn remote_owner(url: &str) -> Option<String> {
    let url = url.trim();
    let path = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/')?.1,
        None => url.split_once(':')?.1,
    };
    let (owner, rest) = path.trim_start_matches('/').split_once('/')?;
    (!owner.is_empty() && !rest.is_empty()).then(|| owner.to_string())
}

pub async fn detect_default_branch(repo: &Path) -> Option<String> {
    if let Some(s) = git_opt(repo, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]).await {
        if let Some(b) = s.strip_prefix("origin/") {
            return Some(b.to_string());
        }
    }
    let out = git_opt(repo, &["ls-remote", "--symref", "origin", "HEAD"]).await?;
    parse_ls_remote_symref(&out)
}

fn parse_ls_remote_symref(out: &str) -> Option<String> {
    out.lines()
        .find_map(|l| l.strip_prefix("ref: refs/heads/"))
        .and_then(|rest| rest.split_whitespace().next())
        .map(String::from)
}

/// Garante que só empurramos branches criadas pelo app.
pub fn assert_safe_branch(branch: &str, default_branch: &str, prefix: &str) -> Result<()> {
    let b = branch.trim();
    if b.is_empty() || b != branch {
        bail!("nome de branch inválido");
    }
    if b == default_branch {
        bail!("recusado: push para a branch padrão `{default_branch}`");
    }
    if PROTECTED.contains(&b) || b.starts_with("release/") {
        bail!("recusado: `{b}` é uma branch protegida");
    }
    if !b.starts_with(prefix) {
        bail!("recusado: `{b}` não usa o prefixo do app `{prefix}`");
    }
    if b.contains("..") || b.contains(' ') || b.starts_with('-') || b.ends_with(".lock") {
        bail!("nome de branch inválido: `{b}`");
    }
    Ok(())
}

/// Transforma um título em trecho seguro para nome de branch.
pub fn slugify(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in s.chars() {
        let c = fold_accent(c);
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
        if out.len() >= max {
            break;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() { "pedido".into() } else { out }
}

fn fold_accent(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' | 'Á' | 'À' | 'Â' | 'Ã' => 'a',
        'é' | 'ê' | 'è' | 'É' | 'Ê' => 'e',
        'í' | 'ì' | 'Í' => 'i',
        'ó' | 'ô' | 'õ' | 'ò' | 'Ó' | 'Ô' | 'Õ' => 'o',
        'ú' | 'ù' | 'ü' | 'Ú' => 'u',
        'ç' | 'Ç' => 'c',
        other => other,
    }
}

/// De onde o worktree partiu.
pub struct Start {
    pub reference: String,
    /// A branch do pedido já estava no servidor: o trabalho continua nela.
    pub continued: bool,
    /// O worktree da rodada anterior ainda existia, com o que estava em andamento.
    pub reused: bool,
}

/// Cria o worktree isolado do job: da branch do próprio pedido, se ela já foi
/// enviada antes (`resume`), ou de `origin/<base>`.
pub async fn prepare_worktree(ctx: &JobCtx, repo: &Path, worktree: &Path, branch: &str, base: &str, resume: bool) -> Result<Start> {
    git(Some(ctx), repo, &["fetch", "origin", "--prune"]).await.context("git fetch")?;
    let mut start = Start { reference: format!("origin/{base}"), continued: false, reused: false };
    if resume {
        let found = git(Some(ctx), repo, &["ls-remote", "--heads", "origin", &format!("refs/heads/{branch}")])
            .await
            .context("procurando a branch do pedido no servidor")?;
        if !found.is_empty() {
            // Refspec explícito: funciona também em clones de uma branch só.
            git(Some(ctx), repo, &["fetch", "origin", &format!("+refs/heads/{branch}:refs/remotes/origin/{branch}")]).await?;
            start.reference = format!("origin/{branch}");
            start.continued = true;
        }
        if worktree.exists() && current_branch(worktree).await.as_deref() == Some(branch) {
            // Traz o que chegou ao servidor, quando dá para avançar sem conflito.
            let _ = git_opt(worktree, &["merge", "--ff-only", &start.reference]).await;
            start.reused = true;
            return Ok(start);
        }
    }
    // Sobras de uma execução interrompida.
    if worktree.exists() {
        let wt = worktree.to_string_lossy();
        let _ = git(Some(ctx), repo, &["worktree", "remove", "--force", &wt]).await;
        let _ = std::fs::remove_dir_all(worktree);
    }
    let _ = git(Some(ctx), repo, &["worktree", "prune"]).await;
    if git_opt(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).await.is_some() {
        git(Some(ctx), repo, &["branch", "-D", branch]).await?;
    }
    if let Some(parent) = worktree.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let wt = worktree.to_string_lossy();
    git(Some(ctx), repo, &["worktree", "add", "--no-track", "-b", branch, &wt, &start.reference])
        .await
        .context("criando worktree")?;
    Ok(start)
}

/// Remove o worktree e a branch local (a branch remota e o PR continuam).
pub async fn remove_worktree(ctx: Option<&JobCtx>, repo: &Path, worktree: &Path, branch: Option<&str>) {
    let wt = worktree.to_string_lossy().into_owned();
    if git(ctx, repo, &["worktree", "remove", "--force", &wt]).await.is_err() {
        let _ = std::fs::remove_dir_all(worktree);
        let _ = git(ctx, repo, &["worktree", "prune"]).await;
    }
    if let Some(b) = branch {
        let _ = git(ctx, repo, &["branch", "-D", b]).await;
    }
}

#[derive(Debug, Clone, Default)]
pub struct ChangeSet {
    pub files: Vec<String>,
    pub commits_ahead: u32,
}

impl ChangeSet {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.commits_ahead == 0
    }
}

/// Arquivos alterados no worktree (ignorando pastas de dependências) e
/// commits feitos depois de `since` (a referência de onde o worktree partiu).
pub async fn changes(ctx: &JobCtx, worktree: &Path, since: &str) -> Result<ChangeSet> {
    let mut args = vec!["status", "--porcelain", "--untracked-files=all", "--", "."];
    args.extend(EXCLUDED_PATHSPECS.iter().copied());
    let status = git(Some(ctx), worktree, &args).await?;
    let files = status
        .lines()
        .filter(|l| l.len() > 3)
        .map(|l| l[3..].trim_matches('"').to_string())
        .collect();
    let range = format!("{since}..HEAD");
    let ahead = git(Some(ctx), worktree, &["rev-list", "--count", &range]).await.unwrap_or_default();
    Ok(ChangeSet { files, commits_ahead: ahead.parse().unwrap_or(0) })
}

/// Traz `origin/<base>` para o worktree sem concluir o merge e devolve os
/// arquivos em conflito. Quem conclui é o commit normal do pedido.
pub async fn start_merge(ctx: &JobCtx, worktree: &Path, base: &str) -> Result<Vec<String>> {
    if !merging(worktree).await {
        let out = process::run(Some(ctx), spec(worktree, &["merge", "--no-commit", "--no-ff", &format!("origin/{base}")])).await?;
        // Com conflito o git sai com erro, mas deixa o merge em andamento.
        if !out.success() && !merging(worktree).await {
            bail!("não foi possível trazer a branch `{base}`: {}", crate::events::tail_lines(out.combined().trim(), 10));
        }
    }
    conflicts(worktree).await
}

pub async fn merging(worktree: &Path) -> bool {
    git_opt(worktree, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"]).await.is_some()
}

async fn conflicts(worktree: &Path) -> Result<Vec<String>> {
    let out = git(None, worktree, &["-c", "core.quotepath=off", "diff", "--name-only", "--diff-filter=U"]).await?;
    Ok(out.lines().map(String::from).collect())
}

/// Arquivos do merge em andamento que ainda têm marcas de conflito.
pub async fn unresolved(worktree: &Path) -> Result<Vec<String>> {
    Ok(conflicts(worktree)
        .await?
        .into_iter()
        .filter(|f| {
            std::fs::read(worktree.join(f)).is_ok_and(|b| {
                let text = String::from_utf8_lossy(&b);
                text.lines().any(|l| l.starts_with("<<<<<<< ") || l.starts_with(">>>>>>> "))
            })
        })
        .collect())
}

/// Cria (ou atualiza) um worktree solto em `commit`, só para ver o projeto rodando.
pub async fn checkout_detached(repo: &Path, worktree: &Path, commit: &str) -> Result<()> {
    let wt = worktree.to_string_lossy().into_owned();
    if worktree.join(".git").exists() && git_opt(worktree, &["checkout", "--force", "--detach", commit]).await.is_some() {
        return Ok(());
    }
    remove_worktree(None, repo, worktree, None).await;
    if let Some(parent) = worktree.parent() {
        std::fs::create_dir_all(parent)?;
    }
    git(None, repo, &["worktree", "add", "--detach", &wt, commit]).await.context("criando a cópia para a prévia")?;
    Ok(())
}

pub async fn rev(repo: &Path, reference: &str) -> Option<String> {
    git_opt(repo, &["rev-parse", "--verify", "--quiet", &format!("{reference}^{{commit}}")]).await
}

pub async fn merge_base(repo: &Path, a: &str, b: &str) -> Option<String> {
    git_opt(repo, &["merge-base", a, b]).await
}

/// Dos caminhos dados, os que o git ignora (arquivos locais, como `.env`).
pub async fn is_ignored(repo: &Path, path: &str) -> bool {
    git_opt(repo, &["check-ignore", "--", path]).await.is_some()
}

pub async fn current_branch(worktree: &Path) -> Option<String> {
    git_opt(worktree, &["rev-parse", "--abbrev-ref", "HEAD"]).await
}

pub async fn commit_all(ctx: &JobCtx, worktree: &Path, message: &str) -> Result<()> {
    let mut args = vec!["add", "-A", "--", "."];
    args.extend(EXCLUDED_PATHSPECS.iter().copied());
    git(Some(ctx), worktree, &args).await?;
    let staged = git(Some(ctx), worktree, &["diff", "--cached", "--name-only"]).await?;
    if staged.trim().is_empty() && !merging(worktree).await {
        return Ok(()); // Só havia commits do próprio Claude.
    }
    // Mensagem pela entrada padrão: preserva quebras de linha em qualquer SO.
    let mut commit = spec(worktree, &["commit", "-F", "-"]);
    commit.stdin = Some(message.to_string());
    let res = process::run_ok(Some(ctx), commit).await;
    res.context("git commit (verifique user.name/user.email no git config)")?;
    Ok(())
}

pub async fn push_branch(ctx: &JobCtx, worktree: &Path, branch: &str, default_branch: &str, prefix: &str) -> Result<()> {
    assert_safe_branch(branch, default_branch, prefix)?;
    let head = current_branch(worktree).await.unwrap_or_default();
    if head != branch {
        bail!("o worktree está em `{head}`, esperado `{branch}`; push abortado");
    }
    // Refspec explícito: o destino é sempre a branch do job, nunca outra.
    let refspec = format!("HEAD:refs/heads/{branch}");
    git(Some(ctx), worktree, &["push", "--set-upstream", "origin", &refspec]).await.context("git push")?;
    Ok(())
}

pub async fn diff_stat(worktree: &Path, base: &str) -> String {
    git_opt(worktree, &["diff", "--stat", &format!("origin/{base}...HEAD")]).await.unwrap_or_default()
}

/// Limite do texto de mudanças mostrado na interface.
const MAX_PATCH: usize = 2_000_000;

async fn raw(cwd: &Path, args: &[&str], index: Option<&Path>) -> Option<String> {
    let mut s = CmdSpec::new("git", cwd).args(["-c", "core.quotepath=off"]).args(args.iter().copied()).timeout(Duration::from_secs(60)).silent();
    if let Some(i) = index {
        s = s.env("GIT_INDEX_FILE", i.to_string_lossy());
    }
    let out = process::run(None, s).await.ok()?;
    out.success().then(|| crate::events::truncate(&out.stdout, MAX_PATCH))
}

/// Mudanças já commitadas em `head` desde que saiu de `origin/<base>`.
pub async fn patch(repo: &Path, base: &str, head: &str) -> Option<String> {
    raw(repo, &["diff", "--no-color", "--no-ext-diff", &format!("origin/{base}...{head}")], None).await
}

/// Mudanças do worktree enquanto o Claude trabalha, com os arquivos novos.
/// Usa um índice temporário para não interferir no que está em andamento.
pub async fn live_patch(worktree: &Path, base: &str) -> Option<String> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let index = std::env::temp_dir().join(format!("lanterneiro-index-{}-{n}", std::process::id()));
    let res = async {
        let from = git_opt(worktree, &["merge-base", &format!("origin/{base}"), "HEAD"]).await?;
        raw(worktree, &["read-tree", "HEAD"], Some(&index)).await?;
        let mut add = vec!["add", "-A", "--", "."];
        add.extend(EXCLUDED_PATHSPECS.iter().copied());
        raw(worktree, &add, Some(&index)).await?;
        raw(worktree, &["diff", "--no-color", "--no-ext-diff", "--cached", &from], Some(&index)).await
    }
    .await;
    let _ = std::fs::remove_file(&index);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_and_providers() {
        assert_eq!(remote_host("git@github.com:org/repo.git").as_deref(), Some("github.com"));
        assert_eq!(remote_host("https://gitlab.example.com/a/b.git").as_deref(), Some("gitlab.example.com"));
        assert_eq!(remote_host("ssh://git@gitlab.com:2222/a/b.git").as_deref(), Some("gitlab.com"));
        assert_eq!(remote_host("https://user:tok@github.com/a/b").as_deref(), Some("github.com"));
        assert_eq!(detect_provider("git@github.com:o/r.git"), Provider::Github);
        assert_eq!(detect_provider("https://gitlab.empresa.com.br/o/r.git"), Provider::Gitlab);
        assert_eq!(detect_provider("https://bitbucket.org/o/r.git"), Provider::Bitbucket);
        assert_eq!(detect_provider("https://bitbucket.empresa.com.br/o/r.git"), Provider::Unknown);
    }

    #[test]
    fn owners() {
        assert_eq!(remote_owner("git@github.com:org/repo.git").as_deref(), Some("org"));
        assert_eq!(remote_owner("ssh://git@gitlab.com:2222/grupo/sub/r.git").as_deref(), Some("grupo"));
        assert_eq!(remote_owner("https://github.com/org/repo").as_deref(), Some("org"));
        assert_eq!(remote_owner("/srv/repo.git"), None);
    }

    #[test]
    fn safe_branch_rules() {
        let p = "ai-maintainer/";
        assert!(assert_safe_branch("ai-maintainer/security-20261219-1", "main", p).is_ok());
        assert!(assert_safe_branch("main", "main", p).is_err());
        assert!(assert_safe_branch("master", "main", p).is_err());
        assert!(assert_safe_branch("feature/x", "main", p).is_err());
        assert!(assert_safe_branch("ai-maintainer/../main", "main", p).is_err());
        assert!(assert_safe_branch("", "main", p).is_err());
    }

    #[test]
    fn slug() {
        assert_eq!(slugify("Exportar relatório em PDF!", 40), "exportar-relatorio-em-pdf");
        assert_eq!(slugify("???", 40), "pedido");
        assert!(slugify(&"a".repeat(100), 30).len() <= 30);
    }

    #[test]
    fn symref_parse() {
        let out = "ref: refs/heads/main\tHEAD\n4b825dc642cb6eb9a060e54bf8d69288fbee4904\tHEAD\n";
        assert_eq!(parse_ls_remote_symref(out).as_deref(), Some("main"));
    }
}
