//! Execução de processos externos (git, gh, auditorias, claude) com log em
//! tempo real, tempo limite e cancelamento que encerra a árvore inteira.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::events::{Cancelled, JobCtx};

pub type LineHandler = Arc<dyn Fn(&str) + Send + Sync>;

pub struct CmdSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub env_remove: Vec<String>,
    pub stdin: Option<String>,
    pub timeout: Duration,
    /// Registra cada linha do stdout no log do job.
    pub log_stdout: bool,
    /// Registra o stderr no log do job (padrão: sim).
    pub log_stderr: bool,
    /// Callback opcional para cada linha do stdout (ex.: stream do Claude).
    pub on_stdout: Option<LineHandler>,
}

impl CmdSpec {
    pub fn new(program: impl Into<String>, cwd: impl AsRef<Path>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: cwd.as_ref().to_path_buf(),
            env: Vec::new(),
            env_remove: Vec::new(),
            stdin: None,
            timeout: Duration::from_secs(10 * 60),
            log_stdout: true,
            log_stderr: true,
            on_stdout: None,
        }
    }

    pub fn arg(mut self, a: impl Into<String>) -> Self {
        self.args.push(a.into());
        self
    }

    pub fn args<I, S>(mut self, it: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(it.into_iter().map(Into::into));
        self
    }

    pub fn env(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.env.push((k.into(), v.into()));
        self
    }

    pub fn timeout(mut self, d: Duration) -> Self {
        self.timeout = d;
        self
    }

    pub fn quiet(mut self) -> Self {
        self.log_stdout = false;
        self
    }

    pub fn silent(mut self) -> Self {
        self.log_stdout = false;
        self.log_stderr = false;
        self
    }

    pub fn display(&self) -> String {
        let mut s = self.program.clone();
        for a in &self.args {
            let short = crate::events::truncate(a, 120);
            if short.contains(' ') {
                s.push_str(&format!(" \"{short}\""));
            } else {
                s.push(' ');
                s.push_str(&short);
            }
        }
        s
    }
}

#[derive(Debug, Clone)]
pub struct CmdOutput {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl CmdOutput {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    /// stdout + stderr, útil para mensagens de erro.
    pub fn combined(&self) -> String {
        format!("{}\n{}", self.stdout, self.stderr)
    }
}

/// Resolve o executável no PATH (no Windows encontra `npm.cmd`, `gh.exe`...).
pub fn resolve_program(program: &str) -> Option<PathBuf> {
    let p = Path::new(program);
    if p.is_absolute() {
        return p.exists().then(|| p.to_path_buf());
    }
    which::which(program).ok()
}

pub fn program_exists(program: &str) -> bool {
    resolve_program(program).is_some()
}

/// Executa um comando. Com `ctx`, a saída vai para o log do job e o
/// cancelamento do job encerra o processo.
pub async fn run(ctx: Option<&JobCtx>, spec: CmdSpec) -> Result<CmdOutput> {
    let resolved = resolve_program(&spec.program)
        .ok_or_else(|| anyhow!("programa `{}` não encontrado no PATH", spec.program))?;

    if let Some(ctx) = ctx {
        ctx.check_cancel()?;
        ctx.log("cmd", format!("$ {}", spec.display()));
    }

    let mut cmd = Command::new(&resolved);
    cmd.args(&spec.args)
        .current_dir(&spec.cwd)
        .stdin(if spec.stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for k in &spec.env_remove {
        cmd.env_remove(k);
    }
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    // Nunca deixar ferramentas pararem esperando input interativo.
    cmd.env("GIT_TERMINAL_PROMPT", "0").env("GH_PROMPT_DISABLED", "1").env("NO_COLOR", "1");

    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .with_context(|| format!("falha ao iniciar `{}`", spec.program))?;
    let pid = child.id();

    if let (Some(input), Some(mut stdin)) = (spec.stdin.clone(), child.stdin.take()) {
        tokio::spawn(async move {
            let _ = stdin.write_all(input.as_bytes()).await;
            let _ = stdin.shutdown().await;
        });
    }

    let out_ctx = ctx.cloned().filter(|_| spec.log_stdout);
    let err_ctx = ctx.cloned().filter(|_| spec.log_stderr);
    let stdout_task = tokio::spawn(read_stream(child.stdout.take(), out_ctx, "out", spec.on_stdout.clone()));
    let stderr_task = tokio::spawn(read_stream(child.stderr.take(), err_ctx, "err", None));

    let never = tokio_util::sync::CancellationToken::new();
    let cancel = ctx.map(|c| c.cancel.clone()).unwrap_or(never);

    let status = tokio::select! {
        s = child.wait() => s.context("aguardando processo")?,
        _ = cancel.cancelled() => {
            kill_tree(pid, &mut child).await;
            bail!(Cancelled);
        }
        _ = tokio::time::sleep(spec.timeout) => {
            kill_tree(pid, &mut child).await;
            bail!("`{}` excedeu o tempo limite de {} min", spec.program, spec.timeout.as_secs() / 60);
        }
    };

    let stdout = stdout_task.await.unwrap_or_default();
    let stderr = stderr_task.await.unwrap_or_default();
    Ok(CmdOutput { code: status.code(), stdout, stderr })
}

/// Como `run`, mas falha se o código de saída não for zero.
pub async fn run_ok(ctx: Option<&JobCtx>, spec: CmdSpec) -> Result<CmdOutput> {
    let name = spec.display();
    let out = run(ctx, spec).await?;
    if !out.success() {
        let detail = crate::events::tail_lines(out.combined().trim(), 15);
        let code = out.code.map(|c| c.to_string()).unwrap_or_else(|| "encerrado por sinal".into());
        bail!("`{name}` falhou (código {code}): {detail}");
    }
    Ok(out)
}

async fn read_stream<R: AsyncRead + Unpin>(
    stream: Option<R>,
    ctx: Option<JobCtx>,
    level: &str,
    handler: Option<LineHandler>,
) -> String {
    let Some(stream) = stream else { return String::new() };
    let mut reader = BufReader::new(stream);
    let mut all = String::new();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf);
                // Limite de memória: guarda no máximo ~20 MB por stream.
                if all.len() < 20 * 1024 * 1024 {
                    all.push_str(&line);
                }
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if let Some(h) = &handler {
                    h(trimmed);
                }
                if let Some(ctx) = &ctx {
                    ctx.log(level, trimmed);
                }
            }
        }
    }
    all
}

/// Encerra o processo e seus filhos (npm, cargo, testes iniciados pelo Claude).
pub async fn kill_tree(pid: Option<u32>, child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = pid {
        // O processo foi criado como líder do próprio grupo: matar -pid mata o grupo.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }
    #[cfg(windows)]
    if let Some(pid) = pid {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
    }
    let _ = child.kill().await;
}

/// Comando de shell da plataforma (para `test_command` definido pelo usuário).
pub fn shell_spec(command: &str, cwd: &Path) -> CmdSpec {
    if cfg!(windows) {
        CmdSpec::new("cmd", cwd).args(["/C", command])
    } else {
        CmdSpec::new("sh", cwd).args(["-c", command])
    }
}
