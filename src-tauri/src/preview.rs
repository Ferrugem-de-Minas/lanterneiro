//! Ver o resultado de um pedido funcionando: abre a versão nova (a branch do
//! pedido) e a atual (de onde ela saiu) em cópias separadas do projeto, e tira
//! uma imagem de cada para comparar.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;

use crate::db::Db;
use crate::events::{tail_lines, Events, EV_JOB_MESSAGE, EV_PREVIEW};
use crate::git;
use crate::models::{Job, JobStatus, Repo};
use crate::process::{self, CmdSpec};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Version {
    Before,
    After,
}

impl Version {
    pub fn as_str(&self) -> &'static str {
        match self {
            Version::Before => "before",
            Version::After => "after",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    /// Comando rodando, ainda sem um endereço que responda.
    Starting,
    Ready,
    /// Terminou sozinho, sem erro (um programa de linha de comando, por exemplo).
    Done,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub status: RunStatus,
    pub url: Option<String>,
    pub output: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub job_id: i64,
    pub before: Option<Run>,
    pub after: Option<Run>,
    /// Tirando as imagens de antes e depois.
    pub capturing: bool,
    /// Por que não há imagens.
    pub note: Option<String>,
}

#[derive(Default)]
struct Inner {
    views: HashMap<i64, Preview>,
    running: HashMap<(i64, Version), CancellationToken>,
    /// Grupos de processos ainda vivos, pelo pid de quem abriu cada um.
    alive: HashSet<u32>,
    captures: HashMap<i64, CancellationToken>,
}

#[derive(Clone)]
pub struct Previews {
    db: Db,
    events: Events,
    dir: PathBuf,
    attachments: PathBuf,
    inner: Arc<Mutex<Inner>>,
    /// Uma captura por vez: cada uma sobe o projeto duas vezes.
    capture: Arc<tokio::sync::Mutex<()>>,
}

const OUTPUT_LINES: usize = 200;
const READY_TIMEOUT: Duration = Duration::from_secs(10 * 60);

impl Previews {
    pub fn new(db: Db, events: Events, dir: PathBuf, attachments: PathBuf) -> Self {
        Self { db, events, dir, attachments, inner: Default::default(), capture: Default::default() }
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn get(&self, job: i64) -> Preview {
        self.inner().views.get(&job).cloned().unwrap_or(Preview { job_id: job, ..Default::default() })
    }

    fn change(&self, job: i64, f: impl FnOnce(&mut Preview)) {
        let view = {
            let mut inner = self.inner();
            let v = inner.views.entry(job).or_insert_with(|| Preview { job_id: job, ..Default::default() });
            f(v);
            v.clone()
        };
        self.events.emit(EV_PREVIEW, view);
    }

    fn set_run(&self, job: i64, version: Version, f: impl FnOnce(&mut Option<Run>)) {
        self.change(job, |p| {
            f(match version {
                Version::Before => &mut p.before,
                Version::After => &mut p.after,
            })
        });
    }

    fn worktree(&self, job: i64, version: Version) -> PathBuf {
        self.dir.join(format!("{job}-{}", version.as_str()))
    }

    /// Commit de cada versão: a ponta do pedido no servidor e de onde ele saiu.
    async fn commit(&self, repo: &Path, job: &Job, version: Version) -> Result<String> {
        let (Some(branch), Some(base)) = (&job.branch, &job.base_branch) else { bail!("este pedido ainda não tem código") };
        if !matches!(job.status, JobStatus::PrOpen | JobStatus::Pushed) {
            bail!("a prévia fica disponível quando o pedido está pronto para revisar");
        }
        // Alguém pode ter enviado algo para a branch depois do Lanterneiro.
        let refspec = format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
        git::git(None, repo, &["fetch", "origin", &refspec]).await.context("buscando a versão do pedido")?;
        let new = format!("origin/{branch}");
        match version {
            Version::After => git::rev(repo, &new).await,
            Version::Before => git::merge_base(repo, &format!("origin/{base}"), &new).await,
        }
        .context("a branch do pedido não está mais no servidor")
    }

    /// Abre uma versão. Devolve assim que o comando começa; o resto chega por evento.
    pub async fn start(&self, job_id: i64, version: Version) -> Result<()> {
        let job = self.db.get_job(job_id)?;
        let repo = self.db.get_repo(job.repo_id)?;
        let Some(command) = repo.run_command.clone() else { bail!("diga primeiro como abrir este projeto") };
        let token = {
            let mut inner = self.inner();
            if inner.running.contains_key(&(job_id, version)) {
                return Ok(());
            }
            let token = CancellationToken::new();
            inner.running.insert((job_id, version), token.clone());
            token
        };
        self.set_run(job_id, version, |r| *r = Some(Run { status: RunStatus::Starting, url: None, output: "Preparando uma cópia do projeto".into() }));
        let res = async {
            let path = PathBuf::from(&repo.path);
            let commit = self.commit(&path, &job, version).await?;
            self.forget_others(&path, job_id).await;
            let wt = self.worktree(job_id, version);
            git::checkout_detached(&path, &wt, &commit).await?;
            copy_files(&repo, &path, &wt).await?;
            if token.is_cancelled() {
                return Ok(());
            }
            self.spawn(job_id, version, &command, &wt, token.clone())
        }
        .await;
        if res.is_err() || token.is_cancelled() {
            self.inner().running.remove(&(job_id, version));
            self.set_run(job_id, version, |r| *r = None);
        }
        res
    }

    fn spawn(&self, job: i64, version: Version, command: &str, cwd: &Path, token: CancellationToken) -> Result<()> {
        let spec = process::shell_spec(command, cwd);
        let port = free_port()?;
        let busy = listening_ports();
        let mut cmd = tokio::process::Command::new(process::resolve_program(&spec.program).context("shell não encontrado")?);
        cmd.args(&spec.args)
            .current_dir(cwd)
            // Entrada aberta: muitos servidores de desenvolvimento param quando ela fecha.
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .env("PORT", port.to_string())
            .env("BROWSER", "none")
            .env("NO_COLOR", "1")
            .env("GIT_TERMINAL_PROMPT", "0");
        #[cfg(unix)]
        cmd.process_group(0);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = cmd.spawn().context("abrindo o projeto")?;
        let output = Arc::new(Mutex::new(format!("$ {command}\n")));
        for stream in [
            child.stdout.take().map(|s| Box::new(s) as Box<dyn AsyncRead + Unpin + Send>),
            child.stderr.take().map(|s| Box::new(s) as Box<dyn AsyncRead + Unpin + Send>),
        ]
        .into_iter()
        .flatten()
        {
            tokio::spawn(collect(stream, output.clone()));
        }
        let group = child.id().context("o comando terminou antes de começar")?;
        self.inner().alive.insert(group);

        let me = self.clone();
        tokio::spawn(async move {
            let _stdin = child.stdin.take();
            let text = || output.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let started = Instant::now();
            let mut url: Option<String> = None;
            let mut shown = String::new();
            let status = loop {
                tokio::select! {
                    s = child.wait() => break s.ok(),
                    _ = token.cancelled() => {
                        process::kill_tree(child.id(), &mut child).await;
                        break None;
                    }
                    _ = tokio::time::sleep(Duration::from_millis(500)) => {
                        let now = text();
                        if url.is_none() && started.elapsed() < READY_TIMEOUT {
                            url = tokio::select! {
                                u = find_page(&now, port, &busy, started.elapsed()) => u,
                                _ = token.cancelled() => None,
                            };
                        }
                        let ready = url.is_some();
                        if now != shown || ready != me.get(job).run(version).is_some_and(|r| r.status == RunStatus::Ready) {
                            shown = now.clone();
                            let url = url.clone();
                            me.set_run(job, version, |r| *r = Some(Run { status: if ready { RunStatus::Ready } else { RunStatus::Starting }, url, output: now }));
                        }
                    }
                }
            };
            // Filhos que o comando deixou para trás (npm → node) morrem junto.
            #[cfg(unix)]
            if status.is_some() {
                unsafe { libc::kill(-(group as i32), libc::SIGKILL) };
            }
            let stopped = token.is_cancelled();
            {
                let mut inner = me.inner();
                inner.running.remove(&(job, version));
                inner.alive.remove(&group);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            me.set_run(job, version, |r| {
                *r = (!stopped).then(|| Run {
                    status: if status.is_some_and(|s| s.success()) { RunStatus::Done } else { RunStatus::Failed },
                    url: None,
                    output: text(),
                })
            });
            me.close_window(job, version);
        });
        Ok(())
    }

    pub fn stop(&self, job: i64, version: Version) {
        if let Some(t) = self.inner().running.get(&(job, version)) {
            t.cancel();
        }
    }

    /// Para tudo de um pedido (nova rodada, PR aceito, pedido apagado).
    pub fn stop_job(&self, job: i64) {
        let inner = self.inner();
        if let Some(t) = inner.captures.get(&job) {
            t.cancel();
        }
        for v in [Version::Before, Version::After] {
            if let Some(t) = inner.running.get(&(job, v)) {
                t.cancel();
            }
        }
    }

    pub async fn shutdown(&self) {
        {
            let inner = self.inner();
            inner.captures.values().chain(inner.running.values()).for_each(|t| t.cancel());
        }
        for _ in 0..30 {
            if self.inner().alive.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Para a saída imediata do app (reiniciar para atualizar): nada fica para trás.
    pub fn kill_now(&self) {
        for pid in self.inner().alive.drain() {
            #[cfg(unix)]
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
            #[cfg(windows)]
            let _ = std::process::Command::new("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).status();
        }
    }

    /// Cópias com dependências instaladas ocupam espaço: só as do último pedido ficam.
    async fn forget_others(&self, repo: &Path, job: i64) {
        let busy: HashSet<i64> = self.inner().running.keys().map(|(j, _)| *j).chain([job]).collect();
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let owner = name.split('-').next().and_then(|n| n.parse::<i64>().ok());
            if owner.is_some_and(|o| !busy.contains(&o)) {
                git::remove_worktree(None, repo, &entry.path(), None).await;
            }
        }
    }

    /// Apaga as cópias de um pedido que acabou.
    pub async fn clean(&self, repo: &Path, job: i64) {
        self.stop_job(job);
        for v in [Version::Before, Version::After] {
            for _ in 0..50 {
                if !self.inner().running.contains_key(&(job, v)) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let wt = self.worktree(job, v);
            if wt.exists() {
                git::remove_worktree(None, repo, &wt, None).await;
            }
        }
        self.inner().views.remove(&job);
    }

    /// Espera a versão responder; `None` se ela não tem uma página para mostrar.
    async fn wait_ready(&self, job: i64, version: Version, stop: &CancellationToken) -> Result<Option<String>> {
        let started = Instant::now();
        loop {
            match self.get(job).run(version) {
                Some(Run { status: RunStatus::Ready, url, .. }) => return Ok(url),
                Some(Run { status: RunStatus::Done, .. }) => return Ok(None),
                Some(Run { status: RunStatus::Failed, output, .. }) => bail!("o projeto não abriu:\n{}", tail_lines(output.trim(), 12)),
                Some(_) if started.elapsed() > READY_TIMEOUT => return Ok(None),
                Some(_) => {}
                None => bail!("prévia interrompida"),
            }
            tokio::select! {
                _ = stop.cancelled() => bail!("prévia interrompida"),
                _ = tokio::time::sleep(Duration::from_millis(400)) => {}
            }
        }
    }

    /// Imagem da página nas duas versões, guardada na conversa do pedido.
    pub async fn capture(&self, job_id: i64) -> Result<()> {
        let stop = CancellationToken::new();
        {
            let mut inner = self.inner();
            if inner.captures.contains_key(&job_id) {
                return Ok(());
            }
            inner.captures.insert(job_id, stop.clone());
        }
        self.change(job_id, |p| (p.capturing, p.note) = (true, None));
        let res = {
            let _one = self.capture.lock().await;
            if stop.is_cancelled() { Ok(()) } else { self.take(job_id, &stop).await }
        };
        self.inner().captures.remove(&job_id);
        let note = res.as_ref().err().filter(|_| !stop.is_cancelled()).map(|e| format!("{e:#}"));
        if let Some(n) = &note {
            let _ = self.db.append_log(job_id, "warn", &format!("Imagens de antes e depois: {n}"));
        }
        self.change(job_id, |p| (p.capturing, p.note) = (false, note));
        Ok(())
    }

    async fn take(&self, job_id: i64, stop: &CancellationToken) -> Result<()> {
        let Some(browser) = browser() else { bail!("instale o Google Chrome, o Chromium ou o Edge para ter as imagens de antes e depois") };
        let job = self.db.get_job(job_id)?;
        let path = job.preview_path.clone().unwrap_or_else(|| "/".into());
        let repo = PathBuf::from(&self.db.get_repo(job.repo_id)?.path);
        let commit = self.commit(&repo, &job, Version::After).await?;
        std::fs::create_dir_all(&self.attachments)?;
        let mut images = Vec::new();
        for version in [Version::Before, Version::After] {
            let already = self.inner().running.contains_key(&(job_id, version));
            self.start(job_id, version).await?;
            let shot = async {
                let Some(url) = self.wait_ready(job_id, version, stop).await? else {
                    bail!("o comando não abriu uma página, então não há imagem para comparar")
                };
                let file = self.attachments.join(format!("preview-{job_id}-{}-{}.png", chrono::Utc::now().timestamp_millis(), version.as_str()));
                screenshot(&browser, &page_url(&url, &path), &file).await?;
                Ok(file)
            }
            .await;
            // Se você já estava usando esta versão, ela continua aberta.
            if !already {
                self.stop(job_id, version);
            }
            match shot {
                Ok(f) => images.push(f),
                Err(e) => {
                    images.iter().for_each(|f| drop(std::fs::remove_file(f)));
                    return Err(e);
                }
            }
        }
        let same = std::fs::read(&images[0])? == std::fs::read(&images[1])?;
        let files: Vec<String> = images.iter().map(|f| f.to_string_lossy().into_owned()).collect();
        let meta = serde_json::json!({ "path": path, "commit": commit, "same": same });
        match self.db.add_message(job_id, "app", "preview", "Antes e depois", &files, Some(meta)) {
            Ok(m) => self.events.emit(EV_JOB_MESSAGE, m),
            Err(e) => {
                images.iter().for_each(|f| drop(std::fs::remove_file(f)));
                return Err(e);
            }
        }
        Ok(())
    }

    /// Chamado quando um pedido fica pronto para revisar.
    pub async fn after_job(&self, job: Job) {
        let Ok(repo) = self.db.get_repo(job.repo_id) else { return };
        if job.status != JobStatus::PrOpen || !repo.auto_preview || repo.run_command.is_none() {
            return;
        }
        // Sem página indicada não há o que fotografar; uma resposta sem código também não muda nada.
        if job.preview_path.is_none() || browser().is_none() {
            return;
        }
        let seen = self.db.messages(job.id).ok().and_then(|m| {
            m.iter().rev().find(|m| m.kind == "preview").and_then(|m| m.meta.as_ref()?["commit"].as_str().map(String::from))
        });
        if seen.is_some() && self.commit(Path::new(&repo.path), &job, Version::After).await.ok() == seen {
            return;
        }
        let _ = self.capture(job.id).await;
    }

    pub fn window_label(job: i64, version: Version) -> String {
        format!("preview-{job}-{}", version.as_str())
    }

    /// Mostra a versão aberta numa janela do Lanterneiro. É uma página externa:
    /// não tem acesso a nenhum comando do app.
    pub fn open_window(&self, job: &Job, version: Version) -> Result<()> {
        use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
        let Some(Run { url: Some(url), .. }) = self.get(job.id).run(version) else { bail!("esta versão ainda não está aberta") };
        let Some(app) = self.events.app() else { return Ok(()) };
        let label = Self::window_label(job.id, version);
        if let Some(w) = app.get_webview_window(&label) {
            let _ = w.unminimize();
            return Ok(w.set_focus()?);
        }
        let name = if version == Version::After { "Versão nova" } else { "Versão atual" };
        let url = page_url(&url, job.preview_path.as_deref().unwrap_or("/"));
        WebviewWindowBuilder::new(app, label, WebviewUrl::External(url.parse()?))
            .title(format!("{name}: {}", job.title))
            .inner_size(1200.0, 800.0)
            .on_navigation(|u| matches!(u.scheme(), "http" | "https" | "about" | "blob" | "data"))
            .build()?;
        Ok(())
    }

    fn close_window(&self, job: i64, version: Version) {
        use tauri::Manager;
        if let Some(w) = self.events.app().and_then(|a| a.get_webview_window(&Self::window_label(job, version))) {
            let _ = w.destroy();
        }
    }

    /// Fechar a janela da prévia para o projeto que ela mostrava.
    pub fn window_closed(&self, label: &str) {
        let mut parts = label.split('-').skip(1);
        let (Some(Ok(job)), Some(v)) = (parts.next().map(str::parse::<i64>), parts.next()) else { return };
        self.stop(job, if v == "before" { Version::Before } else { Version::After });
    }
}

impl Preview {
    fn run(&self, version: Version) -> Option<Run> {
        match version {
            Version::Before => self.before.clone(),
            Version::After => self.after.clone(),
        }
    }
}

async fn collect(stream: Box<dyn AsyncRead + Unpin + Send>, output: Arc<Mutex<String>>) {
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::new();
    while let Ok(1..) = { buf.clear(); reader.read_until(b'\n', &mut buf).await } {
        let line = crate::events::truncate(strip_ansi(&String::from_utf8_lossy(&buf)).trim_end(), 500);
        let mut out = output.lock().unwrap_or_else(|e| e.into_inner());
        out.push_str(&line);
        out.push('\n');
        if out.len() > 40_000 {
            *out = tail_lines(&out, OUTPUT_LINES) + "\n";
        }
    }
}

fn strip_ansi(s: &str) -> String {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\x1b(?:\[[0-9;?]*[A-Za-z]|\][^\x07]*\x07)").expect("regex fixa")).replace_all(s, "").into_owned()
}

/// Endereços locais que o projeto anunciou na saída.
fn local_urls(output: &str) -> Vec<(String, u16)> {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r#"(https?)://(localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1?\]):(\d{2,5})(/[^\s'"<>)\],]*)?"#).expect("regex fixa")
    });
    let mut seen = HashSet::new();
    re.captures_iter(output)
        .filter_map(|c| {
            let port: u16 = c[3].parse().ok()?;
            let host = if &c[2] == "127.0.0.1" { "127.0.0.1" } else { "localhost" };
            let path = c.get(4).map_or("", |p| p.as_str().trim_end_matches(['/', '.']));
            seen.insert(port).then(|| (format!("{}://{host}:{port}{path}", &c[1]), port))
        })
        .collect()
}

/// Junta o endereço do projeto com o caminho indicado pelo Claude.
fn page_url(base: &str, path: &str) -> String {
    format!("{}{path}", base.trim_end_matches('/'))
}

/// Procura um endereço que responda, de preferência com uma página (e não uma API).
async fn find_page(output: &str, port: u16, busy: &HashSet<u16>, elapsed: Duration) -> Option<String> {
    let mut list = local_urls(output);
    if !list.iter().any(|(_, p)| *p == port) {
        list.push((format!("http://localhost:{port}"), port));
    }
    let mut any = None;
    // Porta que já estava em uso antes pertence a outro programa.
    for (url, p) in list.into_iter().filter(|(_, p)| !busy.contains(p)) {
        match answers(&url, p).await {
            Some(true) => return Some(url),
            Some(false) => any = any.or(Some(url)),
            None => {}
        }
    }
    any.filter(|_| elapsed > Duration::from_secs(15))
}

/// `Some(true)` se respondeu com uma página; `None` se ainda não responde.
async fn answers(url: &str, port: u16) -> Option<bool> {
    let host = if url.contains("127.0.0.1") { "127.0.0.1" } else { "localhost" };
    let mut s = tokio::time::timeout(Duration::from_secs(1), TcpStream::connect((host, port))).await.ok()?.ok()?;
    if url.starts_with("https") {
        return Some(true);
    }
    let path = url.splitn(4, '/').nth(3).unwrap_or_default();
    let ask = format!("GET /{path} HTTP/1.1\r\nHost: {host}:{port}\r\nAccept: text/html,*/*\r\nConnection: close\r\n\r\n");
    s.write_all(ask.as_bytes()).await.ok()?;
    let mut head = Vec::new();
    // A primeira visita pode compilar a página inteira.
    let _ = tokio::time::timeout(Duration::from_secs(30), async {
        let mut buf = [0u8; 2048];
        while head.len() < 16_384 && !head.windows(4).any(|w| w == b"\r\n\r\n") {
            match s.read(&mut buf).await {
                Ok(n) if n > 0 => head.extend_from_slice(&buf[..n]),
                _ => break,
            }
        }
    })
    .await;
    if head.is_empty() {
        return None;
    }
    let head = String::from_utf8_lossy(&head).to_lowercase();
    let redirect = head.split_whitespace().nth(1).is_some_and(|c| c.starts_with('3'));
    Some(redirect || head.lines().any(|l| l.starts_with("content-type:") && l.contains("text/html")))
}

fn free_port() -> Result<u16> {
    Ok(std::net::TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port())
}

/// Portas locais já ocupadas (só no Linux; nos outros a lista vem vazia).
fn listening_ports() -> HashSet<u16> {
    ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .flat_map(|s| {
            s.lines()
                .skip(1)
                .filter_map(|l| {
                    let mut c = l.split_whitespace().skip(1);
                    let (local, state) = (c.next()?, c.nth(1)?);
                    (state == "0A").then(|| u16::from_str_radix(local.rsplit(':').next()?, 16).ok())?
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Caminhos de `run_files`, só os que ficam dentro do projeto.
fn run_files(repo: &Repo) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for f in repo.run_files.iter().flat_map(|s| s.lines()).map(str::trim).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(f);
        if !p.components().all(|c| matches!(c, Component::Normal(_))) {
            bail!("`{f}` precisa ser um arquivo dentro do projeto");
        }
        out.push(p);
    }
    Ok(out)
}

async fn copy_files(repo: &Repo, from: &Path, to: &Path) -> Result<()> {
    for f in run_files(repo)? {
        if !from.join(&f).is_file() {
            bail!("`{}` não existe na pasta do projeto", f.display());
        }
        let dest = to.join(&f);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(from.join(&f), &dest).with_context(|| format!("copiando {}", f.display()))?;
    }
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSuggestion {
    pub command: Option<String>,
    /// Arquivos de ambiente que existem só na sua pasta.
    pub files: Vec<String>,
}

pub async fn suggest(root: &Path) -> RunSuggestion {
    let has = |f: &str| root.join(f).exists();
    let pkg = std::fs::read_to_string(root.join("package.json")).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
    let script = pkg.as_ref().and_then(|p| ["dev", "start", "serve"].into_iter().find(|s| p["scripts"][*s].is_string()));
    let command = if let Some(s) = script {
        Some(if has("pnpm-lock.yaml") {
            format!("pnpm install && pnpm {s}")
        } else if has("yarn.lock") {
            format!("yarn install && yarn {s}")
        } else if has("bun.lock") || has("bun.lockb") {
            format!("bun install && bun run {s}")
        } else {
            format!("npm install && npm run {s}")
        })
    } else if has("manage.py") {
        Some("python manage.py runserver $PORT".into())
    } else if has("bin/rails") {
        Some("bundle install && bin/rails server -p $PORT".into())
    } else if has("artisan") {
        Some("composer install && php artisan serve --port=$PORT".into())
    } else if has("index.html") {
        Some("python3 -m http.server $PORT".into())
    } else if has("Cargo.toml") {
        Some("cargo run".into())
    } else if has("go.mod") && has("main.go") {
        Some("go run .".into())
    } else {
        None
    };
    let mut files = Vec::new();
    for f in [".env", ".env.local", ".env.development", ".env.development.local"] {
        if has(f) && git::is_ignored(root, f).await {
            files.push(f.to_string());
        }
    }
    RunSuggestion { command, files }
}

/// Navegador que sabe tirar a imagem sem abrir janela.
fn browser() -> Option<PathBuf> {
    let names = ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "microsoft-edge", "brave-browser", "chrome", "msedge"];
    let fixed = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
    ];
    names.iter().find_map(|n| process::resolve_program(n)).or_else(|| fixed.iter().map(PathBuf::from).find(|p| p.exists()))
}

/// Um PNG de 1280x800 de uma cor só fica abaixo disto.
const BLANK: u64 = 5_500;

async fn screenshot(browser: &Path, url: &str, file: &Path) -> Result<()> {
    // Perfil descartável: nada do seu navegador entra na imagem.
    let profile = file.with_extension("perfil");
    let spec = CmdSpec::new(browser.to_string_lossy(), std::env::temp_dir())
        .args(["--headless=new", "--disable-gpu", "--hide-scrollbars", "--no-first-run", "--no-default-browser-check", "--ignore-certificate-errors"])
        // Sem isto o Chrome espera o cofre de senhas do sistema, e a página sai em branco.
        .args(["--password-store=basic", "--use-mock-keychain"])
        .args(["--window-size=1280,800", "--timeout=15000", "--virtual-time-budget=6000"])
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg(format!("--screenshot={}", file.display()))
        .arg(url)
        .timeout(Duration::from_secs(60));
    let res = process::run(None, spec).await;
    let _ = std::fs::remove_dir_all(&profile);
    match std::fs::metadata(file).map(|m| m.len()) {
        Ok(n) if n > BLANK => return Ok(()),
        Ok(1..) => {
            let _ = std::fs::remove_file(file);
            bail!("a página saiu em branco, então não há o que comparar");
        }
        _ => {}
    }
    match res {
        Ok(o) => bail!("o navegador não conseguiu tirar a imagem: {}", tail_lines(o.combined().trim(), 5)),
        Err(e) => Err(e).context("tirando a imagem da página"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_addresses_from_dev_servers() {
        let vite = strip_ansi("  \x1b[32m➜\x1b[39m  \x1b[1mLocal\x1b[22m:   \x1b[36mhttp://localhost:\x1b[1m5173\x1b[22m/\x1b[39m\n  ➜  Network: http://192.168.0.2:5173/\n");
        assert_eq!(local_urls(&vite), [("http://localhost:5173".to_string(), 5173)]);
        assert_eq!(local_urls("Serving HTTP on 0.0.0.0 port 8000 (http://0.0.0.0:8000/) ...")[0].0, "http://localhost:8000");
        assert_eq!(local_urls("at http://127.0.0.1:4321/app/.")[0].0, "http://127.0.0.1:4321/app");
        assert!(local_urls("veja https://example.com:8080/x").is_empty());
        assert_eq!(page_url("http://localhost:5173", "/agenda?dia=1"), "http://localhost:5173/agenda?dia=1");
    }

    #[cfg(unix)]
    mod real {
        use super::*;
        use crate::models::{JobKind, NewJob, Provider, RepoPatch, Trigger};

        fn sh(cwd: &Path, cmd: &str) -> String {
            let out = std::process::Command::new("sh").arg("-c").arg(cmd).current_dir(cwd).output().unwrap();
            assert!(out.status.success(), "{cmd}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }

        async fn until(p: &Previews, job: i64, v: Version, ok: impl Fn(Option<Run>) -> bool) -> Option<Run> {
            for _ in 0..150 {
                let r = p.get(job).run(v);
                if ok(r.clone()) {
                    return r;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            panic!("{:?}", p.get(job));
        }

        fn setup(root: &Path, command: &str) -> (Previews, Db, Job) {
            sh(root, "git init -q --bare -b main remote.git && git clone -q remote.git work 2>/dev/null");
            let w = root.join("work");
            sh(&w, "git config user.email t@example.com && git config user.name T && echo .env > .gitignore && echo segredo > .env");
            sh(&w, "echo '<h1>antes</h1>' > index.html && git add -A && git commit -qm a && git push -q origin main");
            sh(&w, "git switch -qc ai-maintainer/x && echo '<h1 style=\"color:red\">depois</h1>' > index.html && git commit -qam b && git push -q origin ai-maintainer/x && git switch -q main");
            let db = Db::open_in_memory().unwrap();
            let repo = db.insert_repo("work", &w.to_string_lossy(), Some("x"), Provider::Github, None, None).unwrap();
            db.update_repo(repo.id, RepoPatch { run_command: Some(command.into()), run_files: Some(".env".into()), ..Default::default() }).unwrap();
            let job = db
                .insert_job(&NewJob { repo_id: repo.id, kind: JobKind::Feature, trigger: Trigger::Request, title: "t".into(), description: None, issue_url: None, plan_first: false })
                .unwrap();
            let job = db
                .update_job(job.id, |j| {
                    j.status = JobStatus::PrOpen;
                    j.branch = Some("ai-maintainer/x".into());
                    j.base_branch = Some("main".into());
                    j.preview_path = Some("/index.html".into());
                })
                .unwrap();
            let p = Previews::new(db.clone(), Events::default(), root.join("previews"), root.join("attachments"));
            (p, db, job)
        }

        #[tokio::test]
        async fn runs_both_versions_and_stops_them() {
            let tmp = tempfile::tempdir().unwrap();
            let (p, _, job) = setup(tmp.path(), "cat .env; python3 -m http.server $PORT & wait");
            p.start(job.id, Version::After).await.unwrap();
            p.start(job.id, Version::Before).await.unwrap();
            let ready = |r: Option<Run>| r.is_some_and(|r| r.status == RunStatus::Ready);
            let after = until(&p, job.id, Version::After, ready).await.unwrap();
            let before = until(&p, job.id, Version::Before, ready).await.unwrap();
            assert!(after.output.contains("segredo"), "{}", after.output);
            assert!(std::fs::read_to_string(p.worktree(job.id, Version::After).join("index.html")).unwrap().contains("depois"));
            assert!(std::fs::read_to_string(p.worktree(job.id, Version::Before).join("index.html")).unwrap().contains("antes"));
            let port: u16 = after.url.unwrap().rsplit(':').next().unwrap().parse().unwrap();
            assert_ne!(Some(format!("http://localhost:{port}")), before.url);

            p.stop_job(job.id);
            until(&p, job.id, Version::After, |r| r.is_none()).await;
            assert!(answers("http://localhost", port).await.is_none(), "o servidor filho também para");
            let repo = tmp.path().join("work");
            p.clean(&repo, job.id).await;
            assert_eq!(sh(&repo, "git worktree list | wc -l"), "1");
            assert_eq!(sh(&repo, "git status --porcelain"), "");
        }

        #[tokio::test]
        async fn leaves_nothing_running_when_the_app_exits() {
            let tmp = tempfile::tempdir().unwrap();
            let (p, _, job) = setup(tmp.path(), "python3 -m http.server $PORT & wait");
            p.start(job.id, Version::After).await.unwrap();
            let run = until(&p, job.id, Version::After, |r| r.is_some_and(|r| r.status == RunStatus::Ready)).await.unwrap();
            let port: u16 = run.url.unwrap().rsplit(':').next().unwrap().parse().unwrap();
            p.kill_now();
            for _ in 0..50 {
                if answers("http://localhost", port).await.is_none() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("o servidor continuou aberto");
        }

        #[tokio::test]
        async fn shows_why_it_did_not_open() {
            let tmp = tempfile::tempdir().unwrap();
            let (p, _, job) = setup(tmp.path(), "echo faltou algo >&2; exit 3");
            p.start(job.id, Version::After).await.unwrap();
            let r = until(&p, job.id, Version::After, |r| r.is_some_and(|r| r.status == RunStatus::Failed)).await.unwrap();
            assert!(r.output.contains("faltou algo"), "{}", r.output);
        }

        /// Precisa de um navegador: `cargo test captures -- --ignored`.
        #[tokio::test]
        #[ignore = "usa o Chrome instalado"]
        async fn captures_before_and_after() {
            let tmp = tempfile::tempdir().unwrap();
            let (p, db, job) = setup(tmp.path(), "python3 -m http.server $PORT");
            p.after_job(job.clone()).await;
            let m = db.messages(job.id).unwrap().pop().unwrap_or_else(|| panic!("{:?}", p.get(job.id)));
            assert_eq!((m.kind.as_str(), m.attachments.len()), ("preview", 2));
            assert_eq!(m.meta.unwrap()["same"], false);
            // Mesmo código: não repete as imagens.
            p.after_job(job.clone()).await;
            assert_eq!(db.messages(job.id).unwrap().len(), 1);
        }
    }
}
