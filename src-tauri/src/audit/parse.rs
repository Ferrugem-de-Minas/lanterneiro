//! Conversores da saída JSON de cada ferramenta de auditoria para `Finding`.
//! Funções puras, cobertas por testes com amostras reais de formato.

use std::collections::{BTreeMap, HashMap};

use anyhow::{bail, Context, Result};
use serde_json::Value;

use super::{Finding, Severity};

fn s(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(String::from)
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
        .unwrap_or_default()
}

fn advisory_id_from_url(url: &str) -> Option<String> {
    url.rsplit('/').next().filter(|s| !s.is_empty()).map(String::from)
}

fn base(tool: &str, ecosystem: &str, manifest: &str) -> Finding {
    Finding {
        tool: tool.into(),
        ecosystem: ecosystem.into(),
        manifest: manifest.into(),
        ..Default::default()
    }
}

/// `npm audit --json` (formato v2, npm 7+).
pub fn npm(json: &str, manifest: &str) -> Result<Vec<Finding>> {
    let v: Value = serde_json::from_str(json).context("JSON do npm audit")?;
    if let Some(err) = v.get("error") {
        bail!("npm audit: {}", s(err, "summary").unwrap_or_else(|| err.to_string()));
    }
    let mut out: BTreeMap<(String, String), Finding> = BTreeMap::new();
    let Some(vulns) = v.get("vulnerabilities").and_then(Value::as_object) else { return Ok(vec![]) };
    for (name, entry) in vulns {
        let fix_hint = match entry.get("fixAvailable") {
            Some(Value::Object(o)) => Some(format!(
                "instalar {}@{}{}",
                o.get("name").and_then(Value::as_str).unwrap_or(name),
                o.get("version").and_then(Value::as_str).unwrap_or("?"),
                if o.get("isSemVerMajor").and_then(Value::as_bool) == Some(true) { " (major)" } else { "" }
            )),
            Some(Value::Bool(true)) => Some("npm audit fix".into()),
            Some(Value::Bool(false)) => Some("sem correção disponível".into()),
            _ => None,
        };
        for via in entry.get("via").and_then(Value::as_array).into_iter().flatten() {
            // Entradas string só apontam para outro pacote vulnerável.
            let Some(obj) = via.as_object() else { continue };
            let pkg = obj.get("name").and_then(Value::as_str).unwrap_or(name).to_string();
            let url = obj.get("url").and_then(Value::as_str).map(String::from);
            let id = url
                .as_deref()
                .and_then(advisory_id_from_url)
                .or_else(|| obj.get("source").map(|s| s.to_string()))
                .unwrap_or_else(|| "npm-advisory".into());
            let mut f = base("npm audit", "npm", manifest);
            f.package = pkg.clone();
            f.id = id.clone();
            f.title = obj.get("title").and_then(Value::as_str).unwrap_or_default().into();
            f.severity = Severity::from_label(obj.get("severity").and_then(Value::as_str).unwrap_or(""));
            f.affected_range = obj.get("range").and_then(Value::as_str).map(String::from);
            f.url = url;
            if pkg == *name {
                f.fix_hint = fix_hint.clone();
            }
            out.entry((pkg, id)).or_insert(f);
        }
    }
    Ok(out.into_values().collect())
}

fn npm_v1_advisory(adv: &Value, tool: &str, manifest: &str) -> Finding {
    let mut f = base(tool, "npm", manifest);
    f.package = s(adv, "module_name").unwrap_or_default();
    f.id = s(adv, "github_advisory_id")
        .or_else(|| s(adv, "url").as_deref().and_then(advisory_id_from_url))
        .or_else(|| adv.get("id").map(|v| v.to_string()))
        .unwrap_or_default();
    f.title = s(adv, "title").unwrap_or_default();
    f.severity = Severity::from_label(&s(adv, "severity").unwrap_or_default());
    f.affected_range = s(adv, "vulnerable_versions");
    if let Some(p) = s(adv, "patched_versions").filter(|p| p != "<0.0.0") {
        f.fixed_versions = vec![p];
    }
    f.installed = adv
        .get("findings")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(|x| s(x, "version"));
    f.url = s(adv, "url");
    f.aliases = strings(adv.get("cves"));
    f
}

