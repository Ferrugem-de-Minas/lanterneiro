import { useState } from "react";
import type { Navigate } from "../App";
import { JobList } from "../components/JobList";
import { useJobs } from "../hooks";
import type { JobStatus } from "../types";

const FILTERS: { id: string; label: string; statuses?: JobStatus[] }[] = [
  { id: "all", label: "Tudo" },
  { id: "review", label: "Para revisar", statuses: ["pr_open", "pushed", "no_changes"] },
  { id: "active", label: "Em andamento", statuses: ["queued", "running"] },
  { id: "failed", label: "Falhas", statuses: ["failed"] },
  { id: "done", label: "Concluídos", statuses: ["clean", "merged", "closed", "cancelled"] },
];

export function JobsView({ nav }: { nav: Navigate }) {
  const { jobs } = useJobs(undefined, 500);
  const [filter, setFilter] = useState("all");
  const f = FILTERS.find((x) => x.id === filter)!;
  const shown = f.statuses ? jobs.filter((j) => f.statuses!.includes(j.status)) : jobs;

  return (
    <section>
      <header className="page-head">
        <div>
          <h1>Atividade</h1>
          <p className="muted">Varreduras, pedidos de feature e correções de bug de todos os repositórios.</p>
        </div>
      </header>
      <div className="tabs" role="tablist">
        {FILTERS.map((x) => {
          const n = x.statuses ? jobs.filter((j) => x.statuses!.includes(j.status)).length : jobs.length;
          return (
            <button key={x.id} role="tab" aria-selected={filter === x.id} className={filter === x.id ? "tab active" : "tab"} onClick={() => setFilter(x.id)}>
              {x.label} <span className="count">{n}</span>
            </button>
          );
        })}
      </div>
      <JobList jobs={shown} nav={nav} />
    </section>
  );
}
