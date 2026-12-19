//! Apps iniciados pelo login do sistema (principalmente no macOS) recebem um
//! PATH mínimo, sem Homebrew, nvm, ~/.cargo/bin ou ~/.local/bin. Aqui o PATH
//! é reconstruído uma vez na inicialização para encontrar git, gh, npm e claude.

use std::collections::HashSet;
use std::path::PathBuf;

pub fn fix_path(extra: Option<&str>) {
    let sep = if cfg!(windows) { ';' } else { ':' };
    let mut entries: Vec<String> = Vec::new();

    if let Some(extra) = extra {
        entries.extend(extra.split(sep).map(str::trim).filter(|s| !s.is_empty()).map(String::from));
    }

    #[cfg(unix)]
    if let Some(shell_path) = login_shell_path() {
        entries.extend(shell_path.split(':').map(String::from));
    }

    if let Ok(current) = std::env::var("PATH") {
        entries.extend(current.split(sep).map(String::from));
    }

    if let Some(home) = home_dir() {
        let candidates: &[&str] = if cfg!(windows) {
            &[".cargo\\bin", ".local\\bin", "go\\bin", "AppData\\Roaming\\npm", "scoop\\shims"]
        } else {
            &[".local/bin", ".cargo/bin", "go/bin", ".claude/local", ".bun/bin", ".volta/bin", "bin"]
        };
        for c in candidates {
            entries.push(home.join(c).to_string_lossy().into_owned());
        }
    }
    if cfg!(unix) {
        for c in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/local/go/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
            entries.push(c.into());
        }
    }

    let mut seen = HashSet::new();
    let merged: Vec<String> = entries
        .into_iter()
        .filter(|e| !e.is_empty() && seen.insert(e.clone()))
        .collect();
    std::env::set_var("PATH", merged.join(&sep.to_string()));
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

#[cfg(unix)]
fn login_shell_path() -> Option<String> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    const MARK: &str = "__RM_PATH__";
    let mut child = Command::new(&shell)
        .args(["-l", "-c", &format!("printf '{MARK}%s{MARK}' \"$PATH\"")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // Um rc de shell lento não pode travar a inicialização.
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() > Duration::from_secs(5) => {
                let _ = child.kill();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => return None,
        }
    }
    let out = child.wait_with_output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout);
    let start = s.find(MARK)? + MARK.len();
    let end = s[start..].find(MARK)? + start;
    Some(s[start..end].to_string())
}