/// `pnpm audit --json` (formato de advisories do npm v6).
pub fn pnpm(json: &str, manifest: &str) -> Result<Vec<Finding>> {
    let v: Value = serde_json::from_str(json).context("JSON do pnpm audit")?;
    if let Some(err) = v.get("error") {
        bail!("pnpm audit: {}", s(err, "message").unwrap_or_else(|| err.to_string()));
    }
    let mut out = Vec::new();
    if let Some(advs) = v.get("advisories").and_then(Value::as_object) {
        for adv in advs.values() {
            out.push(npm_v1_advisory(adv, "pnpm audit", manifest));
        }
    }
    Ok(dedupe(out))
}

/// `yarn audit --json` (Yarn 1): NDJSON com linhas `auditAdvisory`.
pub fn yarn_classic(ndjson: &str, manifest: &str) -> Result<Vec<Finding>> {
    let mut out = Vec::new();
    for line in ndjson.lines().filter(|l| l.trim_start().starts_with('{')) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v.get("type").and_then(Value::as_str) == Some("auditAdvisory") {
            if let Some(adv) = v.pointer("/data/advisory") {
                out.push(npm_v1_advisory(adv, "yarn audit", manifest));
            }
        }
    }
    Ok(dedupe(out))
}

/// `cargo audit --json`.
pub fn cargo(json: &str, manifest: &str) -> Result<Vec<Finding>> {
    let v: Value = serde_json::from_str(json).context("JSON do cargo audit")?;
    let mut out = Vec::new();
    for item in v.pointer("/vulnerabilities/list").and_then(Value::as_array).into_iter().flatten() {
        let adv = item.get("advisory").cloned().unwrap_or_default();
        let mut f = base("cargo audit", "crates.io", manifest);
        f.package = item.pointer("/package/name").and_then(Value::as_str).unwrap_or_default().into();
        f.installed = item.pointer("/package/version").and_then(Value::as_str).map(String::from);
        f.id = s(&adv, "id").unwrap_or_default();
        f.title = s(&adv, "title").unwrap_or_default();
        f.url = s(&adv, "url");
        f.aliases = strings(adv.get("aliases"));
        f.fixed_versions = strings(item.pointer("/versions/patched"));
        f.severity = adv
            .get("cvss")
            .and_then(Value::as_str)
            .map(Severity::from_cvss_vector)
            .unwrap_or(Severity::Unknown);
        out.push(f);
    }
    Ok(dedupe(out))
}

/// `pip-audit -f json` (aceita o formato novo com `dependencies` e o antigo em lista).
pub fn pip_audit(json: &str, manifest: &str) -> Result<Vec<Finding>> {
    let v: Value = serde_json::from_str(json).context("JSON do pip-audit")?;
    let deps = v.get("dependencies").cloned().unwrap_or(v);
    let mut out = Vec::new();
    for dep in deps.as_array().into_iter().flatten() {
        for vuln in dep.get("vulns").and_then(Value::as_array).into_iter().flatten() {
            let mut f = base("pip-audit", "PyPI", manifest);
            f.package = s(dep, "name").unwrap_or_default();
            f.installed = s(dep, "version");
            f.id = s(vuln, "id").unwrap_or_default();
            f.aliases = strings(vuln.get("aliases"));
            f.fixed_versions = strings(vuln.get("fix_versions"));
            f.title = s(vuln, "description").map(|d| crate::events::truncate(&d, 160)).unwrap_or_default();
            out.push(f);
        }
    }
    Ok(dedupe(out))
}

/// (versão instalada, versão corrigida, alcançável)
type GoHit = (Option<String>, Option<String>, bool);

