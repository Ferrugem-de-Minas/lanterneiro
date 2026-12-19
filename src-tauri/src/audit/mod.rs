//! Auditoria de dependências. Detecta os ecossistemas presentes no repositório
//! e usa a ferramenta nativa de cada um; quando ela não está instalada, cai
//! para o `osv-scanner`, que entende quase todos os lockfiles.

pub mod parse;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::events::JobCtx;
use crate::process::{self, program_exists, CmdSpec};
use crate::settings::Settings;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    #[default]
    Unknown,
    Low,
    Moderate,
    High,
    Critical,
}

impl Severity {
    pub fn from_label(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "critical" => Self::Critical,
            "high" => Self::High,
            "moderate" | "medium" => Self::Moderate,
            "low" | "info" | "informational" => Self::Low,
            other => other.parse::<f64>().map(Self::from_score).unwrap_or(Self::Unknown),
        }
    }

    /// Faixas qualitativas do CVSS v3.
    pub fn from_score(score: f64) -> Self {
        match score {
            x if x >= 9.0 => Self::Critical,
            x if x >= 7.0 => Self::High,
            x if x >= 4.0 => Self::Moderate,
            x if x > 0.0 => Self::Low,
            _ => Self::Unknown,
        }
    }

    /// Calcula a nota-base de um vetor CVSS 3.x (`CVSS:3.1/AV:N/...`).
    pub fn from_cvss_vector(vector: &str) -> Self {
        cvss3_base_score(vector).map(Self::from_score).unwrap_or(Self::Unknown)
    }

    pub fn label_pt(&self) -> &'static str {
        match self {
            Self::Critical => "crítica",
            Self::High => "alta",
            Self::Moderate => "moderada",
            Self::Low => "baixa",
            Self::Unknown => "desconhecida",
        }
    }

    /// Severidade desconhecida sempre passa no filtro: melhor revisar do que ignorar.
    pub fn passes(&self, min: Severity) -> bool {
        *self == Severity::Unknown || *self >= min
    }
}

fn cvss3_base_score(vector: &str) -> Option<f64> {
    if !vector.starts_with("CVSS:3") {
        return None;
    }
    let m: BTreeMap<&str, &str> = vector.split('/').skip(1).filter_map(|p| p.split_once(':')).collect();
    let changed = *m.get("S")? == "C";
    let av = match *m.get("AV")? { "N" => 0.85, "A" => 0.62, "L" => 0.55, "P" => 0.2, _ => return None };
    let ac = match *m.get("AC")? { "L" => 0.77, "H" => 0.44, _ => return None };
    let pr = match (*m.get("PR")?, changed) {
        ("N", _) => 0.85,
        ("L", false) => 0.62,
        ("L", true) => 0.68,
        ("H", false) => 0.27,
        ("H", true) => 0.5,
        _ => return None,
    };
    let ui = match *m.get("UI")? { "N" => 0.85, "R" => 0.62, _ => return None };
    let cia = |k: &str| -> Option<f64> {
        Some(match *m.get(k)? { "H" => 0.56, "L" => 0.22, "N" => 0.0, _ => return None })
    };
    let iss = 1.0 - (1.0 - cia("C")?) * (1.0 - cia("I")?) * (1.0 - cia("A")?);
    let impact = if changed { 7.52 * (iss - 0.029) - 3.25 * (iss - 0.02f64).powi(15) } else { 6.42 * iss };
    if impact <= 0.0 {
        return Some(0.0);
    }
    let expl = 8.22 * av * ac * pr * ui;
    let raw = if changed { (1.08 * (impact + expl)).min(10.0) } else { (impact + expl).min(10.0) };
    // "Roundup" do CVSS: arredonda para cima na primeira casa decimal.
    let int = (raw * 100_000.0).round() as i64;
    Some(if int % 10_000 == 0 { int as f64 / 100_000.0 } else { ((int / 10_000) + 1) as f64 / 10.0 })
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub tool: String,
    pub ecosystem: String,
    /// Lockfile/manifesto relativo à raiz do repositório.
    pub manifest: String,
    pub package: String,
    pub installed: Option<String>,
    pub affected_range: Option<String>,
    pub fixed_versions: Vec<String>,
    pub fix_hint: Option<String>,
    pub id: String,
    pub aliases: Vec<String>,
    pub title: String,
    pub severity: Severity,
    pub url: Option<String>,
    pub reachable: Option<bool>,
}

