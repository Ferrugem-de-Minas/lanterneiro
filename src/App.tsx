import { useCallback, useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errorText, events } from "./api";
import { Lantern } from "./components/Lantern";
import { toast, Toasts } from "./components/ui";
import { useJobs } from "./hooks";
import type { RepoView, ToolStatus } from "./types";
import { HomeView } from "./views/Home";
import { RepoDetailView } from "./views/RepoDetail";
import { RequestView } from "./views/Request";
import { SettingsView } from "./views/Settings";

export type Route =
  | { view: "home" }
  | { view: "repo"; id: number }
  | { view: "job"; id: number }
  | { view: "settings" };

export type Navigate = (r: Route) => void;

export default function App() {
  const [route, setRoute] = useState<Route>({ view: "home" });
  const [repos, setRepos] = useState<RepoView[] | null>(null);
  const [missing, setMissing] = useState<ToolStatus[]>([]);
  const [adding, setAdding] = useState(false);
  const { jobs } = useJobs(undefined, 500);

  const refreshRepos = useCallback(() => {
    api.listRepos().then(setRepos).catch(console.error);
  }, []);

  const nav = useCallback((r: Route) => {
    setRoute(r);
    window.scrollTo({ top: 0 });
  }, []);

  const newRequest = useCallback(() => {
    setRoute((r) => (r.view === "repo" || r.view === "home" ? r : { view: "home" }));
    setTimeout(() => window.dispatchEvent(new Event("focus-composer")), 50);
  }, []);

  useEffect(() => {
    refreshRepos();
    api.checkEnvironment().then((t) => setMissing(t.filter((x) => x.category === "essencial" && !x.ok))).catch(console.error);
    const un = [events.onReposChanged(refreshRepos), events.onSettingsChanged(refreshRepos), events.onNewRequest(newRequest)];
    const keys = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "n") {
        e.preventDefault();
        newRequest();
      }
    };
    window.addEventListener("keydown", keys);
    return () => {
      un.forEach((p) => p.then((f) => f()));
      window.removeEventListener("keydown", keys);
    };
  }, [refreshRepos, newRequest]);

  async function addRepos() {
    const picked = await open({ directory: true, multiple: true, title: "Escolha as pastas dos projetos" });
    if (!picked) return;
    setAdding(true);
    let last: RepoView | null = null;
    for (const p of Array.isArray(picked) ? picked : [picked]) {
      try {
        last = await api.addRepo(p, false);
      } catch (e) {
        toast(`${p}: ${errorText(e)}`, "bad");
      }
    }
    setAdding(false);
    refreshRepos();
    if (last) nav({ view: "repo", id: last.id });
  }

  const working = jobs.some((j) => j.status === "running");
  const waiting = (id?: number) =>
    jobs.filter((j) => (id === undefined || j.repoId === id) && ["waiting_user", "pr_open", "pushed", "failed", "no_changes"].includes(j.status)).length;
  const current = route.view === "job" ? jobs.find((j) => j.id === route.id)?.repoId : route.view === "repo" ? route.id : undefined;

  return (
    <div className="shell">
      <aside className="sidebar">
        <div className="brand">
          <Lantern lit={working} size={36} />
          <div>Lanterneiro<small>{working ? "Claude trabalhando" : "Oficina parada"}</small></div>
        </div>
        <button className="btn btn-new" onClick={newRequest} title="Ctrl+N" disabled={!repos?.length}>Novo pedido</button>
        <nav>
          <button className={route.view === "home" ? "nav active" : "nav"} onClick={() => nav({ view: "home" })}>
            Todos os pedidos {waiting() > 0 && <span className="count" title="Precisam de você">{waiting()}</span>}
          </button>
        </nav>
        <div className="side-title">Projetos</div>
        <nav className="side-repos">
          {repos?.map((r) => {
            const live = jobs.some((j) => j.repoId === r.id && j.status === "running");
            const n = waiting(r.id);
            return (
              <button key={r.id} className={`nav ${current === r.id ? "active" : ""} ${r.enabled ? "" : "off"}`} onClick={() => nav({ view: "repo", id: r.id })}>
                <span className="clip">{r.name}</span>
                {live ? <Lantern lit size={18} /> : n > 0 && <span className="count" title="Precisam de você">{n}</span>}
              </button>
            );
          })}
        </nav>
        <nav>
          <button className="nav quiet" onClick={addRepos} disabled={adding}>{adding ? "Adicionando…" : "Adicionar projeto"}</button>
          <button className={route.view === "settings" ? "nav active" : "nav"} onClick={() => nav({ view: "settings" })}>Configurações</button>
        </nav>
      </aside>
      <main className={route.view === "job" ? "content wide" : "content"}>
        {missing.length > 0 && route.view !== "settings" && (
          <div className="callout callout-warn row between gap">
            <span>Falta preparar: {missing.map((m) => m.name).join(", ")}. Sem isso os pedidos não rodam.</span>
            <button className="btn btn-small" onClick={() => nav({ view: "settings" })}>Ver como resolver</button>
          </div>
        )}
        {route.view === "home" && repos && <HomeView repos={repos} jobs={jobs} nav={nav} addRepos={addRepos} />}
        {route.view === "repo" && repos && <RepoDetailView key={route.id} id={route.id} repos={repos} nav={nav} />}
        {route.view === "job" && <RequestView key={route.id} id={route.id} nav={nav} />}
        {route.view === "settings" && <SettingsView />}
      </main>
      <Toasts />
    </div>
  );
}
