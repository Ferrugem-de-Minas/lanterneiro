import type { ReactNode } from "react";
import { lastStep, todosOf } from "../activity";
import { api, errorText } from "../api";
import type { Navigate } from "../App";
import { fmtDate, fmtDuration, fmtRelative, KIND_LABEL } from "../format";
import { useLogs, useMessages, useTick } from "../hooks";
import type { Job, JobStatus, RepoView } from "../types";
import { Answer } from "./Answer";
import { useImage } from "./Attachments";
import { Lantern } from "./Lantern";
import { Markdown } from "./Markdown";
import { RepoIcon } from "./RepoIcon";
import { Badge, toast } from "./ui";

type Props = { job: Job; nav: Navigate; repo?: RepoView };

const fail = (e: unknown) => toast(errorText(e), "bad");
const when = (j: Job) => j.finishedAt ?? j.createdAt;

function Meta({ job, repo, children }: { job: Job; repo?: RepoView; children?: ReactNode }) {
  return (
    <span className="ticket-meta">
      {repo && <><RepoIcon repo={repo} size={18} /><strong>{repo.name}</strong></>}
      <span>{KIND_LABEL[job.kind]}</span>
      {children}
    </span>
  );
}

/** Pergunta, plano ou resposta: dá para resolver sem sair daqui. */
function Ask({ job, nav, repo }: Props) {
  const { messages } = useMessages(job.id);
  const last = messages.filter((m) => m.role === "agent").at(-1);
  const plan = job.planFirst && last?.kind === "plan";
  const open = () => nav({ view: "job", id: job.id });
  const send = (text: string) => api.sendMessage(job.id, text, []).catch(fail);
  return (
    <article className="need need-ask">
      <Meta job={job} repo={repo}><time>{fmtRelative(when(job))}</time></Meta>
      <button className="need-title" onClick={open}>{job.title}</button>
      {last && <div className={plan ? "need-text need-plan" : "need-text"}><Markdown text={last.text} /></div>}
      {plan ? (
        <div className="row gap wrap">
          <button className="btn btn-primary" onClick={() => api.approvePlan(job.id).catch(fail)}>Aprovar e começar</button>
          <button className="btn" onClick={open}>Ler inteiro ou mudar algo</button>
        </div>
      ) : (
        <Answer key={last?.id} questions={last?.meta?.questions ?? []} onSend={send} placeholder={last?.meta?.questions?.length ? "Ou escreva a sua resposta" : "Sua resposta"} />
      )}
    </article>
  );
}

function Review({ job, nav, repo }: Props) {
  const { messages } = useMessages(job.id);
  const shot = messages.filter((m) => m.kind === "preview").at(-1)?.attachments[1];
  const image = useImage(shot);
  const said = messages.filter((m) => m.role === "agent").at(-1);
  const tests = messages.filter((m) => m.kind === "tests").at(-1);
  return (
    <button className="need need-review" onClick={() => nav({ view: "job", id: job.id })}>
      <span className="need-body">
        <Meta job={job} repo={repo}><time>{fmtRelative(when(job))}</time></Meta>
        <span className="need-title">{job.title}</span>
        {said && <span className="need-line">{said.text.replace(/[*_`#]/g, "").split("\n")[0]}</span>}
        <span className="row gap">
          <b>{job.status === "pushed" ? "Abrir o PR" : "Ver o resultado"}</b>
          {tests && <Badge tone={tests.meta?.ok ? "good" : "bad"}>{tests.text}</Badge>}
        </span>
      </span>
      {image && <img src={image} alt="" />}
    </button>
  );
}

function Problem({ job, nav, repo }: Props) {
  return (
    <article className="need need-problem">
      <Meta job={job} repo={repo}><time>{fmtRelative(when(job))}</time></Meta>
      <button className="need-title" onClick={() => nav({ view: "job", id: job.id })}>{job.title}</button>
      {(job.error ?? job.summary) && <p className="need-error">{job.error ?? job.summary}</p>}
      <div className="row gap">
        {job.status === "failed" && <button className="btn btn-small" onClick={() => api.retryJob(job.id).catch(fail)}>Tentar de novo</button>}
        <button className="btn btn-small btn-ghost" onClick={() => nav({ view: "job", id: job.id })}>Ver o que houve</button>
      </div>
    </article>
  );
}

function Running({ job, nav, repo }: Props) {
  const logs = useLogs(job.id);
  useTick(true);
  const step = lastStep(logs, job.worktreePath);
  const todos = todosOf(logs);
  const done = todos.filter((t) => t.status === "completed").length;
  return (
    <button className="ticket is-live" onClick={() => nav({ view: "job", id: job.id })}>
      <Meta job={job} repo={repo} />
      <span className="ticket-title">{job.title}</span>
      <span className="ticket-now">{step ? `${step.verb} ${step.what}`.trim() : "Preparando"}</span>
      {todos.length > 0 && <span className="meter" aria-label={`${done} de ${todos.length} tarefas`}><i style={{ width: `${(done / todos.length) * 100}%` }} /></span>}
      <span className="ticket-foot">
        {fmtDuration(job.startedAt, null)}
        {todos.length > 0 && ` · ${done} de ${todos.length} tarefas`}
      </span>
    </button>
  );
}

function Line({ job, nav, repo, children }: Props & { children?: ReactNode }) {
  return (
    <button className="line" onClick={() => nav({ view: "job", id: job.id })}>
      {repo && <RepoIcon repo={repo} size={20} />}
      <span className="line-title">{job.title}</span>
      <span className="line-when">{children}</span>
    </button>
  );
}

/** O que espera você em destaque; o que anda sozinho ao lado. */
export function Board({ jobs, nav, repos }: { jobs: Job[]; nav: Navigate; repos?: RepoView[] }) {
  const by = (...s: JobStatus[]) => jobs.filter((j) => s.includes(j.status)).sort((a, b) => when(b).localeCompare(when(a)));
  const ask = by("waiting_user");
  const review = by("pr_open", "pushed");
  const problem = by("failed", "no_changes");
  const running = by("running");
  const queued = by("queued").reverse();
  const done = by("merged", "closed", "cancelled").slice(0, 8);
  const total = ask.length + review.length + problem.length;
  const p = (job: Job) => ({ job, nav, repo: repos?.find((r) => r.id === job.repoId) });

  return (
    <div className="desk">
      <section className="needs">
        <h2>Precisa de você {total > 0 && <span>{total}</span>}</h2>
        {ask.map((j) => <Ask key={j.id} {...p(j)} />)}
        {review.map((j) => <Review key={j.id} {...p(j)} />)}
        {problem.map((j) => <Problem key={j.id} {...p(j)} />)}
        {!total && <p className="col-empty">Nada esperando por você.</p>}
      </section>
      <aside className="flow">
        <h2><Lantern lit={running.length > 0} size={20} /> Claude trabalhando</h2>
        {running.map((j) => <Running key={j.id} {...p(j)} />)}
        {!running.length && <p className="col-empty">A oficina está parada.</p>}
        {queued.length > 0 && <h3>Na fila</h3>}
        {queued.map((j) => <Line key={j.id} {...p(j)}>{j.notBefore && `limite de uso, volta ${fmtDate(j.notBefore)}`}</Line>)}
        {done.length > 0 && <h3>Terminados</h3>}
        {done.map((j) => <Line key={j.id} {...p(j)}>{j.status === "merged" ? fmtRelative(when(j)) : "encerrado"}</Line>)}
      </aside>
    </div>
  );
}