impl Finding {
    /// Identidade estável para comparar antes/depois da correção.
    pub fn key(&self) -> String {
        format!("{}|{}|{}", self.manifest, self.package.to_lowercase(), self.id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AuditReport {
    pub findings: Vec<Finding>,
    /// Ecossistemas sem ferramenta disponível (nem nativa nem osv-scanner).
    pub skipped: Vec<String>,
    pub errors: Vec<String>,
    pub targets: Vec<String>,
}

impl AuditReport {
    pub fn filtered(mut self, min: Severity) -> Self {
        self.findings.retain(|f| f.severity.passes(min));
        self.findings.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.package.cmp(&b.package)));
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Npm(PathBuf),
    Pnpm(PathBuf),
    YarnClassic(PathBuf),
    Cargo(PathBuf),
    PipRequirements(PathBuf),
    Go(PathBuf),
    /// Lockfile que só o osv-scanner entende (poetry, uv, Gemfile, composer…).
    Osv(PathBuf),
}

impl Target {
    /// Arquivo que identifica o alvo (usado também no fallback para osv-scanner).
    pub fn lockfile(&self) -> PathBuf {
        match self {
            Target::Npm(d) => d.join("package-lock.json"),
            Target::Pnpm(d) => d.join("pnpm-lock.yaml"),
            Target::YarnClassic(d) => d.join("yarn.lock"),
            Target::Cargo(d) => d.join("Cargo.lock"),
            Target::Go(d) => d.join("go.mod"),
            Target::PipRequirements(f) | Target::Osv(f) => f.clone(),
        }
    }

    fn native_tool(&self) -> Option<&'static str> {
        match self {
            Target::Npm(_) => Some("npm"),
            Target::Pnpm(_) => Some("pnpm"),
            Target::YarnClassic(_) => Some("yarn"),
            Target::Cargo(_) => Some("cargo-audit"),
            Target::PipRequirements(_) => Some("pip-audit"),
            Target::Go(_) => Some("govulncheck"),
            Target::Osv(_) => None,
        }
    }
}

const SKIP_DIRS: &[&str] = &[
    "node_modules", ".git", "target", "vendor", "dist", "build", ".venv", "venv", "__pycache__", ".next",
    ".nuxt", ".turbo", ".cache", "coverage", ".tox", "Pods",
];

const OSV_LOCKFILES: &[&str] = &[
    "poetry.lock", "uv.lock", "Pipfile.lock", "pdm.lock", "Gemfile.lock", "composer.lock", "gradle.lockfile",
    "packages.lock.json", "pubspec.lock", "mix.lock", "conan.lock", "bun.lock",
];

/// Procura lockfiles até 3 níveis abaixo da raiz (cobre monorepos simples).
pub fn detect_targets(root: &Path) -> Vec<Target> {
    let mut out = Vec::new();
    walk(root, 0, &mut out);
    out
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<Target>) {
    let has = |name: &str| dir.join(name).is_file();
    if has("package-lock.json") {
        out.push(Target::Npm(dir.into()));
    } else if has("pnpm-lock.yaml") {
        out.push(Target::Pnpm(dir.into()));
    } else if has("yarn.lock") {
        // Yarn Berry (.yarnrc.yml) tem outro formato de auditoria: usa osv.
        if has(".yarnrc.yml") {
            out.push(Target::Osv(dir.join("yarn.lock")));
        } else {
            out.push(Target::YarnClassic(dir.into()));
        }
    }
    if has("Cargo.lock") {
        out.push(Target::Cargo(dir.into()));
    }
    if has("go.mod") {
        out.push(Target::Go(dir.into()));
    }
    let mut python_lock = false;
    for lf in OSV_LOCKFILES {
        if has(lf) {
            out.push(Target::Osv(dir.join(lf)));
            python_lock |= matches!(*lf, "poetry.lock" | "uv.lock" | "Pipfile.lock" | "pdm.lock");
        }
    }
    if !python_lock {
        if let Ok(rd) = std::fs::read_dir(dir) {
            let mut reqs: Vec<PathBuf> = rd
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
                    p.is_file() && n.starts_with("requirements") && n.ends_with(".txt")
                })
                .collect();
            reqs.sort();
            out.extend(reqs.into_iter().map(Target::PipRequirements));
        }
    }
    if depth >= 3 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut subdirs: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            !SKIP_DIRS.contains(&n.as_str()) && !n.starts_with('.')
        })
        .collect();
    subdirs.sort();
    for d in subdirs {
        walk(&d, depth + 1, out);
    }
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

