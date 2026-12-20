//! MCP do Lanterneiro: deixa o Claude Code (ou outro cliente MCP) mexer no app aberto.
//!
//! São duas pontas:
//! - o app escuta num soquete local, do abrir ao fechar, que só o usuário do computador acessa;
//! - `lanterneiro mcp` fala MCP pela entrada e saída padrão e repassa cada chamada ao soquete.
//!   Responde mesmo com o app fechado, para o cliente não precisar reiniciar depois.
//!
//! Quem executa as ações é a interface (src/mcp/handle.ts).

use std::path::PathBuf;

use serde_json::{json, Value};

const TOOLS: &str = include_str!("../../src/mcp/tools.json");
const INSTRUCTIONS: &str = include_str!("../../src/mcp/instructions.txt");

fn socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("LANTERNEIRO_SOCKET") {
        return p.into();
    }
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir).join("lanterneiro.sock"),
        _ => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share/dev.albert.repo-maintainer/mcp.sock"),
    }
}

/// O comando que cadastra o Lanterneiro no Claude Code.
#[tauri::command]
pub fn mcp_command() -> String {
    let exe = std::env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| std::env::current_exe().ok()).unwrap_or_default();
    let exe = match exe.to_string_lossy().as_ref() {
        path if path.starts_with("/usr/bin/") => path["/usr/bin/".len()..].to_string(),
        path if path.contains(' ') => format!("'{path}'"),
        path => path.to_string(),
    };
    format!("claude mcp add --scope user lanterneiro -- {exe} mcp")
}

/// Chama a atenção para a confirmação quando a janela está atrás de outras. Não puxa o
/// foco: o que a pessoa estiver digitando no terminal cairia num campo do app.
/// No Linux o aviso não se desliga sozinho: sem `on: false`, o ícone balança para sempre.
#[tauri::command]
pub fn mcp_attention(window: tauri::WebviewWindow, on: bool) {
    if !on {
        let _ = window.request_user_attention(None);
    } else if !window.is_focused().unwrap_or(false) {
        // Escondida na bandeja, a pergunta não apareceria para ninguém.
        if !window.is_visible().unwrap_or(true) {
            let _ = window.show();
        }
        let _ = window.unminimize();
        let _ = window.request_user_attention(Some(tauri::UserAttentionType::Critical));
    }
}

