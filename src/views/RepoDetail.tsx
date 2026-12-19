import { useEffect, useState } from "react";
import { ask } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { api, errorText } from "../api";
import type { Navigate } from "../App";
import { JobList } from "../components/JobList";
import { Badge, Field, Toggle, toast } from "../components/ui";
import { fmtDate, PROVIDER_LABEL } from "../format";
import { useJobs } from "../hooks";
import type { JobKind, RepoView } from "../types";

export function RepoDetailView({ id, repos, nav }: { id: number; repos: RepoView[]; nav: Navigate }) {
  const repo = repos.find((r) => r.id === id);
  const { jobs } = useJobs(id, 100);

  if (!repo) {
    return (
      <section>
        <button className="link" onClick={() => nav({ view: "repos" })}>← Repositórios</button>
        <p className="muted">Repositório não encontrado.</p>
      </section>
    );
  }

  return (
    <section>
      <button className="link" onClick={() => nav({ view: "repos" })}>← Repositórios</button>
      <header className="page-head">
        <div>
          <h1>{repo.name}</h1>
          <p className="muted mono small">
            {repo.path} · {repo.remoteUrl ?? "sem remote"}
          </p>
        </div>
        <div className="actions">
          <Badge>{PROVIDER_LABEL[repo.provider]}</Badge>
          <button className="btn" onClick={() => revealItemInDir(repo.path).catch((e) => toast(errorText(e), "bad"))}>
            Abrir pasta
          </button>
          <button
            className="btn btn-primary"
            disabled={!repo.enabled}
            onClick={() =>
              api
                .scanRepo(repo.id)
                .then((j) => toast(j ? "Varredura na fila." : "Já existe uma varredura pendente.", "info"))
                .catch((e) => toast(errorText(e), "bad"))
            }
          >
            Escanear agora
          </button>
        </div>
      </header>

      <div className="grid-2">
        <RequestForm repo={repo} />
        <RepoSettings repo={repo} nav={nav} />
      </div>

      <h2>Histórico</h2>
      <JobList jobs={jobs} nav={nav} showRepo={false} />
    </section>
  );
}

function RequestForm({ repo }: { repo: RepoView }) {
  const [kind, setKind] = useState<JobKind>("feature");
  const [title, setTitle] = useState("");
  const [description, setDescription] = useState("");
  const [sending, setSending] = useState(false);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setSending(true);
    try {
      await api.createRequest(repo.id, kind, title, description);
      toast("Pedido na fila. Você recebe uma notificação quando o PR estiver pronto.", "good");
      setTitle("");
      setDescription("");
    } catch (err) {
      toast(errorText(err), "bad");
    } finally {
      setSending(false);
    }
  }

  return (
    <form className="card" onSubmit={submit}>
      <h3>Novo pedido</h3>
      <div className="segmented" role="radiogroup" aria-label="Tipo de pedido">
        {(["feature", "bugfix"] as JobKind[]).map((k) => (
          <button type="button" key={k} role="radio" aria-checked={kind === k} className={kind === k ? "seg active" : "seg"} onClick={() => setKind(k)}>
            {k === "feature" ? "Feature" : "Correção de bug"}
          </button>
        ))}
      </div>
      <Field label="Título">
        <input
          className="input"
          required
          value={title}
          onChange={(e) => setTitle(e.target.value)}
          placeholder={kind === "feature" ? "Ex.: exportar relatório em CSV" : "Ex.: login falha com e-mail em maiúsculas"}
        />
      </Field>
      <Field
        label="Descrição"
        hint={kind === "feature" ? "O que deve acontecer, critérios de aceite, telas ou arquivos envolvidos." : "Como reproduzir, o que era esperado e o que acontece."}
      >
        <textarea className="input" rows={7} value={description} onChange={(e) => setDescription(e.target.value)} />
      </Field>
      <div className="form-foot">
        <span className="muted small">O Claude trabalha numa branch separada e abre um PR. Nada vai para a {repo.defaultBranch ?? "branch padrão"}.</span>
        <button className="btn btn-primary" disabled={sending || !repo.enabled || !title.trim()}>
          {sending ? "Enviando…" : "Enviar pedido"}
        </button>
      </div>
    </form>
  );
}

function RepoSettings({ repo, nav }: { repo: RepoView; nav: Navigate }) {
  const [form, setForm] = useState({
    name: repo.name,
    defaultBranch: repo.defaultBranch ?? "",
    testCommand: repo.testCommand ?? "",
    notes: repo.notes ?? "",
  });
  useEffect(() => {
    setForm({ name: repo.name, defaultBranch: repo.defaultBranch ?? "", testCommand: repo.testCommand ?? "", notes: repo.notes ?? "" });
  }, [repo.id, repo.name, repo.defaultBranch, repo.testCommand, repo.notes]);

  const save = (patch: Parameters<typeof api.updateRepo>[1], msg = "Salvo.") =>
    api.updateRepo(repo.id, patch).then(() => toast(msg, "good")).catch((e) => toast(errorText(e), "bad"));

  async function remove() {
    const ok = await ask(`Remover ${repo.name} do Repo Maintainer? A pasta e o repositório não são apagados.`, { title: "Remover repositório", kind: "warning" });
    if (!ok) return;
    try {
      await api.removeRepo(repo.id);
      nav({ view: "repos" });
    } catch (e) {
      toast(errorText(e), "bad");
    }
  }

  return (
    <form
      className="card"
      onSubmit={(e) => {
        e.preventDefault();
        save(form);
      }}
    >
      <h3>Configuração</h3>
      <Toggle checked={repo.enabled} onChange={(v) => save({ enabled: v }, v ? "Repositório ativado." : "Repositório desativado.")} label="Ativo" />
      <Toggle
        checked={repo.scanEnabled}
        onChange={(v) => save({ scanEnabled: v }, v ? "Varredura semanal ligada." : "Varredura semanal desligada.")}
        label="Varredura semanal de vulnerabilidades"
      />
      <Field label="Nome">
        <input className="input" value={form.name} onChange={(e) => setForm({ ...form, name: e.target.value })} />
      </Field>
      <Field label="Branch padrão" hint="Vazio = detectar pelo origin/HEAD. Os PRs apontam para ela.">
        <input className="input mono" value={form.defaultBranch} onChange={(e) => setForm({ ...form, defaultBranch: e.target.value })} placeholder="main" />
      </Field>
      <Field label="Comando de verificação" hint="Rodado pelo app antes de abrir o PR. Se falhar, o PR sai como rascunho.">
        <input className="input mono" value={form.testCommand} onChange={(e) => setForm({ ...form, testCommand: e.target.value })} placeholder="npm ci && npm test" />
      </Field>
      <Field label="Instruções para o Claude" hint="Convenções, pastas a evitar, versões que não podem mudar…">
        <textarea className="input" rows={3} value={form.notes} onChange={(e) => setForm({ ...form, notes: e.target.value })} />
      </Field>
      <div className="form-foot">
        <span className="muted small">Última varredura: {fmtDate(repo.lastScanAt)}</span>
        <div className="actions">
          <button type="button" className="btn btn-danger" onClick={remove}>
            Remover
          </button>
          <button className="btn btn-primary">Salvar</button>
        </div>
      </div>
    </form>
  );
}