/// Roda todas as auditorias aplicáveis. Erros de uma ferramenta não
/// interrompem as demais: viram itens em `errors`.
pub async fn run(ctx: &JobCtx, root: &Path, settings: &Settings) -> anyhow::Result<AuditReport> {
    let targets = detect_targets(root);
    let mut report = AuditReport::default();
    if targets.is_empty() {
        ctx.warn("Nenhum lockfile/manifesto reconhecido para auditoria.");
    }
    let osv = program_exists("osv-scanner");
    let timeout = Duration::from_secs(settings.command_timeout_minutes * 60);

    for target in targets {
        ctx.check_cancel()?;
        let lock = target.lockfile();
        let manifest = rel(root, &lock);
        report.targets.push(manifest.clone());
        let native_ok = target.native_tool().map(program_exists).unwrap_or(false);
        let result = if native_ok {
            ctx.info(format!("Auditando {manifest} com {}", target.native_tool().unwrap_or("?")));
            run_native(ctx, &target, &manifest, settings, timeout).await
        } else if osv {
            if let Some(t) = target.native_tool() {
                ctx.warn(format!("`{t}` não encontrado; usando osv-scanner para {manifest}"));
            }
            run_osv(ctx, root, &lock, timeout).await
        } else {
            let tool = target.native_tool().unwrap_or("osv-scanner");
            ctx.warn(format!("Pulando {manifest}: instale `{tool}` ou `osv-scanner`."));
            report.skipped.push(format!("{manifest} (falta {tool})"));
            continue;
        };
        match result {
            Ok(mut f) => {
                for x in &mut f {
                    if x.manifest.is_empty() || Path::new(&x.manifest).is_absolute() {
                        x.manifest = rel(root, Path::new(if x.manifest.is_empty() { &manifest } else { &x.manifest }));
                    }
                }
                ctx.info(format!("{manifest}: {} achado(s)", f.len()));
                report.findings.extend(f);
            }
            Err(e) => {
                ctx.warn(format!("Falha ao auditar {manifest}: {e:#}"));
                report.errors.push(format!("{manifest}: {e:#}"));
            }
        }
    }
    Ok(report.filtered(settings.min_severity))
}

async fn run_native(
    ctx: &JobCtx,
    target: &Target,
    manifest: &str,
    settings: &Settings,
    timeout: Duration,
) -> anyhow::Result<Vec<Finding>> {
    // Ferramentas de auditoria saem com código != 0 quando há achados,
    // por isso o código não é tratado como erro; o JSON é que decide.
    let out = |spec: CmdSpec| async { process::run(Some(ctx), spec.quiet().timeout(timeout)).await };
    match target {
        Target::Npm(dir) => {
            let o = out(CmdSpec::new("npm", dir).args(["audit", "--json"])).await?;
            parse::npm(&o.stdout, manifest)
        }
        Target::Pnpm(dir) => {
            let o = out(CmdSpec::new("pnpm", dir).args(["audit", "--json"])).await?;
            parse::pnpm(&o.stdout, manifest)
        }
        Target::YarnClassic(dir) => {
            let o = out(CmdSpec::new("yarn", dir).args(["audit", "--json"])).await?;
            parse::yarn_classic(&o.stdout, manifest)
        }
        Target::Cargo(dir) => {
            let o = out(CmdSpec::new("cargo", dir).args(["audit", "--json"])).await?;
            parse::cargo(&o.stdout, manifest)
        }
        Target::PipRequirements(file) => {
            let dir = file.parent().unwrap_or(Path::new("."));
            let o = out(CmdSpec::new("pip-audit", dir)
                .args(["-r", &file.to_string_lossy(), "-f", "json", "--progress-spinner", "off"]))
            .await?;
            parse::pip_audit(&o.stdout, manifest)
        }
        Target::Go(dir) => {
            let o = out(CmdSpec::new("govulncheck", dir).args(["-json", "./..."])).await?;
            parse::govulncheck(&o.stdout, manifest, settings.include_unreachable_go)
        }
        Target::Osv(_) => unreachable!("tratado em run_osv"),
    }
}

