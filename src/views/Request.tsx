import { useEffect, useMemo, useRef, useState } from "react";
import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import { ask } from "@tauri-apps/plugin-dialog";
import { parseDiff, toStep, todosOf, trail, type DiffFile, type Step } from "../activity";
import { api, errorText, events } from "../api";
import type { Navigate } from "../App";
import { Options } from "../components/Answer";
import { Approve, blockReason } from "../components/Approve";
import { Thumb, useAttachments } from "../components/Attachments";
import { Diff } from "../components/Diff";
import { Findings } from "../components/Findings";
import { Lantern } from "../components/Lantern";
import { Markdown } from "../components/Markdown";
import { RepoIcon } from "../components/RepoIcon";
import { Result } from "../components/Result";
import { Icon, StatusBadge, toast } from "../components/ui";
import { fmtDate, fmtDuration, fmtTime, KIND_LABEL } from "../format";
import { useLogs, useMessages, usePrInfo, useTick } from "../hooks";
import type { Job, LogLine, Message, PrComment, RepoView } from "../types";

const fail = (e: unknown) => toast(errorText(e), "bad");

export function RequestView({ id, nav, repos }: { id: number; nav: Navigate; repos: RepoView[] }) {
  const [job, setJob] = useState<Job | null>(null);
  const { messages, reload } = useMessages(id);
  const logs = useLogs(id);
  const [tab, setTab] = useState<"result" | "diff" | "now">("now");
  const [files, setFiles] = useState<DiffFile[] | null>(null);
  const { info, error: infoError, reload: reloadInfo } = usePrInfo(job);

  useEffect(() => {
    api.getJob(id).then(setJob).catch(fail);
    const un = events.onJobUpdated((j) => j.id === id && setJob(j));
    return () => {
      un.then((f) => f());
    };
  }, [id]);

  const running = job?.status === "running";
  const status = job?.status;
  // Mudanças ao vivo enquanto o Claude trabalha; uma leitura basta quando ele para.
  useEffect(() => {
    if (!status) return;
    let alive = true;
    let last: string | null = null;
    const load = () =>
      api.getDiff(id).then((p) => {
        if (!alive || p === last) return;
        last = p;
        setFiles(parseDiff(p));
      }).catch(console.error);
    load();
    const t = running ? setInterval(load, 4000) : undefined;
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, [id, status, running]);

  // Terminou enquanto você olhava: mostra o resultado.
  const before = useRef(status);
  useEffect(() => {
    if (!status) return;
    const done = ["pr_open", "pushed", "merged"].includes(status);
    if (done && (before.current === undefined || before.current === "running")) setTab("result");
    else if (status === "running" && before.current) setTab("now");
    before.current = status;
  }, [status]);

  if (!job) return <p className="muted">Carregando…</p>;

  const repo = repos.find((r) => r.id === job.repoId);
  const reviewable = ["pr_open", "pushed", "merged", "closed"].includes(job.status);
  const scan = job.kind === "vuln_scan";
  const active = job.status === "queued" || running;
  const act = (p: Promise<unknown>) => p.catch(fail);

  async function remove() {
    const ok = await ask("Apagar este pedido e a conversa do Lanterneiro? O PR e a branch no servidor continuam lá.", { title: "Apagar pedido", kind: "warning" });
    if (ok) api.deleteJob(id).then(() => nav({ view: "repo", id: job!.repoId })).catch(fail);
  }

  return (
    <section className="request">
      <header className="request-head">
        <div>
          <p className="crumbs">
            <button className="crumb-repo" onClick={() => nav({ view: "repo", id: job.repoId })}>{repo && <RepoIcon repo={repo} size={20} />}{job.repoName}</button>
            <span>{KIND_LABEL[job.kind]}</span>
            {job.issueUrl && <button className="link" onClick={() => openUrl(job.issueUrl!)}>Issue #{job.issueUrl.split("/").pop()}</button>}
          </p>
          <h1>{job.title}</h1>
          <div className="row gap wrap">
            <StatusBadge status={job.status} stage={job.stage} />
            {job.status === "pr_open" && info && blockReason(info) && <span className="badge badge-warn">{blockReason(info)}</span>}
          </div>
        </div>
        <div className="actions">
          {active && <button className="btn btn-danger" onClick={() => act(api.cancelJob(id))}>Parar</button>}
          {job.status === "waiting_user" && <button className="btn" onClick={() => act(api.cancelJob(id))}>Encerrar pedido</button>}
          {["failed", "cancelled", ...(scan ? ["clean", "no_changes"] : [])].includes(job.status) && (
            <button className="btn" onClick={() => act(api.retryJob(id).then((j) => j.id !== id && nav({ view: "job", id: j.id })))}>Tentar de novo</button>
          )}
          {!active && <button className="btn btn-ghost" onClick={remove}>Apagar</button>}
          {job.prUrl && <button className="btn" onClick={() => openUrl(job.prUrl!)}>Ver PR <Icon name="open" /></button>}
          {job.status === "pr_open" && <Approve job={job} repo={repo} info={info} reload={reloadInfo} />}
        </div>
      </header>

      <div className={job.status === "waiting_user" ? "split is-talk" : "split"}>
        {scan ? <ScanResult job={job} /> : <Chat job={job} messages={messages} reload={reload} comments={info?.comments ?? []} />}
        <aside className="side">
          <div className="tabs" role="tablist">
            {([["result", "Resultado"], ["diff", "Código"], ["now", "Andamento"]] as const).filter(([t]) => t !== "result" || reviewable).map(([t, label]) => (
              <button key={t} role="tab" aria-selected={tab === t} className={tab === t ? "tab active" : "tab"} onClick={() => setTab(t)}>
                {label} {t === "diff" && !!files?.length && <span className="count">{files.length}</span>}
              </button>
            ))}
          </div>
          {tab === "result" && reviewable
            ? <Result job={job} repo={repo} messages={messages} info={info} infoError={infoError} />
            : tab === "diff" ? <Changes files={files} running={running} /> : <Progress job={job} logs={logs} />}
        </aside>
      </div>
    </section>
  );
}

function Changes({ files, running }: { files: DiffFile[] | null; running: boolean }) {
  if (!files) return <p className="muted">Carregando…</p>;
  if (!files.length) return <p className="col-empty">{running ? "Nenhum arquivo mudou até agora." : "Nenhum arquivo mudou."}</p>;
  const sum = (k: "added" | "removed") => files.reduce((n, f) => n + f[k], 0);
  return (
    <>
      <p className="muted">
        {files.length === 1 ? "1 arquivo" : `${files.length} arquivos`} <span className="plus">+{sum("added")}</span> <span className="minus">−{sum("removed")}</span>
        {running && " até agora"}
      </p>
      <Diff files={files} />
    </>
  );
}

function Progress({ job, logs }: { job: Job; logs: LogLine[] }) {
  const running = job.status === "running";
  useTick(running);
  const [raw, setRaw] = useState(false);
  const [follow, setFollow] = useState(true);
  const box = useRef<HTMLDivElement>(null);
  const todos = useMemo(() => todosOf(logs), [logs]);
  const steps = useMemo(() => logs.map((l) => toStep(l, job.worktreePath)).filter((s): s is Step => !!s).slice(-400), [logs, job.worktreePath]);
  useEffect(() => {
    if (follow && box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [steps, logs, follow, raw]);

  return (
    <div className="progress">
      {job.kind !== "vuln_scan" && (
        <ol className="trail">{trail(job).map((s) => <li key={s.label} className={s.state} aria-current={s.state === "now" ? "step" : undefined}>{s.label}</li>)}</ol>
      )}
      {job.notBefore && job.status === "queued" && <div className="callout callout-warn">O limite de uso do Claude acabou. O pedido continua sozinho depois de {fmtDate(job.notBefore)}.</div>}
      {todos.length > 0 && (
        <ul className="todos">{todos.map((t, i) => <li key={i} className={t.status}>{t.text}</li>)}</ul>
      )}
      <div
        className={raw ? "feed raw" : "feed"}
        ref={box}
        onScroll={(e) => {
          const el = e.currentTarget;
          setFollow(el.scrollHeight - el.scrollTop - el.clientHeight < 40);
        }}
      >
        {raw
          ? logs.slice(-1500).map((l) => <div key={l.id} className={`raw-line raw-${l.level}`}><time>{fmtTime(l.ts)}</time><span>{l.text}</span></div>)
          : steps.map((s) => (
              <div key={s.id} className={`step step-${s.kind}`}>
                <time>{fmtTime(s.ts)}</time>
                <span>{s.verb && <b>{s.verb} </b>}{s.verb ? <code>{s.what}</code> : s.what}</span>
              </div>
            ))}
        {!logs.length && <p className="muted">Nada aconteceu ainda.</p>}
      </div>
      <div className="row between small muted">
        <span>
          {job.startedAt ? fmtDuration(job.startedAt, job.finishedAt) : "Ainda não começou"}
          {job.branch && <> em <code>{job.branch}</code></>}
        </span>
        <span className="row gap">
          {job.status === "failed" && job.worktreePath && <button className="link" onClick={() => revealItemInDir(job.worktreePath!).catch(fail)}>Abrir a pasta</button>}
          <button className="link" onClick={() => setRaw(!raw)}>{raw ? "Ver resumo" : "Ver log completo"}</button>
        </span>
      </div>
    </div>
  );
}

function ScanResult({ job }: { job: Job }) {
  const before = job.findingsBefore;
  return (
    <div className="chat">
      <div className="talk">
        {job.error && <div className="callout callout-bad pre">{job.error}</div>}
        {job.summary && <div className="callout">{job.summary}</div>}
        {before && before.findings.length > 0 && <Findings before={before.findings} after={job.findingsAfter?.findings ?? null} />}
        {before && before.skipped.length > 0 && <div className="callout callout-warn">Não verificado por falta de ferramenta: {before.skipped.join(", ")}</div>}
      </div>
    </div>
  );
}

type Entry = { ts: string; m?: Message; c?: PrComment };

function Chat({ job, messages, reload, comments }: { job: Job; messages: Message[]; reload: () => void; comments: PrComment[] }) {
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const files = useAttachments();
  const end = useRef<HTMLDivElement>(null);
  const area = useRef<HTMLTextAreaElement>(null);
  const running = job.status === "running";
  const last = messages.at(-1);
  const lastAgent = last?.role === "user" ? undefined : messages.filter((m) => m.role === "agent").at(-1);
  const questions = job.status === "queued" || running ? [] : lastAgent?.meta?.questions ?? [];
  const sent = new Set(messages.flatMap((m) => m.meta?.comments ?? []));
  const fresh = comments.filter((c) => !sent.has(c.id));
  const list: Entry[] = [
    ...messages.filter((m) => m.kind !== "preview").map((m) => ({ ts: m.ts, m })),
    ...comments.map((c) => ({ ts: c.createdAt, c })),
  ].sort((a, b) => new Date(a.ts).getTime() - new Date(b.ts).getTime());

  useEffect(() => {
    end.current?.scrollIntoView({ block: "end" });
  }, [list.length, running]);

  async function send(value = text) {
    if (sending || (!value.trim() && !files.paths.length)) return;
    setSending(true);
    try {
      await api.sendMessage(job.id, value, files.paths);
      setText("");
      files.clear();
      reload();
    } catch (e) {
      fail(e);
    } finally {
      setSending(false);
    }
  }

  const plan = job.status === "waiting_user" && job.planFirst && last?.kind === "plan";
  const hint = running
    ? "Pode escrever: o Claude lê assim que terminar o que está fazendo."
    : plan
      ? "Quer mudar algo no plano? Escreva aqui."
      : job.status === "waiting_user"
        ? "Sua resposta"
        : job.status === "merged" || job.status === "closed"
          ? "Pedir mais alguma coisa (abre um PR novo)"
          : "Pedir um ajuste ou tirar uma dúvida";

  return (
    <div className="chat">
      <div className="talk">
        <div className="talk-space" />
        {list.map(({ m, c }) => (m ? <Bubble key={m.id} m={m} running={running} quiet={m === lastAgent && questions.length > 0} /> : <Comment key={c!.id} c={c!} />))}
        {questions.length > 0 && <div className="asked"><Options questions={questions} text={text} onPick={(t) => {
          setText(t);
          area.current?.focus();
        }} /></div>}
        {fresh.length > 0 && !running && job.status === "pr_open" && (
          <button className="btn approve" onClick={() => api.resolveComments(job.id, fresh).then(reload).catch(fail)}>
            {fresh.length === 1 ? "Pedir ao Claude para resolver o comentário" : `Pedir ao Claude para resolver os ${fresh.length} comentários`}
          </button>
        )}
        {plan && <button className="btn btn-primary approve" onClick={() => api.approvePlan(job.id).then(reload).catch(fail)}>Aprovar e começar</button>}
        {running && <div className="typing"><Lantern lit size={26} /> {job.stage === "testando" ? "Rodando os testes do projeto" : job.planFirst ? "Estudando o projeto para montar o plano" : "Trabalhando no seu pedido"}</div>}
        {job.status === "queued" && <div className="typing"><Lantern lit={false} size={26} /> Na fila, começa assim que houver vaga</div>}
        <div ref={end} />
      </div>
      <form className="reply" onSubmit={(e) => { e.preventDefault(); send(); }}>
        <textarea
          ref={area}
          rows={2}
          value={text}
          placeholder={hint}
          aria-label="Mensagem para o Claude"
          onChange={(e) => setText(e.target.value)}
          onPaste={files.onPaste}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault();
              send();
            }
          }}
        />
        {files.list}
        <div className="composer-foot">
          {files.button}
          <button className="btn btn-primary push" disabled={sending || (!text.trim() && !files.paths.length)}>Enviar</button>
        </div>
      </form>
    </div>
  );
}

/** Comentário de revisão feito no PR, no site. */
function Comment({ c }: { c: PrComment }) {
  return (
    <div className="bubble comment">
      <strong className="bubble-tag">{c.author} comentou no PR</strong>
      {c.place && <code className="comment-place">{c.place}</code>}
      <Markdown text={c.body} />
      <time title={fmtDate(c.createdAt)}><button className="link" onClick={() => openUrl(c.url)}>Ver no PR</button></time>
    </div>
  );
}

function Bubble({ m, running, quiet }: { m: Message; running: boolean; quiet?: boolean }) {
  if (m.role === "app") {
    const tone = m.kind === "error" || m.meta?.ok === false ? "bad" : m.kind === "tests" ? "good" : "";
    return (
      <div className={`event ${tone}`}>
        {m.kind === "error" ? <span className="pre">{m.text}</span> : <Markdown text={m.text} />}
        {m.kind === "pr" && m.meta?.draft && <span className="muted">(rascunho, porque os testes falharam)</span>}
        {m.meta?.url && <button className="link" onClick={() => openUrl(m.meta!.url!)}>Abrir PR</button>}
        {m.meta?.tail && <details><summary>Ver a saída de <code>{m.meta.command}</code></summary><pre>{m.meta.tail}</pre></details>}
      </div>
    );
  }
  const you = m.role === "user";
  return (
    <div className={you ? "bubble you" : "bubble"}>
      {m.kind === "plan" && <strong className="bubble-tag">Plano</strong>}
      {m.kind === "review" ? <p>Resolva os comentários do PR.</p> : you ? <p className="pre">{m.text}</p> : <Markdown text={m.text} />}
      {m.attachments.length > 0 && <div className="thumbs">{m.attachments.map((a) => <Thumb key={a} path={a} />)}</div>}
      {!quiet && m.meta?.questions?.map((q) => <p key={q.question}><strong>{q.question}</strong></p>)}
      <time title={fmtDate(m.ts)}>{you && !m.handled ? (running ? "esperando o Claude ler" : "na fila") : fmtTime(m.ts).slice(0, 5)}</time>
    </div>
  );
}
