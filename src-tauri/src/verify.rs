//! Verificação independente do trabalho do Claude: o app roda o comando de
//! teste do repositório por conta própria antes de abrir o PR.

use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use serde_json::Value;

use crate::events::{tail_lines, JobCtx};
use crate::process;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestOutcome {
    Passed,
    Failed { tail: String },
    NotConfigured,
}

impl TestOutcome {
    pub fn failed(&self) -> bool {
        matches!(self, TestOutcome::Failed { .. })
    }

    pub fn label_pt(&self) -> &'static str {
        match self {
            TestOutcome::Passed => "✅ testes passaram",
            TestOutcome::Failed { .. } => "❌ testes falharam",
            TestOutcome::NotConfigured => "⚪ sem comando de teste configurado",
        }
    }
}

/// Sugere um comando de verificação a partir dos arquivos do projeto.
/// O valor fica salvo no cadastro e pode ser editado na interface.
pub fn suggest_test_command(root: &Path) -> Option<String> {
    let has = |f: &str| root.join(f).exists();
    if let Some(pkg) = std::fs::read_to_string(root.join("package.json")).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
        let scripts = pkg.get("scripts");
        let script = |name: &str| scripts.and_then(|s| s.get(name)).and_then(Value::as_str).map(String::from);
        let test = script("test").filter(|t| !t.contains("no test specified"));
        let build = script("build");
        let (install, run) = if has("pnpm-lock.yaml") {
            ("pnpm install --frozen-lockfile", "pnpm")
        } else if has("yarn.lock") {
            ("yarn install --frozen-lockfile", "yarn")
        } else if has("bun.lock") || has("bun.lockb") {
            ("bun install --frozen-lockfile", "bun run")
        } else if has("package-lock.json") {
            ("npm ci", "npm run")
        } else {
            ("npm install", "npm run")
        };
        let mut steps = vec![install.to_string()];
        if build.is_some() {
            steps.push(format!("{run} build"));
        }
        if test.is_some() {
            steps.push(format!("{run} test"));
        }
        if steps.len() > 1 {
            return Some(steps.join(" && "));
        }
    }
    if has("Cargo.toml") {
        return Some("cargo test".into());
    }
    if has("go.mod") {
        return Some("go build ./... && go test ./...".into());
    }
    if has("pytest.ini") || has("conftest.py") || std::fs::read_to_string(root.join("pyproject.toml")).is_ok_and(|s| s.contains("[tool.pytest")) {
        return Some("python -m pytest".into());
    }
    if has("Gemfile") && has("Rakefile") {
        return Some("bundle exec rake test".into());
    }
    None
}

pub async fn run_tests(ctx: &JobCtx, worktree: &Path, command: Option<&str>, timeout: Duration) -> Result<TestOutcome> {
    let Some(cmd) = command.map(str::trim).filter(|c| !c.is_empty()) else {
        ctx.warn("Nenhum comando de teste configurado para este repositório; pulando verificação.");
        return Ok(TestOutcome::NotConfigured);
    };
    ctx.info(format!("Rodando verificação: {cmd}"));
    let mut spec = process::shell_spec(cmd, worktree).timeout(timeout);
    spec.env.push(("CI".into(), "true".into()));
    let out = process::run(Some(ctx), spec).await?;
    Ok(if out.success() {
        TestOutcome::Passed
    } else {
        TestOutcome::Failed { tail: tail_lines(out.combined().trim(), 80) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("package.json"), r#"{"scripts":{"build":"vite build","test":"vitest run"}}"#).unwrap();
        std::fs::write(d.path().join("pnpm-lock.yaml"), "").unwrap();
        assert_eq!(
            suggest_test_command(d.path()).as_deref(),
            Some("pnpm install --frozen-lockfile && pnpm build && pnpm test")
        );

        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("package.json"), r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1"}}"#).unwrap();
        assert_eq!(suggest_test_command(d.path()), None);

        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("go.mod"), "module x").unwrap();
        assert_eq!(suggest_test_command(d.path()).as_deref(), Some("go build ./... && go test ./..."));
    }
}
