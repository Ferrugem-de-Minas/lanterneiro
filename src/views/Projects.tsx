import { useRef, useState } from "react";
import { api, errorText } from "../api";
import type { Navigate } from "../App";
import { byCompany, matches, NO_COMPANY } from "../companies";
import { RepoIcon } from "../components/RepoIcon";
import { toast } from "../components/ui";
import type { RepoView } from "../types";

const fail = (e: unknown) => toast(errorText(e), "bad");

/** Todos os projetos de uma vez: empresas e ícones. */
export function ProjectsView({ repos, nav }: { repos: RepoView[]; nav: Navigate }) {
  const [query, setQuery] = useState("");
  const [picked, setPicked] = useState<number[]>([]);
  const [target, setTarget] = useState("");
  const [busy, setBusy] = useState(false);
  const groups = byCompany(repos.filter((r) => !query.trim() || matches(r, query.trim())));
  const names = byCompany(repos).map((g) => g.name).filter((n) => n !== NO_COMPANY);
  const missing = repos.filter((r) => !r.icon);

  const pick = (ids: number[], on: boolean) => setPicked((p) => (on ? [...new Set([...p, ...ids])] : p.filter((x) => !ids.includes(x))));

  async function move(company: string) {
    setBusy(true);
    try {
      for (const id of picked) await api.updateRepo(id, { company });
      setPicked([]);
      setTarget("");
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  async function findIcons() {
    setBusy(true);
    let n = 0;
    for (const r of missing) await api.findRepoIcon(r.id).then(() => n++).catch(() => {});
    setBusy(false);
    toast(n ? `${n === 1 ? "1 ícone encontrado" : `${n} ícones encontrados`}.` : "Nenhum ícone encontrado dentro dos projetos.", n ? "good" : "info");
  }

  return (
    <section>
      <header className="page-head">
        <div>
          <h1>Projetos</h1>
          <p className="muted">Marque os projetos para mudar de empresa. Clique no ícone para trocar a imagem.</p>
        </div>
        {missing.length > 0 && <button className="btn" disabled={busy} onClick={findIcons}>Procurar ícones nos projetos</button>}
      </header>
      <input className="input search" type="search" placeholder="Buscar projeto ou empresa" aria-label="Buscar projeto ou empresa" value={query} onChange={(e) => setQuery(e.target.value)} />
      {groups.map((g) => {
        const ids = g.repos.map((r) => r.id);
        const all = ids.every((i) => picked.includes(i));
        return (
          <section key={g.name} className="company">
            <CompanyHead name={g.name} total={ids.length} all={all} onAll={(on) => pick(ids, on)} />
            <ul className="project-list">
              {g.repos.map((r) => (
                <li key={r.id} className={picked.includes(r.id) ? "is-picked" : ""}>
                  <input type="checkbox" checked={picked.includes(r.id)} onChange={(e) => pick([r.id], e.target.checked)} aria-label={`Marcar ${r.name}`} />
                  <IconButton repo={r} />
                  <button className="project-name" onClick={() => nav({ view: "repo", id: r.id })}>
                    <strong>{r.name}</strong>
                    <span className="muted small clip">{r.path}</span>
                  </button>
                </li>
              ))}
            </ul>
          </section>
        );
      })}
      {!groups.length && <p className="col-empty">Nenhum projeto encontrado.</p>}
      {picked.length > 0 && (
        <form className="move-bar" onSubmit={(e) => { e.preventDefault(); if (target.trim()) move(target); }}>
          <strong>{picked.length === 1 ? "1 projeto" : `${picked.length} projetos`}</strong>
          <input className="input" list="empresas" value={target} onChange={(e) => setTarget(e.target.value)} placeholder="Empresa" aria-label="Empresa de destino" />
          <datalist id="empresas">{names.map((n) => <option key={n} value={n} />)}</datalist>
          <button className="btn btn-primary" disabled={busy || !target.trim()}>Mover</button>
          <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => move("")}>Tirar da empresa</button>
          <button type="button" className="btn btn-ghost" onClick={() => setPicked([])}>Cancelar</button>
        </form>
      )}
    </section>
  );
}

function CompanyHead({ name, total, all, onAll }: { name: string; total: number; all: boolean; onAll: (on: boolean) => void }) {
  const [edit, setEdit] = useState<string | null>(null);
  const save = () => {
    if (edit?.trim() && edit.trim() !== name) api.renameCompany(name, edit).catch(fail);
    setEdit(null);
  };
  return (
    <div className="company-head">
      <input type="checkbox" checked={all} onChange={(e) => onAll(e.target.checked)} aria-label={`Marcar todos de ${name}`} />
      {edit === null ? (
        <>
          <h2>{name} <span>{total}</span></h2>
          {name !== NO_COMPANY && <button className="link" onClick={() => setEdit(name)}>Renomear</button>}
        </>
      ) : (
        <form className="row gap" onSubmit={(e) => { e.preventDefault(); save(); }}>
          <input className="input" autoFocus value={edit} onChange={(e) => setEdit(e.target.value)} aria-label="Nome da empresa" onKeyDown={(e) => e.key === "Escape" && setEdit(null)} />
          <button className="btn btn-small">Salvar</button>
        </form>
      )}
    </div>
  );
}

/** O próprio ícone é o botão que escolhe outra imagem. */
export function IconButton({ repo, size = 34 }: { repo: RepoView; size?: number }) {
  const input = useRef<HTMLInputElement>(null);
  return (
    <>
      <button type="button" className="icon-button" title="Trocar o ícone" aria-label={`Trocar o ícone de ${repo.name}`} onClick={() => input.current?.click()}><RepoIcon repo={repo} size={size} /></button>
      <input ref={input} type="file" hidden accept=".png,.svg,.ico,.jpg,.jpeg,.gif,.webp" onChange={(e) => {
        const f = e.target.files?.[0];
        if (f) api.setRepoIcon(repo.id, f).catch(fail);
        e.target.value = "";
      }} />
    </>
  );
}
