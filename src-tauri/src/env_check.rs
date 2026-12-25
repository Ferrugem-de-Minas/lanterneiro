//! Diagnóstico do ambiente: mostra na tela de configurações o que está
//! instalado e autenticado, com a dica de instalação do que falta.

use std::time::Duration;

use serde::Serialize;

use crate::claude;
use crate::process::{self, program_exists, CmdSpec};
use crate::settings::Settings;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolStatus {
    pub id: String,
    pub name: String,
    /// "essencial" | "host" | "auditoria"
    pub category: String,
    pub found: bool,
    pub ok: bool,
    pub version: Option<String>,
    pub detail: Option<String>,
    pub hint: String,
}

async fn version_of(program: &str, args: &[&str]) -> Option<String> {
    if !program_exists(program) {
        return None;
    }
    let spec = CmdSpec::new(program, std::env::temp_dir()).args(args.iter().copied()).timeout(Duration::from_secs(20));
    let out = process::run(None, spec).await.ok()?;
    let text = if out.stdout.trim().is_empty() { out.stderr } else { out.stdout };
    Some(text.lines().next().unwrap_or("").trim().to_string())
}

async fn auth_ok(program: &str) -> bool {
    let spec = CmdSpec::new(program, std::env::temp_dir()).args(["auth", "status"]).timeout(Duration::from_secs(20));
    process::run(None, spec).await.map(|o| o.success()).unwrap_or(false)
}

fn tool(id: &str, name: &str, category: &str, version: Option<String>, hint: &str) -> ToolStatus {
    ToolStatus {
        id: id.into(),
        name: name.into(),
        category: category.into(),
        found: version.is_some(),
        ok: version.is_some(),
        version,
        detail: None,
        hint: hint.into(),
    }
}

pub async fn check(settings: &Settings) -> Vec<ToolStatus> {
    let mut out = Vec::new();

    out.push(tool("git", "git", "essencial", version_of("git", &["--version"]).await, "https://git-scm.com/downloads"));

    let mut c = tool(
        "claude",
        "Claude Code CLI",
        "essencial",
        claude::version(settings).await,
        "npm install -g @anthropic-ai/claude-code   (depois rode `claude` e faça /login com a sua conta)",
    );
    if c.found {
        match claude::auth_status(settings).await {
            Ok(a) if a.logged_in => {
                let method = a.auth_method.unwrap_or_default();
                let is_sub = method.contains("claude") || method.contains("oauth") || method.contains("subscription");
                c.detail = Some(if is_sub {
                    format!("logado com a assinatura ({method})")
                } else {
                    format!("logado via {method}")
                });
            }
            Ok(_) => {
                c.ok = false;
                c.detail = Some("não logado: rode `claude` no terminal e use /login".into());
            }
            Err(e) => {
                c.detail = Some(format!("não foi possível ler o status de login: {e}"));
            }
        }
    }
    out.push(c);

    for (id, name, hint) in [
        ("gh", "GitHub CLI (gh)", "https://cli.github.com  — depois `gh auth login`"),
        ("glab", "GitLab CLI (glab)", "https://gitlab.com/gitlab-org/cli  — depois `glab auth login`"),
    ] {
        let mut t = tool(id, name, "host", version_of(id, &["--version"]).await, hint);
        if t.found {
            t.ok = auth_ok(id).await;
            t.detail = Some(if t.ok { "autenticado".into() } else { format!("não autenticado: rode `{id} auth login`") });
        }
        out.push(t);
    }

    let hint = format!("{}; depois salve o token abaixo", crate::bitbucket::TOKEN_HINT);
    let mut t = tool("bitbucket", "Bitbucket Cloud (token de API)", "host", None, &hint);
    match crate::bitbucket::token().await {
        Ok(Some(_)) => (t.found, t.ok, t.detail) = (true, true, Some("token salvo no cofre de senhas do sistema".into())),
        Ok(None) => {}
        Err(e) => t.detail = Some(format!("{e:#}")),
    }
    out.push(t);

    let audits: [(&str, &str, &str, &[&str], &str); 7] = [
        ("osv-scanner", "osv-scanner (cobre quase todos os ecossistemas)", "osv-scanner", &["--version"],
         "brew install osv-scanner  ou  go install github.com/google/osv-scanner/v2/cmd/osv-scanner@latest"),
        ("npm", "npm audit", "npm", &["--version"], "instale o Node.js"),
        ("pnpm", "pnpm audit", "pnpm", &["--version"], "npm install -g pnpm"),
        ("yarn", "yarn audit (Yarn 1)", "yarn", &["--version"], "npm install -g yarn"),
        ("cargo-audit", "cargo audit", "cargo-audit", &["audit", "--version"], "cargo install cargo-audit --locked"),
        ("pip-audit", "pip-audit", "pip-audit", &["--version"], "pipx install pip-audit"),
        ("govulncheck", "govulncheck", "govulncheck", &["-version"], "go install golang.org/x/vuln/cmd/govulncheck@latest"),
    ];
    for (id, name, program, args, hint) in audits {
        out.push(tool(id, name, "auditoria", version_of(program, args).await, hint));
    }
    out
}