/// `govulncheck -json`: fluxo de objetos JSON concatenados.
pub fn govulncheck(stream: &str, manifest: &str, include_unreachable: bool) -> Result<Vec<Finding>> {
    let mut osv: HashMap<String, Value> = HashMap::new();
    let mut hits: BTreeMap<(String, String), GoHit> = BTreeMap::new();
    for item in serde_json::Deserializer::from_str(stream).into_iter::<Value>() {
        let item = item.context("JSON do govulncheck")?;
        if let Some(o) = item.get("osv") {
            if let Some(id) = s(o, "id") {
                osv.insert(id, o.clone());
            }
        }
        if let Some(fd) = item.get("finding") {
            let id = s(fd, "osv").unwrap_or_default();
            let trace = fd.get("trace").and_then(Value::as_array).cloned().unwrap_or_default();
            let first = trace.first().cloned().unwrap_or_default();
            let module = s(&first, "module").unwrap_or_default();
            let reachable = trace.iter().any(|t| t.get("function").is_some());
            let entry = hits.entry((module, id)).or_insert((s(&first, "version"), s(fd, "fixed_version"), false));
            entry.2 |= reachable;
        }
    }
    let mut out = Vec::new();
    for ((module, id), (installed, fixed, reachable)) in hits {
        if !reachable && !include_unreachable {
            continue;
        }
        let meta = osv.get(&id).cloned().unwrap_or_default();
        let mut f = base("govulncheck", "Go", manifest);
        f.package = module;
        f.installed = installed;
        f.fixed_versions = fixed.into_iter().collect();
        f.title = s(&meta, "summary").unwrap_or_default();
        f.aliases = strings(meta.get("aliases"));
        f.url = Some(format!("https://pkg.go.dev/vuln/{id}"));
        f.id = id;
        f.reachable = Some(reachable);
        out.push(f);
    }
    Ok(out)
}

/// `osv-scanner --format json` (v1 e v2 usam o mesmo formato de resultados).
pub fn osv_scanner(json: &str) -> Result<Vec<Finding>> {
    let v: Value = serde_json::from_str(json).context("JSON do osv-scanner")?;
    let mut out = Vec::new();
    for result in v.get("results").and_then(Value::as_array).into_iter().flatten() {
        let manifest = result.pointer("/source/path").and_then(Value::as_str).unwrap_or_default().to_string();
        for pkg in result.get("packages").and_then(Value::as_array).into_iter().flatten() {
            let name = pkg.pointer("/package/name").and_then(Value::as_str).unwrap_or_default().to_string();
            let version = pkg.pointer("/package/version").and_then(Value::as_str).map(String::from);
            let ecosystem = pkg.pointer("/package/ecosystem").and_then(Value::as_str).unwrap_or("?").to_string();
            let vulns: Vec<Value> = pkg.get("vulnerabilities").and_then(Value::as_array).cloned().unwrap_or_default();
            let by_id: HashMap<String, &Value> =
                vulns.iter().filter_map(|x| s(x, "id").map(|id| (id, x))).collect();

            let groups: Vec<(Vec<String>, Option<String>)> = match pkg.get("groups").and_then(Value::as_array) {
                Some(gs) if !gs.is_empty() => {
                    gs.iter().map(|g| (strings(g.get("ids")), s(g, "max_severity"))).collect()
                }
                _ => vulns.iter().filter_map(|x| s(x, "id")).map(|id| (vec![id], None)).collect(),
            };

            for (ids, max_sev) in groups {
                let Some(primary) = ids.first().cloned() else { continue };
                let vuln = by_id.get(&primary).copied().cloned().unwrap_or_default();
                let mut f = base("osv-scanner", &ecosystem, &manifest);
                f.package = name.clone();
                f.installed = version.clone();
                f.title = s(&vuln, "summary").unwrap_or_default();
                f.aliases = ids.iter().skip(1).cloned().chain(strings(vuln.get("aliases"))).collect();
                f.aliases.sort();
                f.aliases.dedup();
                f.severity = max_sev
                    .as_deref()
                    .and_then(|x| x.parse::<f64>().ok())
                    .map(Severity::from_score)
                    .or_else(|| {
                        vuln.pointer("/database_specific/severity").and_then(Value::as_str).map(Severity::from_label)
                    })
                    .unwrap_or(Severity::Unknown);
                f.fixed_versions = osv_fixed_versions(&vuln, &name);
                f.url = Some(format!("https://osv.dev/vulnerability/{primary}"));
                f.id = primary;
                out.push(f);
            }
        }
    }
    Ok(dedupe(out))
}

