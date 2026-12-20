use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use crate::db::Db;
use crate::events::Events;
use crate::preview::Previews;
use crate::queue::Queue;
use crate::settings::Settings;

#[derive(Clone)]
pub struct Paths {
    pub data_dir: PathBuf,
    pub worktrees_dir: PathBuf,
    pub attachments_dir: PathBuf,
    pub icons_dir: PathBuf,
}

/// Estado compartilhado do app, registrado com `app.manage`.
#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub events: Events,
    pub settings: Arc<RwLock<Settings>>,
    pub queue: Arc<Queue>,
    pub previews: Previews,
    pub paths: Paths,
}

impl AppState {
    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn save_settings(&self, s: Settings) -> anyhow::Result<Settings> {
        let s = s.sanitized();
        self.db.save_settings(&s)?;
        *self.settings.write().unwrap_or_else(|e| e.into_inner()) = s.clone();
        self.queue.kick();
        Ok(s)
    }
}
