import { useEffect, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { api, errorText } from "../api";
import { usePreview } from "../hooks";
import type { Job, Message, Preview, PreviewRun, PrInfo, RepoView, Version } from "../types";
import { useImage } from "./Attachments";
import { Field, Icon, toast, Toggle } from "./ui";

const fail = (e: unknown) => toast(errorText(e), "bad");

/** O que mudou para quem usa: imagens, o projeto aberto e o que falta para aprovar. */
export function Result({ job, repo, messages, info, infoError }: { job: Job; repo?: RepoView; messages: Message[]; info: PrInfo | null; infoError: string | null }) {
  const preview = usePreview(job.id);
  const shots = messages.filter((m) => m.kind === "preview").at(-1);
  const live = job.status === "pr_open" || job.status === "pushed";
  const [setup, setSetup] = useState(false);
  return (
    <div className="result">
      {shots && <Compare shots={shots} />}
      {live && repo && (repo.runCommand && !setup
        ? <Versions job={job} preview={preview} shots={!!shots} onSetup={() => setSetup(true)} />
        : <RunSetup repo={repo} job={job} onDone={() => setSetup(false)} canCancel={setup} />)}
      {job.status === "pr_open" && <Checklist messages={messages} info={info} error={infoError} job={job} />}
      {!live && !shots && <p className="col-empty">Este pedido não tem imagens do resultado. As mudanças estão na aba Código.</p>}
    </div>
  );
}

function Compare({ shots }: { shots: Message }) {
  const before = useImage(shots.attachments[0]);
  const after = useImage(shots.attachments[1]);
  const [cut, setCut] = useState(50);
  if (!before || !after) return <div className="compare is-loading" />;
  return (
    <figure className="compare-box">
      {shots.meta?.same ? (
        <div className="compare"><img src={after} alt="Página depois da mudança" /></div>
      ) : (
        <div className="compare" style={{ "--cut": `${cut}%` } as React.CSSProperties}>
          <img src={before} alt="Página antes da mudança" />
          <img src={after} alt="Página depois da mudança" className="compare-after" />
          <span className="compare-tag">Antes</span>
          <span className="compare-tag is-after">Depois</span>
          <span className="compare-bar" />
          <input type="range" min={0} max={100} value={cut} onChange={(e) => setCut(Number(e.target.value))} aria-label="Arraste para comparar antes e depois" />
        </div>
      )}
      <figcaption className="muted small">
        {shots.meta?.same ? "A página ficou igual nesta tela. A mudança pode depender de login, de dados ou de uma ação." : "Arraste a divisória para comparar."} Página <code>{shots.meta?.path}</code>
      </figcaption>
    </figure>
  );
}

function Versions({ job, preview, shots, onSetup }: { job: Job; preview: Preview | null; shots: boolean; onSetup: () => void }) {
  return (
    <section className="versions">
      <VersionRow job={job} version="after" run={preview?.after ?? null} main />
      <VersionRow job={job} version="before" run={preview?.before ?? null} />
      <div className="row gap wrap small">
        {preview?.capturing
          ? <span className="muted">Tirando as imagens de antes e depois. Isso abre o projeto duas vezes e pode demorar.</span>
          : <button className="link" onClick={() => api.capturePreview(job.id).catch(fail)}>{shots ? "Tirar as imagens de novo" : "Tirar imagens de antes e depois"}</button>}
        <button className="link" onClick={onSetup}>Mudar como o projeto abre</button>
      </div>
      {preview?.note && !preview.capturing && <div className="callout callout-warn pre">{preview.note}</div>}
    </section>
  );
}

function VersionRow({ job, version, run, main }: { job: Job; version: Version; run: PreviewRun | null; main?: boolean }) {
  const [wanted, setWanted] = useState(false);
  const ready = run?.status === "ready";
  useEffect(() => {
    if (!wanted || !ready) return;
    setWanted(false);
    api.openPreview(job.id, version).catch(fail);
  }, [wanted, ready, job.id, version]);
  const name = version === "after" ? "Versão nova" : "Versão atual";
  const open = () => {
    if (ready) return void api.openPreview(job.id, version).catch(fail);
    setWanted(true);
    api.startPreview(job.id, version).catch((e) => {
      setWanted(false);
      fail(e);
    });
  };
  const text = !run
    ? version === "after" ? "Abra e teste o projeto com a mudança." : "O projeto sem a mudança, para comparar."
    : { starting: "Abrindo. Na primeira vez as dependências são instaladas.", ready: "Aberta. Feche a janela para parar.", done: "O comando terminou.", failed: "Não abriu. Veja a saída abaixo." }[run.status];
  const busy = run?.status === "starting";
  return (
    <div className="version">
      <div className="version-row">
        <div><strong>{name}</strong><p className="muted">{text}</p></div>
        {ready && run.url && <button className="btn btn-ghost" onClick={() => openUrl(run.url!).catch(fail)}>No navegador</button>}
        {(busy || ready) && <button className="btn" onClick={() => { setWanted(false); api.stopPreview(job.id, version); }}>Parar</button>}
        {!busy && <button className={main ? "btn btn-primary" : "btn"} onClick={open}>{ready ? "Mostrar" : run?.status === "failed" ? "Tentar de novo" : "Abrir"}</button>}
      </div>
      {run && !ready && (
        <details open={run.status === "failed" || run.status === "done"}>
          <summary>Saída do comando</summary>
          <pre>{run.output.trim().split("\n").slice(-40).join("\n")}</pre>
        </details>
      )}
    </div>
  );
}

/** Primeira vez: como este projeto abre. */
function RunSetup({ repo, job, onDone, canCancel }: { repo: RepoView; job: Job; onDone: () => void; canCancel: boolean }) {
  const [command, setCommand] = useState(repo.runCommand ?? "");
  const [found, setFound] = useState<string[]>([]);
  const [files, setFiles] = useState<string[]>(repo.runFiles?.split("\n").filter(Boolean) ?? []);
  const [auto, setAuto] = useState(repo.autoPreview);
  useEffect(() => {
    api.suggestRun(repo.id).then((s) => {
      setFound(s.files);
      setCommand((c) => c || (s.command ?? ""));
    }).catch(console.error);
  }, [repo.id]);
  const options = [...new Set([...files, ...found])];
  async function save() {
    try {
      await api.updateRepo(repo.id, { runCommand: command, runFiles: files.join("\n"), autoPreview: auto });
      onDone();
      if (job.previewPath) api.capturePreview(job.id).catch(fail);
    } catch (e) {
      fail(e);
    }
  }
  return (
    <form className="run-setup" onSubmit={(e) => { e.preventDefault(); save(); }}>
      <h3>Veja o resultado funcionando</h3>
      <p className="muted">O Lanterneiro abre o projeto com a mudança numa cópia separada, sem tocar na sua pasta.</p>
      <Field label="Comando que abre este projeto" hint="Use $PORT se o comando precisar do número da porta.">
        <input className="input mono" value={command} onChange={(e) => setCommand(e.target.value)} placeholder="npm install && npm run dev" />
      </Field>
      {options.length > 0 && (
        <fieldset>
          <legend className="field-label">Copiar da sua pasta</legend>
          {options.map((f) => (
            <label key={f} className="check"><input type="checkbox" checked={files.includes(f)} onChange={(e) => setFiles(e.target.checked ? [...files, f] : files.filter((x) => x !== f))} /> <code>{f}</code></label>
          ))}
          <p className="field-hint">Só marque se ele não aponta para dados reais: o projeto vai rodar com estas configurações.</p>
        </fieldset>
      )}
      <Toggle checked={auto} onChange={setAuto} label="Tirar imagens de antes e depois quando um pedido ficar pronto" />
      <div className="row gap">
        <button className="btn btn-primary" disabled={!command.trim()}>Salvar</button>
        {canCancel && <button type="button" className="btn btn-ghost" onClick={onDone}>Cancelar</button>}
      </div>
    </form>
  );
}

function Checklist({ job, messages, info, error }: { job: Job; messages: Message[]; info: PrInfo | null; error: string | null }) {
  const tests = messages.filter((m) => m.kind === "tests").at(-1);
  const c = info?.checks;
  const total = c ? c.passed + c.running + c.failed.length : 0;
  type Row = { tone: "good" | "bad" | "wait"; text: string; action?: React.ReactNode };
  const rows: Row[] = [
    tests ? { tone: tests.meta?.ok ? "good" : "bad", text: tests.text } : { tone: "wait", text: "Este projeto não tem comando de testes" },
  ];
  if (c && total > 0) {
    rows.push(c.failed.length
      ? { tone: "bad", text: `Falhou no servidor: ${c.failed.join(", ")}` }
      : c.running ? { tone: "wait", text: "O servidor ainda está verificando" } : { tone: "good", text: "As verificações do servidor passaram" });
  }
  if (info?.merge === "conflict") {
    rows.push({ tone: "bad", text: `Conflito com a ${info.base}: o mesmo trecho mudou lá`, action: <button className="btn btn-small" onClick={() => api.resolveConflicts(job.id).catch(fail)}>Pedir ao Claude para resolver</button> });
  } else if (info?.merge === "clean") rows.push({ tone: "good", text: `Sem conflito com a ${info.base}` });
  else if (info?.merge === "blocked") rows.push({ tone: "wait", text: "Uma regra do repositório ainda segura este PR, como a aprovação de outra pessoa" });
  if (error) rows.push({ tone: "bad", text: `Não foi possível consultar o PR: ${error}` });
  return (
    <section className="checklist">
      <h3>Antes de aprovar</h3>
      <ul>
        {rows.map((r) => (
          <li key={r.text} className={`is-${r.tone}`}><Icon name={r.tone === "good" ? "check" : r.tone === "bad" ? "alert" : "dots"} /><span>{r.text}</span>{r.action}</li>
        ))}
        {!info && !error && <li className="is-wait"><Icon name="dots" /><span>Consultando o PR</span></li>}
      </ul>
    </section>
  );
}
