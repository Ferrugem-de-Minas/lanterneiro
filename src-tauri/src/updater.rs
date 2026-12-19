//! Atualização automática pelos GitHub Releases.
//!
//! O app procura versão nova ao abrir e a cada poucos minutos, baixa em segundo
//! plano (o plugin confere a assinatura) e pergunta antes de reiniciar, para não
//! derrubar o que estiver aberto. Quem escolhe "Depois" recebe a versão nova ao
//! fechar o app; no `.deb`, a pergunta volta na próxima vez que abrir.

use std::sync::Mutex;
use std::time::Duration;

use tauri::utils::{config::BundleType, platform::bundle_type};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
use tauri_plugin_updater::{Update, UpdaterExt};

const CHECK_INTERVAL: Duration = Duration::from_secs(5 * 60);

struct Ready {
    update: Update,
    bytes: Vec<u8>,
}

/// Versão baixada e conferida, à espera de ser instalada.
#[derive(Default)]
struct Pending(Mutex<Option<Ready>>);

impl Pending {
    fn version(&self) -> Option<String> {
        self.0.lock().unwrap().as_ref().map(|r| r.update.version.clone())
    }
}

/// Começa a procurar atualizações. Não faz nada fora de um app instalado
/// (`tauri dev` ou binário solto), onde não há o que substituir.
pub fn start(app: &AppHandle) {
    if bundle_type().is_none() {
        return;
    }
    app.manage(Pending::default());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut asked = false;
        loop {
            match fetch(&app).await {
                // Pergunta uma vez por sessão; depois só mantém a versão mais nova pronta.
                Ok(Some(version)) if !asked => {
                    asked = true;
                    ask_restart(&app, &version);
                }
                Ok(_) => {}
                Err(e) => eprintln!("atualização: {e}"),
            }
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
    });
}

/// Baixa a versão mais nova, se houver uma que ainda não foi baixada.
async fn fetch(app: &AppHandle) -> tauri_plugin_updater::Result<Option<String>> {
    let Some(update) = app.updater()?.check().await? else {
        return Ok(None);
    };
    let pending = app.state::<Pending>();
    if pending.version().as_deref() == Some(update.version.as_str()) {
        return Ok(None);
    }
    let bytes = update.download(|_, _| {}, || {}).await?;
    let version = update.version.clone();
    *pending.0.lock().unwrap() = Some(Ready { update, bytes });
    Ok(Some(version))
}

fn ask_restart(app: &AppHandle, version: &str) {
    let name = app.package_info().name.clone();
    let handle = app.clone();
    app.dialog()
        .message(format!("A versão {version} está pronta. Reiniciar o {name} agora para atualizar?"))
        .title(format!("Atualização do {name}"))
        .buttons(MessageDialogButtons::OkCancelCustom("Reiniciar agora".into(), "Depois".into()))
        .show(move |restart| {
            if restart && install(&handle, true) {
                handle.restart();
            }
        });
}

/// Instala a versão baixada. No Windows o processo termina aqui, e é o instalador
/// que reabre o app se `reopen`.
fn install(app: &AppHandle, reopen: bool) -> bool {
    let Some(ready) = app.state::<Pending>().0.lock().unwrap().take() else {
        return false;
    };
    match ready.update.restart_after_install(reopen).install(&ready.bytes) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("atualização: não foi possível instalar: {e}");
            false
        }
    }
}

/// Para o `RunEvent::Exit`: instala o que ficou para depois. Menos no `.deb`,
/// que pediria a senha do computador ao fechar o app.
pub fn install_on_exit(app: &AppHandle) {
    let needs_password = matches!(bundle_type(), Some(BundleType::Deb | BundleType::Rpm));
    if !needs_password && app.try_state::<Pending>().is_some() {
        install(app, false);
    }
}
