import { useEffect, useState } from "react";
import { ask } from "@tauri-apps/plugin-dialog";
import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import { api, errorText } from "../api";
import type { Navigate } from "../App";
import { JobList } from "../components/JobList";
import { Board } from "../components/Board";
import { Composer, type Draft } from "../components/Composer";
import { RepoIcon } from "../components/RepoIcon";
import { IconButton } from "./Projects";
import { byCompany, NO_COMPANY } from "../companies";
import { Field, Toggle, toast } from "../components/ui";
import { fmtRelative, PROVIDER_LABEL } from "../format";
import { useJobs } from "../hooks";
import type { Issue, Job, RepoView } from "../types";

type Tab = "requests" | "issues" | "security" | "settings";

export function RepoDetailView({ id, repos, nav }: { id: number; repos: RepoView[]; nav: Navigate }) {
  const repo = repos.find((r) => r.id === id);
  const { jobs } = useJobs(id, 200);
  const [tab, setTab] = useState<Tab>("requests");
  const [draft, setDraft] = useState<Draft | null>(null);

  if (!repo) return <p className="muted">Projeto não encontrado.</p>;

  const scans = jobs.filter((j) => j.kind === "vuln_scan");
  const TABS = ([["requests", "Pedidos"], ["issues", "Issues"], ["security", "Segurança"], ["settings", "Ajustes do projeto"]] as [Tab, string][])
    // O Bitbucket Cloud não tem mais issues.
    .filter(([t]) => t !== "issues" || repo.provider !== "bitbucket");

  return (
    <section>
      <header className="page-head">
        <div className="repo-head">
          <RepoIcon repo={repo} size={46} />
          <div>
            <h1>{repo.name}</h1>
            <p className="muted small">{repo.company ? `${repo.company} · ` : ""}{repo.path}</p>
          </div>
        </div>
        <button className="btn" onClick={() => revealItemInDir(repo.path).catch((e) => toast(errorText(e), "bad"))}>Abrir pasta</button>
      </header>
      {repo.enabled
        ? <Composer repos={repos} repoId={repo.id} nav={nav} draft={draft} />
        : <div className="callout callout-warn">Este projeto está desativado. Ative em “Ajustes do projeto” para fazer pedidos.</div>}
      <div className="tabs" role="tablist">
        {TABS.map(([t, label]) => (
          <button key={t} role="tab" aria-selected={tab === t} className={tab === t ? "tab active" : "tab"} onClick={() => setTab(t)}>{label}</button>
        ))}
      </div>
      {tab === "requests" && <Board jobs={jobs.filter((j) => j.status !== "clean")} nav={nav} />}
      {tab === "issues" && <Issues repo={repo} jobs={jobs} nav={nav} onPick={(i) => {
        setDraft({ issue: i, text: `${i.title}${i.body.trim() ? `\n\n${i.body.trim()}` : ""}`, kind: i.labels.some((l) => /enhancement|feature|melhoria/i.test(l)) ? "feature" : "bugfix" });
        window.scrollTo({ top: 0, behavior: "smooth" });
      }} />}
      {tab === "security" && <Security repo={repo} scans={scans} nav={nav} />}
      {tab === "settings" && <RepoSettings repo={repo} repos={repos} nav={nav} />}
    </section>
  );
}

function Issues({ repo, jobs, nav, onPick }: { repo: RepoView; jobs: Job[]; nav: Navigate; onPick: (i: Issue) => void }) {
  const [issues, setIssues] = useState<Issue[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    api.listIssues(repo.id).then(setIssues).catch((e) => setError(errorText(e)));
  }, [repo.id]);
  if (error) return <div className="callout callout-bad pre">{error}</div>;
  if (!issues) return <p className="muted">Buscando no {PROVIDER_LABEL[repo.provider]}…</p>;
  if (!issues.length) return <p className="col-empty">Nenhuma issue aberta neste projeto.</p>;
  return (
    <>
      <p className="muted">Escolha uma issue para transformar em pedido. O texto vai para a caixa acima, e você pode ler e ajustar antes de enviar.</p>
      <ul className="issues">
        {issues.map((i) => {
          const job = jobs.find((j) => j.issueUrl === i.url);
          return (
            <li key={i.number}>
              <div>
                <strong>{i.title}</strong>
                <p className="muted small">#{i.number} por {i.author}, {fmtRelative(i.createdAt)}{i.labels.length > 0 && ` · ${i.labels.join(", ")}`}</p>
              </div>
              <button className="link" onClick={() => openUrl(i.url)}>Ver no site</button>
              {job
                ? <button className="btn" onClick={() => nav({ view: "job", id: job.id })}>Ver pedido</button>
                : <button className="btn" disabled={!repo.enabled} onClick={() => onPick(i)}>Usar como pedido</button>}
            </li>
          );
        })}
      </ul>
    </>
  );
}

