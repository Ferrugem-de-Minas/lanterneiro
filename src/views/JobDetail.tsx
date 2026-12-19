import { useEffect, useRef, useState } from "react";
import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import { api, errorText, events } from "../api";
import type { Navigate } from "../App";
import { Badge, StatusBadge, toast } from "../components/ui";
import { fmtDate, fmtDuration, fmtTime, KIND_LABEL, SEVERITY_LABEL, SEVERITY_TONE } from "../format";
import type { Finding, Job, LogLine } from "../types";

export function JobDetailView({ id, nav }: { id: number; nav: Navigate }) {
  const [job, setJob] = useState<Job | null>(null);
  const [logs, setLogs] = useState<LogLine[]>([]);
  const [follow, setFollow] = useState(true);
  const logRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let alive = true;
    api.getJob(id).then((j) => alive && setJob(j)).catch((e) => toast(errorText(e), "bad"));
    api.getJobLogs(id).then((l) => alive && setLogs(l));
    const un1 = events.onJobUpdated((j) => j.id === id && setJob(j));
    const un2 = events.onJobLog((l) => {
      if (l.jobId !== id) return;
      setLogs((prev) => (prev.length && prev[prev.length - 1].id >= l.id ? prev : [...prev, l]));
    });
    return () => {
      alive = false;
      un1.then((f) => f());
      un2.then((f) => f());
    };
  }, [id]);

  useEffect(() => {
    if (follow && logRef.current) logRef.current.scrollTop = logRef.current.scrollHeight;
  }, [logs, follow]);

  if (!job) return <p className="muted">Carregando…</p>;

  const active = job.status === "queued" || job.status === "running";
  const act = (p: Promise<unknown>, msg: string) => p.then(() => toast(msg, "info")).catch((e) => toast(errorText(e), "bad"));

  return (
    <section>
      <button className="link" onClick={() => nav({ view: "jobs" })}>← Atividade</button>
      <header className="page-head">
        <div>
          <div className="row gap">
            <Badge tone={job.kind === "vuln_scan" ? "warn" : "info"}>{KIND_LABEL[job.kind]}</Badge>
            <StatusBadge status={job.status} stage={job.stage} />
            {job.prDraft && <Badge tone="warn">rascunho</Badge>}
          </div>
          <h1>{job.title}</h1>
          <p className="muted">
            <button className="link" onClick={() => nav({ view: "repo", id: job.repoId })}>{job.repoName}</button>
            {" · "}criado {fmtDate(job.createdAt)}
            {job.startedAt && ` · duração ${fmtDuration(job.startedAt, job.finishedAt)}`}
            {job.costUsd != null && job.costUsd > 0 && ` · custo estimado US$ ${job.costUsd.toFixed(2)}`}
          </p>
        </div>
        <div className="actions">
          {job.prUrl && (
            <button className="btn btn-primary" onClick={() => openUrl(job.prUrl!)}>
              Abrir PR para revisar
            </button>
          )}
          {active && (
            <button className="btn btn-danger" onClick={() => act(api.cancelJob(job.id), "Cancelamento enviado.")}>
              Cancelar
            </button>
          )}
          {!active && (
            <button className="btn" onClick={() => api.retryJob(job.id).then((j) => nav({ view: "job", id: j.id })).catch((e) => toast(errorText(e), "bad"))}>
              Rodar de novo
            </button>
          )}
          {!active && job.worktreePath && job.status === "failed" && (
            <button className="btn" onClick={() => revealItemInDir(job.worktreePath!).catch((e) => toast(errorText(e), "bad"))}>
              Abrir worktree
            </button>
          )}
          {!active && (
            <button className="btn btn-ghost" onClick={() => api.deleteJob(job.id).then(() => nav({ view: "jobs" })).catch((e) => toast(errorText(e), "bad"))}>
              Apagar do histórico
            </button>
          )}
        </div>
      </header>

      {job.notBefore && job.status === "queued" && (
        <div className="callout callout-warn">Limite de uso do Claude atingido. O job volta a rodar depois de {fmtDate(job.notBefore)}.</div>
      )}
      {job.error && <div className="callout callout-bad mono pre">{job.error}</div>}
      {job.summary && <div className="callout">{job.summary}</div>}
      {job.description && (
        <details className="card" open={job.kind !== "vuln_scan"}>
          <summary>Pedido</summary>
          <p className="pre">{job.description}</p>
        </details>
      )}
      {job.branch && (
        <p className="muted small">
          Branch <code>{job.branch}</code>
        </p>
      )}

      {job.findingsBefore && job.findingsBefore.findings.length > 0 && (
        <Findings before={job.findingsBefore.findings} after={job.findingsAfter?.findings ?? null} />
      )}
      {job.findingsBefore && job.findingsBefore.skipped.length > 0 && (
        <div className="callout callout-warn">Não auditado por falta de ferramenta: {job.findingsBefore.skipped.join(", ")}</div>
      )}

      <div className="log-head">
        <h2>Log</h2>
        <label className="check small">
          <input type="checkbox" checked={follow} onChange={(e) => setFollow(e.target.checked)} />
          Acompanhar
        </label>
      </div>
      <div className="log" ref={logRef}>
        {logs.length === 0 && <div className="muted">Sem saída ainda.</div>}
        {logs.map((l) => (
          <div key={l.id} className={`log-line log-${l.level}`}>
            <span className="log-ts">{fmtTime(l.ts)}</span>
            <span className="log-text">{l.text}</span>
          </div>
        ))}
      </div>
    </section>
  );
}

function Findings({ before, after }: { before: Finding[]; after: Finding[] | null }) {
  const key = (f: Finding) => `${f.manifest}|${f.package.toLowerCase()}|${f.id}`;
  const remaining = after ? new Set(after.map(key)) : null;
  return (
    <>
      <h2>Vulnerabilidades ({before.length})</h2>
      <div className="table-wrap">
        <table className="table">
          <thead>
            <tr>
              <th>Pacote</th>
              <th>Advisory</th>
              <th>Severidade</th>
              <th>Arquivo</th>
              <th>Correção</th>
              {remaining && <th>Resultado</th>}
            </tr>
          </thead>
          <tbody>
            {before.map((f) => (
              <tr key={key(f)}>
                <td>
                  <span className="mono">{f.package}</span> <span className="muted">{f.installed ?? f.affectedRange ?? ""}</span>
                  {f.title && <div className="muted small">{f.title}</div>}
                </td>
                <td>
                  {f.url ? (
                    <button className="link mono" onClick={() => openUrl(f.url!)}>
                      {f.id}
                    </button>
                  ) : (
                    <span className="mono">{f.id}</span>
                  )}
                </td>
                <td>
                  <Badge tone={SEVERITY_TONE[f.severity]}>{SEVERITY_LABEL[f.severity]}</Badge>
                </td>
                <td className="mono small">{f.manifest}</td>
                <td className="small">{f.fixHint ?? (f.fixedVersions.length ? f.fixedVersions.join(", ") : "—")}</td>
                {remaining && <td>{remaining.has(key(f)) ? <Badge tone="warn">pendente</Badge> : <Badge tone="good">corrigida</Badge>}</td>}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}
