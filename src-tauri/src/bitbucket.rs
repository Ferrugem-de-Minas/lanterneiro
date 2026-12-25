//! Bitbucket Cloud. Não há CLI oficial como `gh` e `glab`, então o app fala
//! direto com a API, com um token que fica no cofre de senhas do sistema.

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};

use crate::providers::{place, text, tidy, PrChecks, PrComment, PrInfo, PrRequest, PrState};

const API: &str = "https://api.bitbucket.org/2.0";
/// Páginas de 100 itens; um PR com mais que isto não cabe numa revisão.
const MAX_PAGES: usize = 5;

pub const TOKEN_HINT: &str = "crie um token de API com escopos em https://id.atlassian.com/manage-profile/security/api-tokens, para o Bitbucket, com read:repository, read:pullrequest e write:pullrequest";

/// O cofre do sistema trava a thread enquanto responde (e pode pedir a senha dele).
async fn vault<T: Send + 'static>(f: impl FnOnce(keyring::Entry) -> keyring::Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(move || f(keyring::Entry::new("lanterneiro", "bitbucket-token")?))
        .await?
        .context("não foi possível usar o cofre de senhas do sistema (no Linux, ative o GNOME Keyring ou o KWallet)")
}

pub async fn token() -> Result<Option<String>> {
    vault(|e| match e.get_password() {
        Err(keyring::Error::NoEntry) => Ok(None),
        other => other.map(Some),
    })
    .await
}

/// Confere o token no Bitbucket e guarda. `None` apaga o que houver.
pub async fn set_token(token: Option<String>) -> Result<()> {
    let Some(token) = token.map(|t| t.trim().to_string()) else {
        return vault(|e| match e.delete_credential() {
            Err(keyring::Error::NoEntry) => Ok(()),
            other => other,
        })
        .await;
    };
    if token.is_empty() || token.chars().any(char::is_whitespace) {
        bail!("cole o token inteiro, sem espaços");
    }
    Client::new(API, token.clone())?.check_token().await?;
    vault(move |e| e.set_password(&token)).await
}

pub async fn client() -> Result<Client> {
    let token = token().await?.ok_or_else(|| anyhow!("salve o token do Bitbucket nas configurações"))?;
    Client::new(API, token)
}

/// `workspace/repositorio` do endereço do remote.
pub fn project_of(remote: &str) -> Option<String> {
    let remote = remote.trim();
    let path = match remote.split_once("://") {
        Some((_, rest)) => rest.split_once('/')?.1,
        None => remote.split_once(':')?.1,
    };
    let path = path.trim_matches('/').trim_end_matches(".git");
    let (workspace, repo) = path.split_once('/')?;
    let valid = |s: &str| !s.is_empty() && !s.starts_with('.') && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    (valid(workspace) && valid(repo)).then(|| path.to_string())
}

pub struct Client {
    http: reqwest::Client,
    api: String,
    token: String,
}

impl Client {
    pub fn new(api: &str, token: String) -> Result<Self> {
        let http = reqwest::Client::builder().user_agent("lanterneiro").timeout(Duration::from_secs(60)).build()?;
        Ok(Self { http, api: api.to_string(), token })
    }

    async fn send(&self, method: reqwest::Method, url: &str, body: Option<&Value>) -> Result<reqwest::Response> {
        // O token só vai para a API, mesmo que uma resposta aponte para outro lugar.
        if !url.starts_with(&format!("{}/", self.api)) {
            bail!("o Bitbucket respondeu com um endereço inesperado");
        }
        let mut req = self.http.request(method, url);
        if !self.token.is_empty() {
            req = req.bearer_auth(&self.token);
        }
        if let Some(b) = body {
            req = req.json(b);
        }
        let res = req.send().await.context("sem resposta do Bitbucket")?;
        let status = res.status();
        if status.is_success() {
            return Ok(res);
        }
        let body = res.text().await.unwrap_or_default();
        bail!("{}", explain(status.as_u16(), &body))
    }

