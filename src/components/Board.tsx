import type { ReactNode } from "react";
import { lastStep, todosOf } from "../activity";
import type { Navigate } from "../App";
import { fmtDate, fmtDuration, fmtRelative, KIND_LABEL } from "../format";
import { useLogs, useTick } from "../hooks";
import type { Job, JobStatus } from "../types";
import { Lantern } from "./Lantern";

type Props = { job: Job; nav: Navigate; showRepo: boolean };

const ASK: Partial<Record<JobStatus, string>> = {
  waiting_user: "Responder",
  pr_open: "Revisar",
  pushed: "Abrir o PR",
  failed: "Ver o que houve",
  no_changes: "Ver o motivo",
};

function Card({ job, nav, showRepo, children, className = "" }: Props & { children?: ReactNode; className?: string }) {
  return (
    <button className={`ticket ${className}`} onClick={() => nav({ view: "job", id: job.id })}>
      <span className="ticket-meta">
        {showRepo && <strong>{job.repoName}</strong>}
        <span>{KIND_LABEL[job.kind]}</span>
      </span>
      <span className="ticket-title">{job.title}</span>
      {children}
    </button>
  );
}

function Running(p: Props) {
  const logs = useLogs(p.job.id);
  useTick(true);
  const step = lastStep(logs, p.job.worktreePath);
  const todos = todosOf(logs);
  const done = todos.filter((t) => t.status === "completed").length;
  return (
    <Card {...p} className="is-live">
      <span className="ticket-now">{step ? `${step.verb} ${step.what}`.trim() : "Preparando"}</span>
      {todos.length > 0 && <span className="meter" aria-label={`${done} de ${todos.length} tarefas`}><i style={{ width: `${(done / todos.length) * 100}%` }} /></span>}
      <span className="ticket-foot">
        {fmtDuration(p.job.startedAt, null)}
        {todos.length > 0 && ` · ${done} de ${todos.length} tarefas`}
      </span>
    </Card>
  );
}

export function Board({ jobs, nav, showRepo = true }: { jobs: Job[]; nav: Navigate; showRepo?: boolean }) {
  const by = (...s: JobStatus[]) => jobs.filter((j) => s.includes(j.status));
  const when = (j: Job) => j.finishedAt ?? j.createdAt;
  const mine = by("waiting_user", "failed", "no_changes", "pr_open", "pushed").sort((a, b) => {
    const pr = (j: Job) => (j.status === "waiting_user" ? 0 : 1);
    return pr(a) - pr(b) || when(b).localeCompare(when(a));
  });
  const running = by("running");
  const queued = by("queued").reverse();
  const done = by("merged", "closed", "cancelled").slice(0, 12);

  return (
    <div className="board">
      <section>
        <h2>Precisa de você <span>{mine.length}</span></h2>
        {mine.map((j) => (
          <Card key={j.id} job={j} nav={nav} showRepo={showRepo} className={j.status === "failed" ? "is-bad" : "is-mine"}>
            {j.status !== "pr_open" && (j.error ?? j.summary) && <span className="ticket-now">{j.error ?? j.summary}</span>}
            <span className="ticket-foot">
              <b>{ASK[j.status]}</b>
              <span>{j.prDraft && j.status === "pr_open" ? "testes falhando" : fmtRelative(when(j))}</span>
            </span>
          </Card>
        ))}
        {!mine.length && <p className="col-empty">Nada esperando por você.</p>}
      </section>
      <section>
        <h2><Lantern lit={running.length > 0} size={20} /> Claude trabalhando <span>{running.length}</span></h2>
        {running.map((j) => <Running key={j.id} job={j} nav={nav} showRepo={showRepo} />)}
        {!running.length && <p className="col-empty">A oficina está parada.</p>}
        {queued.length > 0 && <h3>Na fila</h3>}
        {queued.map((j) => (
          <Card key={j.id} job={j} nav={nav} showRepo={showRepo}>
            {j.notBefore && <span className="ticket-foot">limite de uso atingido, volta {fmtDate(j.notBefore)}</span>}
          </Card>
        ))}
      </section>
      <section>
        <h2>Prontos</h2>
        {done.map((j) => (
          <Card key={j.id} job={j} nav={nav} showRepo={showRepo} className={j.status === "merged" ? "is-done" : "is-off"}>
            <span className="ticket-foot">{j.status === "merged" ? "No projeto" : "Encerrado"} · {fmtRelative(when(j))}</span>
          </Card>
        ))}
        {!done.length && <p className="col-empty">Os pedidos aceitos aparecem aqui.</p>}
      </section>
    </div>
  );
}