/// Responde o que não depende do app. `None` para notificações; `Err` com a chamada a repassar.
fn answer(msg: &Value) -> Result<Option<Value>, Value> {
    let Some(id) = msg.get("id").filter(|_| msg.get("method").is_some()) else { return Ok(None) };
    let result = match msg["method"].as_str().unwrap_or_default() {
        "initialize" => {
            let asked = msg["params"]["protocolVersion"].as_str().unwrap_or_default();
            let version = if ["2024-11-05", "2025-03-26", "2025-06-18"].contains(&asked) { asked } else { "2025-06-18" };
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "lanterneiro", "title": "Lanterneiro", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": serde_json::from_str::<Value>(TOOLS).expect("invalid tools.json") }),
        "tools/call" => return Err(json!({ "tool": msg["params"]["name"], "args": msg["params"]["arguments"] })),
        other => {
            let error = json!({ "code": -32601, "message": format!("unknown method: {other}") });
            return Ok(Some(json!({ "jsonrpc": "2.0", "id": id, "error": error })));
        }
    };
    Ok(Some(json!({ "jsonrpc": "2.0", "id": id, "result": result })))
}

fn tool_result(id: &Value, ok: bool, text: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": { "content": [{ "type": "text", "text": text }], "isError": !ok } })
}

#[cfg(not(unix))]
mod platform {
    pub fn stdio() {
        eprintln!("{}", "The Lanterneiro MCP only works on Linux and macOS.");
        std::process::exit(1);
    }
    #[derive(Default)]
    pub struct McpState;
    pub fn start(_: &tauri::AppHandle) {}
    pub fn stop() {}
    #[tauri::command]
    pub fn mcp_ready(_ready: bool) {}
    #[tauri::command]
    pub fn mcp_reply(_id: String, _ok: bool, _text: String) {}
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::collections::HashMap;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Mutex;
    use std::time::Duration;

    use tauri::{AppHandle, Emitter, Manager, State};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{UnixListener, UnixStream};
    use tokio::sync::{mpsc, oneshot};

    /// Dá tempo de rodar uma pasta grande; a confirmação na tela tem um limite próprio, menor.
    const TIMEOUT: Duration = Duration::from_secs(30 * 60);
    const MAX_REQUEST: u64 = 5 * 1024 * 1024;
    const CLOSED: &str = "Lanterneiro is closed. Ask the user to open the app and try again.";

    // ---------- `lanterneiro mcp` ----------

    pub fn stdio() {
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio").block_on(serve_stdio(
            BufReader::new(tokio::io::stdin()),
            tokio::io::stdout(),
            socket_path(),
        ));
    }

    pub(super) async fn serve_stdio(input: impl AsyncBufReadExt + Unpin, mut output: impl AsyncWriteExt + Unpin + Send + 'static, socket: PathBuf) {
        let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
        let writer = async move {
            while let Some(msg) = rx.recv().await {
                if output.write_all(format!("{msg}\n").as_bytes()).await.is_err() || output.flush().await.is_err() {
                    break;
                }
            }
        };
        let reader = async move {
            let mut calls: HashMap<String, tokio::task::JoinHandle<()>> = HashMap::new();
            let mut lines = input.lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
                if msg["method"] == "notifications/cancelled" {
                    // Soltar a conexão avisa o app, que fecha a confirmação se houver.
                    if let Some(call) = calls.remove(&msg["params"]["requestId"].to_string()) {
                        call.abort();
                    }
                    continue;
                }
                match answer(&msg) {
                    Ok(None) => {}
                    Ok(Some(reply)) => drop(tx.send(reply)),
                    Err(call) => {
                        let (tx, id, socket) = (tx.clone(), msg["id"].clone(), socket.clone());
                        calls.retain(|_, c| !c.is_finished());
                        calls.insert(
                            id.to_string(),
                            tokio::spawn(async move {
                                let (ok, text) = forward(&socket, &call).await.unwrap_or_else(|e| (false, e));
                                let _ = tx.send(tool_result(&id, ok, &text));
                            }),
                        );
                    }
                }
            }
        };
        tokio::select! { _ = writer => {}, _ = reader => {} }
    }

    async fn forward(socket: &Path, call: &Value) -> Result<(bool, String), String> {
        let mut stream = UnixStream::connect(socket).await.map_err(|_| CLOSED.to_string())?;
        let lost = |_| "Lanterneiro closed before replying. Check in the app whether the action was done.".to_string();
        stream.write_all(format!("{call}\n").as_bytes()).await.map_err(lost)?;
        let mut reply = String::new();
        BufReader::new(stream).read_line(&mut reply).await.map_err(lost)?;
        let v: Value = serde_json::from_str(&reply).map_err(|_| "Lanterneiro closed before replying. Check in the app whether the action was done.")?;
        Ok((v["ok"] == true, v["text"].as_str().unwrap_or_default().to_string()))
    }

    // ---------- o app ----------

    #[derive(Default)]
    pub struct McpState {
        ready: AtomicBool,
        waiting: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    }

    static OWNER: AtomicBool = AtomicBool::new(false);
    static NEXT: AtomicU64 = AtomicU64::new(1);

    pub fn start(app: &AppHandle) {
        let path = socket_path();
        // Outro Lanterneiro aberto já atende; um soquete sem dono ficou de um fechamento forçado.
        if std::os::unix::net::UnixStream::connect(&path).is_ok() {
            return;
        }
        let _ = std::fs::remove_file(&path);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let listener = match UnixListener::bind(&path).and_then(|l| {
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
                Ok(l)
            }) {
                Ok(l) => l,
                Err(e) => return eprintln!("MCP: could not open {}: {e}", path.display()),
            };
            OWNER.store(true, Ordering::Relaxed);
            let uid = std::fs::metadata(&path).map(|m| m.uid()).ok();
            loop {
                match listener.accept().await {
                    Ok((stream, _)) if stream.peer_cred().ok().map(|c| c.uid()) == uid => {
                        tauri::async_runtime::spawn(attend(app.clone(), stream));
                    }
                    Ok(_) => {}
                    Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
                }
            }
        });
    }

    pub fn stop() {
        if OWNER.swap(false, Ordering::Relaxed) {
            let _ = std::fs::remove_file(socket_path());
        }
    }

    async fn attend(app: AppHandle, stream: UnixStream) {
        let (read, mut write) = stream.into_split();
        let mut read = BufReader::new(read);
        let mut line = String::new();
        if (&mut read).take(MAX_REQUEST).read_line(&mut line).await.is_err() {
            return;
        }
        let Ok(call) = serde_json::from_str::<Value>(&line) else { return };
        let state = app.state::<McpState>();
        let reply = if state.ready.load(Ordering::Relaxed) {
            let id = NEXT.fetch_add(1, Ordering::Relaxed).to_string();
            let (tx, rx) = oneshot::channel();
            state.waiting.lock().unwrap().insert(id.clone(), tx);
            let _ = app.emit_to("main", "mcp-call", json!({ "id": id, "tool": call["tool"], "args": call["args"] }));
            let mut rest = [0u8; 1];
            let reply = tokio::select! {
                r = rx => r.ok(),
                _ = read.read(&mut rest) => None, // o cliente desistiu
                _ = tokio::time::sleep(TIMEOUT) => Some(json!({ "ok": false, "text": "Lanterneiro took too long to reply." })),
            };
            if state.waiting.lock().unwrap().remove(&id).is_some() {
                let _ = app.emit_to("main", "mcp-cancel", &id);
            }
            reply
        } else {
            Some(json!({ "ok": false, "text": "Lanterneiro is starting. Try again in a few seconds." }))
        };
        if let Some(reply) = reply {
            let _ = write.write_all(format!("{reply}\n").as_bytes()).await;
        }
    }

    /// A interface avisa quando pode (ou não) atender.
    #[tauri::command]
    pub fn mcp_ready(state: State<'_, McpState>, ready: bool) {
        state.ready.store(ready, Ordering::Relaxed);
    }

    #[tauri::command]
    pub fn mcp_reply(state: State<'_, McpState>, id: String, ok: bool, text: String) {
        if let Some(tx) = state.waiting.lock().unwrap().remove(&id) {
            let _ = tx.send(json!({ "ok": ok, "text": text }));
        }
    }
}