    async fn call(&self, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<Value> {
        let res = self.send(method, &format!("{}/{path}", self.api), body).await?;
        res.json().await.context("resposta inesperada do Bitbucket")
    }

    async fn get(&self, path: &str) -> Result<Value> {
        self.call(reqwest::Method::GET, path, None).await
    }

    async fn list(&self, path: &str) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        let mut next = Some(format!("{}/{path}?pagelen=100", self.api));
        for _ in 0..MAX_PAGES {
            let Some(url) = next.take() else { break };
            let mut page: Value = self.send(reqwest::Method::GET, &url, None).await?.json().await.context("resposta inesperada do Bitbucket")?;
            if let Value::Array(values) = page["values"].take() {
                out.extend(values);
            }
            next = page["next"].as_str().map(String::from);
        }
        Ok(out)
    }

    /// Um token sem o escopo de ler o usuário também é válido: aí a resposta é 403.
    async fn check_token(&self) -> Result<()> {
        let url = format!("{}/user", self.api);
        let res = self.http.get(url).bearer_auth(&self.token).send().await.context("sem resposta do Bitbucket")?;
        match res.status().as_u16() {
            200 | 403 => Ok(()),
            401 => bail!("o Bitbucket não aceitou este token; {TOKEN_HINT}"),
            s => bail!("o Bitbucket respondeu {s}; tente de novo"),
        }
    }

    pub async fn create(&self, project: &str, req: &PrRequest<'_>) -> Result<String> {
        let body = json!({
            "title": req.title,
            "description": req.body,
            "source": { "branch": { "name": req.head } },
            "destination": { "branch": { "name": req.base } },
            "close_source_branch": true,
            "draft": req.draft,
        });
        let pr = self.call(reqwest::Method::POST, &format!("repositories/{project}/pullrequests"), Some(&body)).await?;
        let url = text(&pr, "/links/html/href");
        if !url.starts_with("https://") {
            bail!("o Bitbucket não informou o endereço do PR");
        }
        Ok(url)
    }

    pub async fn state(&self, project: &str, number: u64) -> Result<PrState> {
        parse_state(&self.get(&format!("repositories/{project}/pullrequests/{number}")).await?)
    }

    pub async fn mark_ready(&self, project: &str, number: u64) -> Result<()> {
        let path = format!("repositories/{project}/pullrequests/{number}");
        let pr = self.get(&path).await?;
        // O PUT troca o PR inteiro: sem os outros campos, eles se perderiam.
        let reviewers: Vec<Value> = pr["reviewers"].as_array().into_iter().flatten().map(|r| json!({ "uuid": r["uuid"] })).collect();
        let body = json!({
            "title": pr["title"],
            "description": pr["description"],
            "destination": { "branch": { "name": pr.pointer("/destination/branch/name") } },
            "close_source_branch": pr["close_source_branch"],
            "reviewers": reviewers,
            "draft": false,
        });
        self.call(reqwest::Method::PUT, &path, Some(&body)).await?;
        Ok(())
    }

    pub async fn info(&self, project: &str, number: u64) -> Result<PrInfo> {
        let base = format!("repositories/{project}/pullrequests/{number}");
        let (statuses, comments, mergeable) = (format!("{base}/statuses"), format!("{base}/comments"), format!("{base}/mergeability/checks"));
        let (pr, statuses, comments, checks) = tokio::join!(self.get(&base), self.list(&statuses), self.list(&comments), self.get(&mergeable));
        // Sem estes a revisão ainda é possível; o motivo fica no log do app.
        let comments = comments.unwrap_or_else(|e| {
            log::warn!("não foi possível ler os comentários do PR: {e:#}");
            Vec::new()
        });
        let checks = checks.unwrap_or_else(|e| {
            log::warn!("não foi possível saber se o PR pode ser juntado: {e:#}");
            Value::Null
        });
        info(&pr?, &statuses?, &comments, &checks)
    }

