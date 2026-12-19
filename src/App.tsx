import { useCallback, useEffect, useState } from "react";
import { api, events } from "./api";
import { Toasts } from "./components/ui";
import type { RepoView } from "./types";
import { ReposView } from "./views/Repos";
import { RepoDetailView } from "./views/RepoDetail";
import { JobsView } from "./views/Jobs";
import { JobDetailView } from "./views/JobDetail";
import { SettingsView } from "./views/Settings";

export type Route =
  | { view: "repos" }
  | { view: "repo"; id: number }
  | { view: "jobs" }
  | { view: "job"; id: number }
  | { view: "settings" };

export type Navigate = (r: Route) => void;

export default function App() {
  const [route, setRoute] = useState<Route>({ view: "repos" });
  const [repos, setRepos] = useState<RepoView[]>([]);

  const refreshRepos = useCallback(() => {
    api.listRepos().then(setRepos).catch(console.error);
  }, []);

  useEffect(() => {
    refreshRepos();
    const un = [events.onReposChanged(refreshRepos), events.onSettingsChanged(refreshRepos)];
    return () => un.forEach((p) => p.then((f) => f()));
  }, [refreshRepos]);

  const openPrs = repos.reduce((n, r) => n + r.openPrs, 0);
  const active = repos.reduce((n, r) => n + r.activeJobs, 0);

  const nav = (r: Route) => {
    setRoute(r);
    window.scrollTo({ top: 0 });
  };
  const is = (...views: Route["view"][]) => views.includes(route.view);

  return (
    <div className="shell">
      <aside className="sidebar">
        <div className="brand">
          <img src="/icon.png" alt="" width={28} height={28} />
          <span>Repo Maintainer</span>
        </div>
        <nav>
          <button className={is("repos", "repo") ? "nav active" : "nav"} onClick={() => nav({ view: "repos" })}>
            Repositórios <span className="count">{repos.length}</span>
          </button>
          <button className={is("jobs", "job") ? "nav active" : "nav"} onClick={() => nav({ view: "jobs" })}>
            Atividade
            {active > 0 && <span className="count count-info">{active}</span>}
            {openPrs > 0 && <span className="count count-accent" title="PRs aguardando revisão">{openPrs}</span>}
          </button>
          <button className={is("settings") ? "nav active" : "nav"} onClick={() => nav({ view: "settings" })}>
            Configurações
          </button>
        </nav>
        <div className="sidebar-foot muted">
          O app abre PRs e avisa você. O merge é sempre seu.
        </div>
      </aside>
      <main className="content">
        {route.view === "repos" && <ReposView repos={repos} nav={nav} refresh={refreshRepos} />}
        {route.view === "repo" && <RepoDetailView id={route.id} repos={repos} nav={nav} />}
        {route.view === "jobs" && <JobsView nav={nav} />}
        {route.view === "job" && <JobDetailView id={route.id} nav={nav} />}
        {route.view === "settings" && <SettingsView />}
      </main>
      <Toasts />
    </div>
  );
}
