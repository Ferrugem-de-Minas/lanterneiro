import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errorText } from "../api";
import type { Navigate } from "../App";
import { Badge, Empty, StatusBadge, toast } from "../components/ui";
import { fmtRelative, PROVIDER_LABEL } from "../format";
import type { RepoView } from "../types";

export function ReposView({ repos, nav, refresh }: { repos: RepoView[]; nav: Navigate; refresh: () => void }) {
  const [scanNow, setScanNow] = useState(true);
  const [busy, setBusy] = useState(false);
  const [filter, setFilter] = useState("");

  async function addRepos() {
    const picked = await open({ directory: true, multiple: true, title: "Escolha as pastas dos repositórios" });
    if (!picked) return;
    const paths = Array.isArray(picked) ? picked : [picked];
    setBusy(true);
    let ok = 0;
    for (const p of paths) {
      try {
        await api.addRepo(p, scanNow);
        ok++;
      } catch (e) {
        toast(`${p}: ${errorText(e)}`, "bad");
      }
    }
    setBusy(false);
    if (ok) toast(`${ok} repositório(s) cadastrado(s)${scanNow ? "; varredura inicial na fila" : ""}.`, "good");
    refresh();
  }

  async function scanAll() {
    try {
      const n = await api.scanAll();
      toast(n ? `${n} varredura(s) na fila.` : "Todos os repositórios já têm varredura na fila.", "info");
    } catch (e) {
      toast(errorText(e), "bad");
    }
  }

  async function scan(r: RepoView) {
    try {
      const job = await api.scanRepo(r.id);
      toast(job ? `Varredura de ${r.name} na fila.` : `${r.name} já tem uma varredura pendente.`, "info");
    } catch (e) {
      toast(errorText(e), "bad");
    }
  }

  const q = filter.trim().toLowerCase();
  const shown = q ? repos.filter((r) => r.name.toLowerCase().includes(q) || r.path.toLowerCase().includes(q)) : repos;

  return (
    <section>
      <header className="page-head">
        <div>
          <h1>Repositórios</h1>
          <p className="muted">Cada repositório é auditado uma vez por semana. Correções viram PRs para você revisar.</p>
        </div>
        <div className="actions">
          <label className="check">
            <input type="checkbox" checked={scanNow} onChange={(e) => setScanNow(e.target.checked)} />
            Varrer ao cadastrar
          </label>
          <button className="btn" onClick={scanAll} disabled={!repos.length}>
            Escanear todos
          </button>
          <button className="btn btn-primary" onClick={addRepos} disabled={busy}>
            {busy ? "Cadastrando…" : "Adicionar repositório"}
          </button>
        </div>
      </header>

      {repos.length > 6 && (
        <input className="input search" placeholder="Filtrar por nome ou caminho" value={filter} onChange={(e) => setFilter(e.target.value)} />
      )}

      {repos.length === 0 ? (
        <Empty title="Nenhum repositório ainda">
          Clique em “Adicionar repositório” e escolha uma ou mais pastas com git. O app precisa de um remote
          <code> origin</code> no GitHub ou GitLab para abrir os PRs.
        </Empty>
      ) : (
        <div className="table-wrap">
          <table className="table">
            <thead>
              <tr>
                <th>Repositório</th>
                <th>Host</th>
                <th>Último job</th>
                <th>PRs abertos</th>
                <th>Próxima varredura</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {shown.map((r) => (
                <tr key={r.id} className="row-link" onClick={() => nav({ view: "repo", id: r.id })}>
                  <td>
                    <div className="strong">{r.name}</div>
                    <div className="muted mono small">{r.path}</div>
                  </td>
                  <td>
                    <Badge>{PROVIDER_LABEL[r.provider]}</Badge>
                  </td>
                  <td>
                    {!r.enabled ? (
                      <Badge>Desativado</Badge>
                    ) : r.activeJobs > 0 ? (
                      <Badge tone="info">{r.activeJobs} em andamento</Badge>
                    ) : r.lastJobStatus ? (
                      <StatusBadge status={r.lastJobStatus} />
                    ) : (
                      <span className="muted">—</span>
                    )}
                  </td>
                  <td>{r.openPrs > 0 ? <Badge tone="accent">{r.openPrs}</Badge> : <span className="muted">0</span>}</td>
                  <td className="muted">{r.nextScanAt ? fmtRelative(r.nextScanAt) : "pausada"}</td>
                  <td className="right">
                    <button
                      className="btn btn-small"
                      disabled={!r.enabled}
                      onClick={(e) => {
                        e.stopPropagation();
                        scan(r);
                      }}
                    >
                      Escanear
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}
