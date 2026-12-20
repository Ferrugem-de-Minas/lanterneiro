// Evita abrir um console extra no Windows em builds de release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // `lanterneiro mcp`: o servidor MCP do terminal, no lugar da janela.
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        return lanterneiro_lib::mcp::stdio();
    }
    lanterneiro_lib::run()
}