function Security({ repo, scans, nav }: { repo: RepoView; scans: Job[]; nav: Navigate }) {
  return (
    <>
      <div className="card">
        <Toggle
          checked={repo.scanEnabled}
          onChange={(v) => api.updateRepo(repo.id, { scanEnabled: v }).catch((e) => toast(errorText(e), "bad"))}
          label="Verificar vulnerabilidades nas dependências toda semana"
        />
        <div className="row between gap wrap">
          <span className="muted">
            {repo.lastScanAt ? `Última verificação ${fmtRelative(repo.lastScanAt)}.` : "Nunca verificado."}
            {repo.nextScanAt && ` A próxima é ${fmtRelative(repo.nextScanAt)}.`}
          </span>
          <button className="btn" disabled={!repo.enabled} onClick={() =>
            api.scanRepo(repo.id).then((j) => (j ? nav({ view: "job", id: j.id }) : toast("Já existe uma verificação pendente.", "info"))).catch((e) => toast(errorText(e), "bad"))
          }>Verificar agora</button>
        </div>
      </div>
      {scans.length > 0 && <JobList jobs={scans} nav={nav} showRepo={false} />}
    </>
  );
}

const formOf = (r: RepoView) => ({
  name: r.name,
  company: r.company ?? "",
  defaultBranch: r.defaultBranch ?? "",
  testCommand: r.testCommand ?? "",
  runCommand: r.runCommand ?? "",
  runFiles: r.runFiles ?? "",
  notes: r.notes ?? "",
});

function RepoSettings({ repo, repos, nav }: { repo: RepoView; repos: RepoView[]; nav: Navigate }) {
  const [form, setForm] = useState(formOf(repo));
  const saved = JSON.stringify(formOf(repo));
  useEffect(() => {
    setForm(JSON.parse(saved));
  }, [repo.id, saved]);

  const save = (patch: Parameters<typeof api.updateRepo>[1], msg = "Salvo.") =>
    api.updateRepo(repo.id, patch).then(() => toast(msg, "good")).catch((e) => toast(errorText(e), "bad"));

  async function remove() {
    const ok = await ask(`Remover ${repo.name} do Lanterneiro? A pasta e o repositório continuam no lugar.`, { title: "Remover projeto", kind: "warning" });
    if (!ok) return;
    try {
      await api.removeRepo(repo.id);
      nav({ view: "home" });
    } catch (e) {
      toast(errorText(e), "bad");
    }
  }

  return (
    <form
      className="card narrow"
      onSubmit={(e) => {
        e.preventDefault();
        save(form);
      }}
    >
      <Toggle checked={repo.enabled} onChange={(v) => save({ enabled: v }, v ? "Projeto ativado." : "Projeto desativado.")} label="Projeto ativo" />
      <div className="row gap icon-edit">
        <IconButton repo={repo} size={46} />
        <button type="button" className="btn btn-small" onClick={() => api.findRepoIcon(repo.id).catch((e) => toast(errorText(e), "bad"))}>Procurar no projeto</button>
        {repo.icon && <button type="button" className="btn btn-small btn-ghost" onClick={() => api.setRepoIcon(repo.id).catch((e) => toast(errorText(e), "bad"))}>Tirar ícone</button>}
      </div>
      <Field label="Empresa" hint="Agrupa os projetos na barra lateral.">
        <input className="input" list="empresas" value={form.company} onChange={(e) => setForm({ ...form, company: e.target.value })} />
      </Field>
      <datalist id="empresas">{byCompany(repos).filter((g) => g.name !== NO_COMPANY).map((g) => <option key={g.name} value={g.name} />)}</datalist>
      <Field label="Nome">
        <input className="input" value={form.name} onChange={(e) => setForm({ ...form, name: e.target.value })} />
      </Field>
      <Field label="Branch padrão" hint="Vazio = detectar pelo origin/HEAD. Os PRs apontam para ela.">
        <input className="input mono" value={form.defaultBranch} onChange={(e) => setForm({ ...form, defaultBranch: e.target.value })} placeholder="main" />
      </Field>
      <Field label="Comando de testes" hint="O Lanterneiro roda depois de cada mudança. Se falhar, o Claude tenta corrigir; se continuar falhando, o PR sai como rascunho.">
        <input className="input mono" value={form.testCommand} onChange={(e) => setForm({ ...form, testCommand: e.target.value })} placeholder="npm ci && npm test" />
      </Field>
      <Field label="Comando que abre o projeto" hint="Usado para ver o resultado funcionando. $PORT traz uma porta livre.">
        <input className="input mono" value={form.runCommand} onChange={(e) => setForm({ ...form, runCommand: e.target.value })} placeholder="npm install && npm run dev" />
      </Field>
      <Field label="Arquivos locais para copiar ao abrir" hint="Um por linha, como .env. Não use arquivos que apontam para dados reais.">
        <textarea className="input mono" rows={2} value={form.runFiles} onChange={(e) => setForm({ ...form, runFiles: e.target.value })} />
      </Field>
      <Toggle checked={repo.autoPreview} onChange={(v) => save({ autoPreview: v })} label="Tirar imagens de antes e depois quando um pedido ficar pronto" />
      <Field label="Instruções para o Claude" hint="Convenções, pastas a evitar, versões que não podem mudar…">
        <textarea className="input" rows={3} value={form.notes} onChange={(e) => setForm({ ...form, notes: e.target.value })} />
      </Field>
      <div className="form-foot">
        <div className="actions">
          <button type="button" className="btn btn-danger" onClick={remove}>
            Remover do Lanterneiro
          </button>
          <button className="btn btn-primary">Salvar</button>
        </div>
      </div>
    </form>
  );
}