async fn run_osv(ctx: &JobCtx, root: &Path, lockfile: &Path, timeout: Duration) -> anyhow::Result<Vec<Finding>> {
    let lf = lockfile.to_string_lossy().into_owned();
    // osv-scanner v2 usa o subcomando `scan source`; a v1 não tem subcomando.
    let v2 = process::run(
        Some(ctx),
        CmdSpec::new("osv-scanner", root).args(["scan", "source", "--format", "json", "-L", &lf]).quiet().timeout(timeout),
    )
    .await?;
    let json = if v2.stdout.trim_start().starts_with('{') {
        v2.stdout
    } else {
        let v1 = process::run(
            Some(ctx),
            CmdSpec::new("osv-scanner", root).args(["--format", "json", "-L", &lf]).quiet().timeout(timeout),
        )
        .await?;
        v1.stdout
    };
    if json.trim().is_empty() {
        anyhow::bail!("osv-scanner não produziu saída JSON");
    }
    parse::osv_scanner(&json)
}

/// Compara antes/depois: o que foi resolvido, o que sobrou e o que surgiu.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditDiff {
    pub fixed: Vec<Finding>,
    pub remaining: Vec<Finding>,
    pub introduced: Vec<Finding>,
}

pub fn diff(before: &[Finding], after: &[Finding]) -> AuditDiff {
    let after_keys: std::collections::HashSet<String> = after.iter().map(Finding::key).collect();
    let before_keys: std::collections::HashSet<String> = before.iter().map(Finding::key).collect();
    AuditDiff {
        fixed: before.iter().filter(|f| !after_keys.contains(&f.key())).cloned().collect(),
        remaining: before.iter().filter(|f| after_keys.contains(&f.key())).cloned().collect(),
        introduced: after.iter().filter(|f| !before_keys.contains(&f.key())).cloned().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cvss_scores() {
        assert_eq!(cvss3_base_score("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"), Some(9.8));
        assert_eq!(cvss3_base_score("CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:H/I:N/A:N"), Some(5.9));
        assert_eq!(cvss3_base_score("CVSS:3.0/AV:N/AC:L/PR:N/UI:R/S:C/C:L/I:L/A:N"), Some(6.1));
        assert_eq!(cvss3_base_score("CVSS:4.0/AV:N"), None);
    }

    #[test]
    fn severity_filter() {
        assert!(Severity::Unknown.passes(Severity::Critical));
        assert!(Severity::High.passes(Severity::Moderate));
        assert!(!Severity::Low.passes(Severity::Moderate));
        assert_eq!(Severity::from_label("MEDIUM"), Severity::Moderate);
        assert_eq!(Severity::from_label("7.5"), Severity::High);
    }

    #[test]
    fn detects_targets() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("package-lock.json"), "{}").unwrap();
        std::fs::create_dir_all(root.join("api")).unwrap();
        std::fs::write(root.join("api/requirements.txt"), "flask==0.5").unwrap();
        std::fs::create_dir_all(root.join("svc")).unwrap();
        std::fs::write(root.join("svc/go.mod"), "module x").unwrap();
        std::fs::write(root.join("svc/poetry.lock"), "").unwrap();
        std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
        std::fs::write(root.join("node_modules/x/package-lock.json"), "{}").unwrap();
        let t = detect_targets(root);
        assert_eq!(t.len(), 4, "{t:?}");
        assert!(t.contains(&Target::Npm(root.into())));
        assert!(t.contains(&Target::PipRequirements(root.join("api/requirements.txt"))));
        assert!(t.contains(&Target::Go(root.join("svc"))));
        assert!(t.contains(&Target::Osv(root.join("svc/poetry.lock"))));
    }

    #[test]
    fn diffing() {
        let mk = |p: &str, id: &str| Finding { package: p.into(), id: id.into(), manifest: "m".into(), ..Default::default() };
        let d = diff(&[mk("a", "1"), mk("b", "2")], &[mk("b", "2"), mk("c", "3")]);
        assert_eq!(d.fixed.len(), 1);
        assert_eq!(d.remaining[0].package, "b");
        assert_eq!(d.introduced[0].package, "c");
    }
}
