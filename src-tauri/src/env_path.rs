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

/// nvm, fnm e parecidos costumam ser carregados só em shell interativo (o
/// .bashrc do Ubuntu sai logo no começo se não for um), então ele vem primeiro.
/// O não interativo fica de reserva, para um rc que trave ou demore demais.
#[cfg(unix)]
fn login_shell_path() -> Option<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    ["-lic", "-lc"].iter().find_map(|flags| query_shell_path(std::process::Command::new(&shell), flags))
}

#[cfg(unix)]
fn query_shell_path(mut cmd: std::process::Command, flags: &str) -> Option<String> {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    use std::time::Duration;

    const MARK: &str = "__RM_PATH__";
    cmd.args([flags, &format!("printf '{MARK}%s{MARK}' \"$PATH\"")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Sessão própria: um shell interativo tentaria assumir o terminal de quem
    // abriu o app e deixaria o app suspenso.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;

    // A leitura para na segunda marca, sem esperar o fim da saída: um processo
    // deixado em segundo plano pelo rc pode manter a saída aberta.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = stdout.read(&mut buf) {
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&out);
            if let Some(path) = text.split(MARK).nth(1).filter(|_| text.matches(MARK).count() >= 2) {
                let _ = tx.send(path.to_string());
                break;
            }
        }
    });

    // Um rc de shell lento não pode travar a inicialização.
    let path = rx.recv_timeout(Duration::from_secs(5)).ok();
    if path.is_none() {
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
    }
    std::thread::spawn(move || child.wait());
    path.filter(|p| !p.is_empty())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn finds_path_set_only_in_interactive_shells() {
        let home = std::env::temp_dir().join(format!("lanterneiro-shell-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        // Mesmo formato do .bashrc do Ubuntu, com texto e um processo em segundo plano.
        std::fs::write(
            home.join(".bash_profile"),
            "case $- in *i*) ;; *) return;; esac\necho bem-vindo\nsleep 8 &\nexport PATH=\"/nvm/de/teste/bin:$PATH\"\n",
        )
        .unwrap();
        let ask = |flags: &str| {
            let mut cmd = std::process::Command::new("bash");
            cmd.env("HOME", &home);
            query_shell_path(cmd, flags).unwrap()
        };
        let started = std::time::Instant::now();
        assert!(ask("-lic").starts_with("/nvm/de/teste/bin:"));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert!(!ask("-lc").contains("/nvm/de/teste/bin"));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Com o shell de quem roda: `env -i HOME=$HOME SHELL=$SHELL PATH=/usr/bin:/bin <binário> --ignored real_shell --nocapture`
    #[test]
    #[ignore]
    fn real_shell() {
        let started = std::time::Instant::now();
        fix_path(None);
        println!("{:?} claude={:?} npm={:?}", started.elapsed(), which::which("claude"), which::which("npm"));
        assert!(which::which("claude").is_ok());
    }
}