    /// A API não aceita "só se o commit for este", então a conferência é feita
    /// logo antes. Se a branch mudar durante a junção, o Bitbucket recusa.
    pub async fn merge(&self, project: &str, number: u64, head: &str) -> Result<()> {
        let path = format!("repositories/{project}/pullrequests/{number}");
        let pr = self.get(&path).await?;
        let now = text(&pr, "/source/commit/hash");
        if now.is_empty() || !(now.starts_with(head) || head.starts_with(&now)) {
            bail!("chegou código novo neste PR; veja as mudanças de novo antes de aprovar");
        }
        let mut body = json!({ "type": "pullrequest", "close_source_branch": true });
        // O padrão da API é sempre `merge_commit`, e não o que o repositório escolheu.
        let branch = text(&pr, "/destination/branch/name").replace('%', "%25").replace('/', "%2F").replace('#', "%23").replace('?', "%3F");
        match self.get(&format!("repositories/{project}/refs/branches/{branch}")).await {
            Ok(b) if b["default_merge_strategy"].is_string() => body["merge_strategy"] = b["default_merge_strategy"].clone(),
            Ok(_) => {}
            Err(e) => log::warn!("não foi possível ler como o repositório junta PRs: {e:#}"),
        }
        let url = format!("{}/{path}/merge", self.api);
        let res = self.send(reqwest::Method::POST, &url, Some(&body)).await?;
        if res.status().as_u16() != 202 {
            return Ok(());
        }
        // Demorou, ou entrou numa fila de junção: acompanha por um tempo.
        let Some(task) = res.headers().get("location").and_then(|l| l.to_str().ok()).map(String::from) else { return Ok(()) };
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_secs(if cfg!(test) { 0 } else { 2 })).await;
            let v: Value = self.send(reqwest::Method::GET, &task, None).await?.json().await?;
            match text(&v, "/task_status").as_str() {
                "SUCCESS" => return Ok(()),
                _ if v.get("error").is_some() => bail!("{}", text(&v, "/error/message")),
                _ => {}
            }
        }
        Ok(())
    }
}

fn explain(status: u16, body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    let mut message = text(&v, "/error/message");
    if let Some(fields) = v.pointer("/error/fields").and_then(|f| f.as_object()) {
        for (k, why) in fields {
            let why = why.as_str().map(String::from).unwrap_or_else(|| why.to_string());
            message += &format!("\n{k}: {why}");
        }
    }
    let hint = match status {
        401 => format!("o token do Bitbucket é inválido ou venceu; {TOKEN_HINT}"),
        403 => format!("falta permissão no token do Bitbucket; {TOKEN_HINT}"),
        404 => "o Bitbucket não encontrou o repositório ou o PR, ou o token não tem acesso a ele".into(),
        s => format!("o Bitbucket respondeu {s}"),
    };
    if message.is_empty() { hint } else { format!("{hint}\n{message}") }
}

fn parse_state(pr: &Value) -> Result<PrState> {
    match text(pr, "/state").as_str() {
        "OPEN" => Ok(PrState::Open),
        "MERGED" => Ok(PrState::Merged),
        "DECLINED" | "SUPERSEDED" => Ok(PrState::Closed),
        other => bail!("estado de PR desconhecido: {other}"),
    }
}

