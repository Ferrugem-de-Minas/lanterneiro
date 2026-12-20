import { useCallback, useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errorText, events } from "./api";
import { Sidebar } from "./components/Sidebar";
import { toast, Toasts } from "./components/ui";
import { useJobs } from "./hooks";
import { McpHost } from "./mcp/McpHost";
import type { RepoView, ToolStatus } from "./types";
import { HomeView } from "./views/Home";
import { ProjectsView } from "./views/Projects";
import { RepoDetailView } from "./views/RepoDetail";
import { RequestView } from "./views/Request";
import { SettingsView } from "./views/Settings";

export type Route =
  | { view: "home" }
  | { view: "repo"; id: number }
  | { view: "job"; id: number }
  | { view: "projects" }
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
    const go = (e: Event) => nav((e as CustomEvent<Route>).detail);
    window.addEventListener("keydown", keys);
    window.addEventListener("go", go);
    return () => {
      un.forEach((p) => p.then((f) => f()));
      window.removeEventListener("keydown", keys);
      window.removeEventListener("go", go);
    };
  }, [refreshRepos, newRequest, nav]);

  async function addRepos() {
    // Abre onde está o projeto adicionado por último: os próximos costumam ser vizinhos.
    const newest = repos?.reduce<RepoView | null>((a, r) => (!a || new Date(r.createdAt) > new Date(a.createdAt) ? r : a), null);
    const defaultPath = newest?.path.replace(/[\\/][^\\/]+[\\/]?$/, "") || undefined;
    const picked = await open({ directory: true, multiple: true, defaultPath, title: "Escolha as pastas dos projetos" });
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

  return (
    <div className="shell">
      <Sidebar route={route} nav={nav} repos={repos} jobs={jobs} adding={adding} onAdd={addRepos} onNew={newRequest} />
      <main className={route.view === "job" ? "content wide" : "content"}>
        {missing.length > 0 && route.view !== "settings" && (
          <div className="callout callout-warn row between gap">
            <span>Falta preparar: {missing.map((m) => m.name).join(", ")}. Sem isso os pedidos não rodam.</span>
            <button className="btn btn-small" onClick={() => nav({ view: "settings" })}>Ver como resolver</button>
          </div>
        )}
        {route.view === "home" && repos && <HomeView repos={repos} jobs={jobs} nav={nav} addRepos={addRepos} />}
        {route.view === "repo" && repos && <RepoDetailView key={route.id} id={route.id} repos={repos} nav={nav} />}
        {route.view === "job" && <RequestView key={route.id} id={route.id} nav={nav} repos={repos ?? []} />}
        {route.view === "projects" && repos && <ProjectsView repos={repos} nav={nav} />}
        {route.view === "settings" && <SettingsView />}
      </main>
      <McpHost />
      <Toasts />
    </div>
  );
}