pub use platform::*;

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    #[tokio::test]
    async fn conversa_mcp_com_app_fechado_e_aberto() {
        let dir = std::env::temp_dir().join(format!("lanterneiro-mcp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("s.sock");
        let (client, server) = tokio::io::duplex(1 << 20);
        let (input, output) = tokio::io::split(server);
        tokio::spawn(serve_stdio(BufReader::new(input), output, socket.clone()));
        let (read, mut write) = tokio::io::split(client);
        let mut lines = BufReader::new(read).lines();
        let mut ask = async |msg: Value| -> Value {
            write.write_all(format!("{msg}\n").as_bytes()).await.unwrap();
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap()
        };

        let hello = ask(json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-03-26"}})).await;
        assert_eq!(hello["result"]["protocolVersion"], "2025-03-26");
        let tools = ask(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).await;
        let tools = tools["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().all(|t| t["name"].is_string() && t["inputSchema"]["type"] == "object"));
        assert_eq!(ask(json!({"jsonrpc":"2.0","id":2,"method":"nothing"})).await["error"]["code"], -32601);

        let call = json!({"jsonrpc":"2.0","id":"a","method":"tools/call","params":{"name":"anything","arguments":{}}});
        let closed = ask(call.clone()).await;
        assert!(closed["result"]["isError"] == true && closed["result"]["content"][0]["text"].as_str().unwrap().contains("closed"));

        // O app abre depois: a mesma sessão passa a funcionar.
        let app = tokio::net::UnixListener::bind(&socket).unwrap();
        tokio::spawn(async move {
            let (stream, _) = app.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            assert_eq!(serde_json::from_str::<Value>(&line).unwrap()["tool"], "anything");
            stream.write_all(b"{\"ok\":true,\"text\":\"fine\"}\n").await.unwrap();
        });
        let open = ask(call).await;
        assert!(open["id"] == "a" && open["result"]["isError"] == false && open["result"]["content"][0]["text"] == "fine");
        let _ = std::fs::remove_dir_all(dir);
    }
}
