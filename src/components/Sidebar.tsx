import { useEffect, useMemo, useRef, useState } from "react";
import type { Navigate, Route } from "../App";
import { McpButton } from "../mcp/McpPanel";
import { byCompany, matches } from "../companies";
import type { Job, RepoView } from "../types";
import { Lantern } from "./Lantern";
import { RepoIcon } from "./RepoIcon";
import { Icon } from "./ui";

const WAITING = ["waiting_user", "pr_open", "pushed", "failed", "no_changes"];

function stored(): string[] {
  try {
    return JSON.parse(localStorage.getItem("empresas-fechadas") ?? "[]");
  } catch {
    return [];
  }
}

export function Sidebar({ route, nav, repos, jobs, adding, onAdd, onNew }: {
  route: Route;
  nav: Navigate;
  repos: RepoView[] | null;
  jobs: Job[];
  adding: boolean;
  onAdd: () => void;
  onNew: () => void;
}) {
  const [query, setQuery] = useState("");
  const [closed, setClosed] = useState(stored);
  const search = useRef<HTMLInputElement>(null);
  const working = jobs.some((j) => j.status === "running");
  const waiting = (ids?: number[]) => jobs.filter((j) => (!ids || ids.includes(j.repoId)) && WAITING.includes(j.status)).length;
  const live = (ids: number[]) => jobs.some((j) => ids.includes(j.repoId) && j.status === "running");
  const current = route.view === "job" ? jobs.find((j) => j.id === route.id)?.repoId : route.view === "repo" ? route.id : undefined;
  const found = useMemo(() => (repos ?? []).filter((r) => !query.trim() || matches(r, query.trim())), [repos, query]);
  const groups = byCompany(found);
  const grouped = byCompany(repos ?? []).length > 1 || !!repos?.some((r) => r.company);

  useEffect(() => {
    const keys = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        search.current?.focus();
        search.current?.select();
      }
    };
    window.addEventListener("keydown", keys);
    return () => window.removeEventListener("keydown", keys);
  }, []);

  function toggle(name: string) {
    const next = closed.includes(name) ? closed.filter((c) => c !== name) : [...closed, name];
    setClosed(next);
    localStorage.setItem("empresas-fechadas", JSON.stringify(next));
  }

  const status = (ids: number[]) => {
    const n = waiting(ids);
    return live(ids) ? <Lantern lit size={18} /> : n > 0 && <span className="count" title="Precisam de você">{n}</span>;
  };

  return (
    <aside className="sidebar">
      <div className="brand">
        <Lantern lit={working} size={34} />
        <div>Lanterneiro<small>{working ? "Claude trabalhando" : "Oficina parada"}</small></div>
      </div>
      <button className="btn btn-new" onClick={onNew} title="Ctrl+N" disabled={!repos?.length}>Novo pedido</button>
      <nav>
        <button className={route.view === "home" ? "nav active" : "nav"} onClick={() => nav({ view: "home" })}>
          Todos os pedidos {waiting() > 0 && <span className="count" title="Precisam de você">{waiting()}</span>}
        </button>
      </nav>
      <div className="side-head">
        <span>Projetos</span>
        {!!repos?.length && <button className="link" onClick={() => nav({ view: "projects" })}>Organizar</button>}
      </div>
      {(repos?.length ?? 0) > 7 && (
        <label className="side-search">
          <Icon name="search" />
          <input
            ref={search}
            value={query}
            placeholder="Buscar projeto"
            aria-label="Buscar projeto (Ctrl+K)"
            title="Ctrl+K"
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && found.length) {
                // A mesma ordem em que a lista aparece.
                nav({ view: "repo", id: groups[0].repos[0].id });
                setQuery("");
                search.current?.blur();
              } else if (e.key === "Escape") {
                setQuery("");
                search.current?.blur();
              }
            }}
          />
        </label>
      )}
      <nav className="side-repos">
        {groups.map((g) => {
          const open = !!query || !grouped || !closed.includes(g.name);
          return (
            <div key={g.name} className="side-group">
              {grouped && (
                <button className="side-company" aria-expanded={open} onClick={() => toggle(g.name)}>
                  <Icon name="chevron" className={open ? "turned" : ""} />
                  <span className="clip">{g.name}</span>
                  {!open && (status(g.repos.map((r) => r.id)) || <span className="side-total">{g.repos.length}</span>)}
                </button>
              )}
              {open && g.repos.map((r) => (
                <button key={r.id} className={`nav ${current === r.id ? "active" : ""} ${r.enabled ? "" : "off"}`} onClick={() => nav({ view: "repo", id: r.id })}>
                  <RepoIcon repo={r} />
                  <span className="clip">{r.name}</span>
                  {status([r.id])}
                </button>
              ))}
            </div>
          );
        })}
        {!!query && !found.length && <p className="side-none">Nenhum projeto com esse nome.</p>}
      </nav>
      <nav className="side-foot">
        <button className="nav" onClick={onAdd} disabled={adding}><Icon name="plus" /> {adding ? "Adicionando…" : "Adicionar projeto"}</button>
        <McpButton className="nav" />
        <button className={route.view === "settings" ? "nav active" : "nav"} onClick={() => nav({ view: "settings" })}><Icon name="gear" /> Configurações</button>
      </nav>
    </aside>
  );
}