fn osv_fixed_versions(vuln: &Value, package: &str) -> Vec<String> {
    let mut fixed = Vec::new();
    for aff in vuln.get("affected").and_then(Value::as_array).into_iter().flatten() {
        let name = aff.pointer("/package/name").and_then(Value::as_str).unwrap_or(package);
        if !name.eq_ignore_ascii_case(package) {
            continue;
        }
        for range in aff.get("ranges").and_then(Value::as_array).into_iter().flatten() {
            for ev in range.get("events").and_then(Value::as_array).into_iter().flatten() {
                if let Some(f) = s(ev, "fixed") {
                    if !fixed.contains(&f) {
                        fixed.push(f);
                    }
                }
            }
        }
    }
    fixed
}

fn dedupe(v: Vec<Finding>) -> Vec<Finding> {
    let mut map: BTreeMap<String, Finding> = BTreeMap::new();
    for f in v {
        map.entry(f.key()).or_insert(f);
    }
    map.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_npm_v2() {
        let json = r#"{
          "auditReportVersion": 2,
          "vulnerabilities": {
            "lodash": {
              "name": "lodash", "severity": "high", "isDirect": true,
              "via": [{"source": 1096305, "name": "lodash", "title": "Prototype Pollution",
                       "url": "https://github.com/advisories/GHSA-jf85-cpcp-j695",
                       "severity": "critical", "range": "<4.17.12"}],
              "range": "<=4.17.20",
              "fixAvailable": {"name": "lodash", "version": "4.17.21", "isSemVerMajor": false}
            },
            "express": {"name": "express", "severity": "high", "via": ["body-parser"], "fixAvailable": true}
          }
        }"#;
        let f = npm(json, "package-lock.json").unwrap();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].package, "lodash");
        assert_eq!(f[0].id, "GHSA-jf85-cpcp-j695");
        assert_eq!(f[0].severity, Severity::Critical);
        assert_eq!(f[0].fix_hint.as_deref(), Some("instalar lodash@4.17.21"));
    }

    /// Saída real do `npm audit --json` (npm 10) para lodash@4.17.15 e minimist@1.2.5.
    #[test]
    fn parses_real_npm_output() {
        let f = npm(include_str!("fixtures/npm-audit-real.json"), "package-lock.json").unwrap();
        assert_eq!(f.iter().filter(|x| x.package == "lodash").count(), 5);
        let m = f.iter().find(|x| x.package == "minimist").unwrap();
        assert_eq!(m.severity, Severity::Critical);
        assert_eq!(m.fix_hint.as_deref(), Some("instalar minimist@1.2.8"));
    }

    #[test]
    fn npm_error_is_reported() {
        let json = r#"{"error": {"code": "ENOLOCK", "summary": "This command requires an existing lockfile."}}"#;
        assert!(npm(json, "package.json").unwrap_err().to_string().contains("lockfile"));
    }

    #[test]
    fn parses_pnpm_and_yarn() {
        let adv = r#"{"module_name":"minimist","severity":"moderate","title":"Prototype Pollution",
            "url":"https://github.com/advisories/GHSA-vh95-rmgr-6w4m","vulnerable_versions":"<1.2.6",
            "patched_versions":">=1.2.6","github_advisory_id":"GHSA-vh95-rmgr-6w4m",
            "findings":[{"version":"1.2.5","paths":["a>minimist"]}],"cves":["CVE-2021-44906"]}"#;
        let pnpm_json = format!(r#"{{"advisories": {{"1179": {adv}}}, "metadata": {{}}}}"#);
        let f = pnpm(&pnpm_json, "pnpm-lock.yaml").unwrap();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].installed.as_deref(), Some("1.2.5"));
        assert_eq!(f[0].fixed_versions, vec![">=1.2.6"]);
        assert_eq!(f[0].severity, Severity::Moderate);

        // NDJSON: cada advisory precisa caber numa linha.
        let adv = serde_json::from_str::<Value>(adv).unwrap().to_string();
        let ndjson = format!(
            "{{\"type\":\"auditAdvisory\",\"data\":{{\"resolution\":{{}},\"advisory\":{adv}}}}}\n\
             {{\"type\":\"auditAdvisory\",\"data\":{{\"resolution\":{{}},\"advisory\":{adv}}}}}\n\
             {{\"type\":\"auditSummary\",\"data\":{{}}}}"
        );
        assert_eq!(yarn_classic(&ndjson, "yarn.lock").unwrap().len(), 1);
    }

    #[test]
    fn parses_cargo_audit() {
        let json = r#"{"vulnerabilities":{"found":true,"count":1,"list":[{
            "advisory":{"id":"RUSTSEC-2023-0071","package":"rsa","title":"Marvin Attack",
                        "url":"https://github.com/RustCrypto/RSA/issues/19","aliases":["CVE-2023-49092"],
                        "cvss":"CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:H/I:N/A:N"},
            "versions":{"patched":[],"unaffected":[]},
            "package":{"name":"rsa","version":"0.9.6"}}]}}"#;
        let f = cargo(json, "Cargo.lock").unwrap();
        assert_eq!(f[0].id, "RUSTSEC-2023-0071");
        assert_eq!(f[0].installed.as_deref(), Some("0.9.6"));
        assert_eq!(f[0].severity, Severity::Moderate);
    }

    #[test]
    fn parses_pip_audit_both_formats() {
        let new = r#"{"dependencies":[{"name":"flask","version":"0.5","vulns":[
            {"id":"PYSEC-2019-179","fix_versions":["1.0"],"aliases":["CVE-2019-1010083"],"description":"DoS"}]},
            {"name":"ok","version":"1.0","vulns":[]}],"fixes":[]}"#;
        let old = r#"[{"name":"flask","version":"0.5","vulns":[{"id":"PYSEC-2019-179","fix_versions":["1.0"]}]}]"#;
        assert_eq!(pip_audit(new, "requirements.txt").unwrap()[0].fixed_versions, vec!["1.0"]);
        assert_eq!(pip_audit(old, "requirements.txt").unwrap().len(), 1);
    }

    #[test]
    fn parses_govulncheck_stream() {
        let stream = r#"{"config":{"protocol_version":"v1.0.0"}}
{
  "osv": {"id": "GO-2023-1840", "summary": "Unsafe behavior in setuid/setgid binaries", "aliases": ["CVE-2023-29403"]}
}
{"finding":{"osv":"GO-2023-1840","fixed_version":"v1.20.5","trace":[{"module":"stdlib","version":"v1.20.1"}]}}
{"finding":{"osv":"GO-2023-1840","fixed_version":"v1.20.5","trace":[{"module":"stdlib","version":"v1.20.1","package":"runtime","function":"main"}]}}
{"osv": {"id": "GO-2022-0001", "summary": "unreachable"}}
{"finding":{"osv":"GO-2022-0001","fixed_version":"v0.3.8","trace":[{"module":"golang.org/x/text","version":"v0.3.7"}]}}"#;
        let f = govulncheck(stream, "go.mod", false).unwrap();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].package, "stdlib");
        assert_eq!(f[0].fixed_versions, vec!["v1.20.5"]);
        assert_eq!(govulncheck(stream, "go.mod", true).unwrap().len(), 2);
    }

    #[test]
    fn parses_osv_scanner() {
        let json = r#"{"results":[{"source":{"path":"/w/poetry.lock","type":"lockfile"},"packages":[{
            "package":{"name":"jinja2","version":"2.4.1","ecosystem":"PyPI"},
            "vulnerabilities":[
              {"id":"GHSA-462w-v97r-4m45","summary":"Jinja2 sandbox escape","aliases":["CVE-2019-10906"],
               "affected":[{"package":{"name":"jinja2","ecosystem":"PyPI"},
                 "ranges":[{"type":"ECOSYSTEM","events":[{"introduced":"0"},{"fixed":"2.10.1"}]}]}]},
              {"id":"PYSEC-2019-217","summary":"dup"}],
            "groups":[{"ids":["GHSA-462w-v97r-4m45","PYSEC-2019-217"],"max_severity":"8.6"}]}]}]}"#;
        let f = osv_scanner(json).unwrap();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].severity, Severity::High);
        assert_eq!(f[0].fixed_versions, vec!["2.10.1"]);
        assert!(f[0].aliases.contains(&"PYSEC-2019-217".to_string()));
        assert_eq!(f[0].manifest, "/w/poetry.lock");
    }
}