fn info(pr: &Value, statuses: &[Value], comments: &[Value], mergeable: &Value) -> Result<PrInfo> {
    let draft = pr["draft"].as_bool().unwrap_or_default();
    let rules = mergeable["values"].as_array().map(Vec::as_slice).unwrap_or_default();
    let git = rules.iter().find(|r| r["type"] == "git_mergeability_check");
    let git_is = |k: &str, v: &str| git.is_some_and(|g| g[k] == v);
    let merge = if git_is("reason", "conflicts") || git_is("reason", "merge_impossible") {
        "conflict"
    } else if !draft && rules.iter().any(|r| r["blocking"] == true) {
        // Rascunho também bloqueia, mas tem aviso próprio.
        "blocked"
    } else if git_is("status", "PASSED") {
        "clean"
    } else {
        "unknown"
    };
    let mut checks = PrChecks::default();
    for s in statuses {
        match text(s, "/state").as_str() {
            "SUCCESSFUL" => checks.passed += 1,
            "FAILED" | "STOPPED" => {
                let name = text(s, "/name");
                checks.failed.push(if name.is_empty() { text(s, "/key") } else { name });
            }
            _ => checks.running += 1,
        }
    }
    let comments = comments
        .iter()
        // `resolution` existe, mesmo vazia, quando a conversa foi resolvida.
        .filter(|c| c["deleted"] != true && c["pending"] != true && c["resolution"].is_null())
        .map(|c| PrComment {
            id: c["id"].as_i64().map(|i| i.to_string()).unwrap_or_default(),
            author: text(c, "/user/display_name"),
            body: text(c, "/content/raw"),
            place: place(&text(c, "/inline/path"), c.pointer("/inline/to").and_then(Value::as_i64).or_else(|| c.pointer("/inline/from")?.as_i64())),
            url: text(c, "/links/html/href"),
            created_at: text(c, "/created_on"),
        })
        .collect();
    Ok(PrInfo {
        state: parse_state(pr)?,
        draft,
        head: text(pr, "/source/commit/hash"),
        base: text(pr, "/destination/branch/name"),
        merge,
        checks,
        comments: tidy(comments),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    type Seen = Arc<Mutex<Vec<(String, Value)>>>;

    /// Um Bitbucket de mentira: responde pela primeira rota que combina.
    async fn fake(routes: Vec<(&'static str, u16, Value)>) -> (Client, Seen) {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}/2.0", server.local_addr().unwrap());
        let (seen, own) = (Seen::default(), api.clone());
        let out = seen.clone();
        tokio::spawn(async move {
            loop {
                let (mut s, _) = server.accept().await.unwrap();
                let mut raw = Vec::new();
                let (head, body) = loop {
                    let mut buf = [0; 4096];
                    let n = s.read(&mut buf).await.unwrap();
                    raw.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&raw).into_owned();
                    if let Some((h, b)) = text.split_once("\r\n\r\n") {
                        let size = h.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|n| n.trim().parse::<usize>().unwrap()));
                        if b.len() >= size.unwrap_or(0) {
                            break (h.to_string(), b.to_string());
                        }
                    }
                    assert!(n > 0, "pedido incompleto");
                };
                assert!(head.to_lowercase().contains("authorization: bearer tok"), "{head}");
                let line = head.lines().next().unwrap().trim_end_matches(" HTTP/1.1").to_string();
                seen.lock().unwrap().push((line.clone(), serde_json::from_str(&body).unwrap_or_default()));
                let (_, status, reply) = routes.iter().find(|(r, _, _)| line == *r).unwrap_or_else(|| panic!("rota inesperada: {line}"));
                let reply = reply.to_string().replace("{api}", &own);
                let _ = s
                    .write_all(format!("HTTP/1.1 {status} X\r\nlocation: {own}/task\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}", reply.len()).as_bytes())
                    .await;
            }
        });
        (Client::new(&api, "tok".into()).unwrap(), out)
    }

    fn pr() -> Value {
        json!({"state":"OPEN","draft":false,"title":"T","description":"D","close_source_branch":true,"reviewers":[{"uuid":"{u}","nickname":"bia"}],
            "source":{"commit":{"hash":"8fed7cae6e35"}},"destination":{"branch":{"name":"release/1"}},"links":{"html":{"href":"https://bitbucket.org/w/r/pull-requests/7"}}})
    }

    #[tokio::test]
    async fn opens_and_readies_a_pr() {
        let (c, seen) = fake(vec![
            ("POST /2.0/repositories/w/r/pullrequests", 201, pr()),
            ("GET /2.0/repositories/w/r/pullrequests/7", 200, pr()),
            ("PUT /2.0/repositories/w/r/pullrequests/7", 200, pr()),
        ])
        .await;
        let req = PrRequest { base: "main", head: "ai/x", title: "T", body: "D", draft: true };
        assert_eq!(c.create("w/r", &req).await.unwrap(), "https://bitbucket.org/w/r/pull-requests/7");
        c.mark_ready("w/r", 7).await.unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!((&seen[0].1["draft"], &seen[0].1["source"]["branch"]["name"]), (&json!(true), &json!("ai/x")));
        let put = &seen[2].1;
        assert_eq!((&put["draft"], &put["description"], &put["reviewers"]), (&json!(false), &json!("D"), &json!([{"uuid":"{u}"}])));
    }

    #[tokio::test]
    async fn merges_only_the_reviewed_commit_the_way_the_repo_wants() {
        let (c, seen) = fake(vec![
            ("GET /2.0/repositories/w/r/pullrequests/7", 200, pr()),
            ("GET /2.0/repositories/w/r/refs/branches/release%2F1", 200, json!({"default_merge_strategy":"squash"})),
            ("POST /2.0/repositories/w/r/pullrequests/7/merge", 202, json!({})),
            ("GET /2.0/task", 200, json!({"task_status":"SUCCESS"})),
        ])
        .await;
        assert!(c.merge("w/r", 7, "aaaaaaaaaaaa").await.is_err());
        assert_eq!(seen.lock().unwrap().len(), 1, "não chega a juntar");
        c.merge("w/r", 7, "8fed7cae6e35").await.unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!((&seen[3].1["merge_strategy"], seen[4].0.as_str()), (&json!("squash"), "GET /2.0/task"));
    }

    #[tokio::test]
    async fn follows_pages_and_explains_errors() {
        let (c, _) = fake(vec![
            ("GET /2.0/a?pagelen=100", 200, json!({"values":[1],"next":"{api}/b?page=2"})),
            ("GET /2.0/b?page=2", 200, json!({"values":[2],"next":"https://evil.example.com/2.0/c"})),
            ("GET /2.0/d", 403, json!({"error":{"message":"scope","fields":{"title":["muito longo"]}}})),
        ])
        .await;
        let e = c.list("a").await.unwrap_err().to_string();
        assert!(e.contains("inesperado"), "o token não pode ir para outro host: {e}");
        let e = c.get("d").await.unwrap_err().to_string();
        assert!(e.contains("write:pullrequest") && e.contains("muito longo"), "{e}");
    }

    #[test]
    fn review_info() {
        let statuses = [json!({"state":"SUCCESSFUL"}), json!({"state":"FAILED","name":"testes"}), json!({"state":"INPROGRESS"})];
        let comments = [
            json!({"id":2,"content":{"raw":"e se for nulo?"},"user":{"display_name":"Bia"},"inline":{"path":"a.rs","to":null,"from":3},"created_on":"2026-01-02"}),
            json!({"id":1,"content":{"raw":"ok"},"user":{"display_name":"Ana"},"created_on":"2026-01-01"}),
            json!({"id":3,"content":{"raw":""},"deleted":true}),
            json!({"id":4,"content":{"raw":"feito"},"resolution":{"type":"comment_resolution"}}),
        ];
        let git = |reason: &str| json!({"type":"git_mergeability_check","status":if reason == "clean" { "PASSED" } else { "FAILED" },"reason":reason,"blocking":reason != "clean"});
        let rule = json!({"type":"standard_merge_check","blocking":true});
        let i = info(&pr(), &statuses, &comments, &json!({"values":[git("clean")]})).unwrap();
        assert_eq!((i.merge, i.head.as_str(), i.base.as_str()), ("clean", "8fed7cae6e35", "release/1"));
        assert_eq!(i.checks, PrChecks { passed: 1, running: 1, failed: vec!["testes".into()] });
        assert_eq!(i.comments.iter().map(|c| c.author.as_str()).collect::<Vec<_>>(), ["Ana", "Bia"]);
        assert_eq!(i.comments[1].place.as_deref(), Some("a.rs:3"));
        let merge = |v: Value| info(&pr(), &[], &[], &v).unwrap().merge;
        assert_eq!([merge(json!({"values":[git("conflicts"), rule]})), merge(json!({"values":[git("clean"), rule]})), merge(Value::Null)], ["conflict", "blocked", "unknown"]);
        assert_eq!(parse_state(&json!({"state":"DECLINED"})).unwrap(), PrState::Closed);
    }

    #[test]
    fn project_from_remote() {
        for url in ["git@bitbucket.org:w/r.git", "https://ana@bitbucket.org/w/r.git", "https://bitbucket.org/w/r/", "ssh://git@altssh.bitbucket.org:443/w/r.git"] {
            assert_eq!(project_of(url).as_deref(), Some("w/r"), "{url}");
        }
        assert_eq!(project_of("https://bitbucket.org/w"), None);
        assert_eq!(project_of("https://bitbucket.org/w/../user"), None);
    }

    /// Só leitura, num PR público: `cargo test real_bitbucket -- --ignored`.
    #[tokio::test]
    #[ignore = "consulta o Bitbucket"]
    async fn real_bitbucket() {
        let c = Client::new(API, String::new()).unwrap();
        let i = c.info("atlassian/aui", 5513).await.unwrap();
        println!("{:?} {} {} {} {:?} {}", i.state, i.merge, i.head, i.base, i.checks, i.comments.len());
        assert_eq!((i.base.as_str(), i.head.len()), ("master", 12));
        assert!(i.checks.passed + i.checks.running + i.checks.failed.len() > 0);
    }
}
