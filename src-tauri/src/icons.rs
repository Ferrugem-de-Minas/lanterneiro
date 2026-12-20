//! Ícone de cada projeto: achado dentro do próprio repositório ou enviado por
//! você. Uma cópia fica na pasta de dados do app.

use std::path::{Path, PathBuf};

use anyhow::{bail, Result};

use crate::commands::image_type;
use crate::models::Repo;
use crate::state::AppState;

const MAX: u64 = 2 * 1024 * 1024;

/// Onde os projetos costumam guardar o ícone, dos melhores para os piores.
const PLACES: &[&str] = &[
    "src-tauri/icons/128x128.png",
    "app/icon.svg",
    "app/icon.png",
    "src/app/icon.svg",
    "src/app/icon.png",
    "public/icon.svg",
    "public/favicon.svg",
    "public/apple-touch-icon.png",
    "public/logo.svg",
    "public/logo192.png",
    "public/icon-192.png",
    "public/icon.png",
    "public/logo.png",
    "public/favicon.png",
    "static/favicon.svg",
    "static/favicon.png",
    "src/assets/logo.svg",
    "src/assets/logo.png",
    "assets/icon.png",
    "assets/images/icon.png",
    "assets/logo.svg",
    "assets/logo.png",
    "android/app/src/main/res/mipmap-xxxhdpi/ic_launcher.png",
    "icon.svg",
    "icon.png",
    "logo.svg",
    "logo.png",
    "favicon.svg",
    "public/favicon.ico",
    "src/app/favicon.ico",
    "app/favicon.ico",
    "src/favicon.ico",
    "static/favicon.ico",
    "favicon.ico",
];

/// Subpastas comuns em monorepos, olhadas depois da raiz.
const ROOTS: &[&str] = &["", "apps/web", "packages/web", "packages/frontend", "frontend", "web", "client", "app"];

fn kind(b: &[u8]) -> Option<&'static str> {
    if let Some(k) = image_type(b) {
        return Some(k);
    }
    if b.starts_with(&[0, 0, 1, 0]) {
        return Some("ico");
    }
    let head = String::from_utf8_lossy(&b[..b.len().min(1024)]).to_lowercase();
    let head = head.trim_start_matches('\u{feff}').trim_start();
    (head.starts_with('<') && head.contains("<svg")).then_some("svg")
}

pub fn detect(root: &Path) -> Option<Vec<u8>> {
    ROOTS.iter().flat_map(|r| PLACES.iter().map(move |p| root.join(r).join(p))).find_map(|p| {
        let m = std::fs::metadata(&p).ok()?;
        if !m.is_file() || m.len() > MAX {
            return None;
        }
        std::fs::read(&p).ok().filter(|b| kind(b).is_some())
    })
}

pub fn save(state: &AppState, repo: &Repo, bytes: &[u8]) -> Result<()> {
    if bytes.len() as u64 > MAX {
        bail!("o ícone passa de 2 MB");
    }
    let Some(ext) = kind(bytes) else { bail!("use uma imagem PNG, SVG, ICO, JPEG, GIF ou WebP") };
    std::fs::create_dir_all(&state.paths.icons_dir)?;
    // Nome novo a cada troca, para a interface não mostrar o antigo.
    let file = state.paths.icons_dir.join(format!("{}-{}.{ext}", repo.id, chrono::Utc::now().timestamp_millis()));
    std::fs::write(&file, bytes)?;
    state.db.set_repo_icon(repo.id, &file.to_string_lossy())?;
    remove_file(state, repo);
    Ok(())
}

pub fn clear(state: &AppState, repo: &Repo) -> Result<()> {
    state.db.set_repo_icon(repo.id, "")?;
    remove_file(state, repo);
    Ok(())
}

fn remove_file(state: &AppState, repo: &Repo) {
    if let Some(old) = repo.icon.as_deref().map(PathBuf::from).filter(|p| p.starts_with(&state.paths.icons_dir)) {
        let _ = std::fs::remove_file(old);
    }
}

pub fn detect_and_save(state: &AppState, repo: &Repo) -> bool {
    detect(Path::new(&repo.path)).is_some_and(|b| save(state, repo, &b).is_ok())
}

/// Projetos cadastrados antes de existir ícone.
pub fn fill_missing(state: &AppState) {
    for r in state.db.list_repos().unwrap_or_default().iter().filter(|r| r.icon.is_none()) {
        detect_and_save(state, r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_icon_in_project() {
        let d = tempfile::tempdir().unwrap();
        assert!(detect(d.path()).is_none());
        std::fs::create_dir_all(d.path().join("frontend/public")).unwrap();
        std::fs::write(d.path().join("frontend/public/favicon.ico"), [0, 0, 1, 0, 1]).unwrap();
        assert_eq!(detect(d.path()).unwrap()[2], 1);
        std::fs::write(d.path().join("logo.png"), "não é imagem").unwrap();
        std::fs::write(d.path().join("logo.svg"), "<?xml version=\"1.0\"?>\n<svg/>").unwrap();
        assert_eq!(kind(&detect(d.path()).unwrap()), Some("svg"));
    }
}
