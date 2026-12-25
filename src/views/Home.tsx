import { useState } from "react";
import type { Navigate } from "../App";
import { byCompany } from "../companies";
import { Board } from "../components/Board";
import { Composer } from "../components/Composer";
import { Lantern } from "../components/Lantern";
import type { Job, RepoView } from "../types";

export function HomeView({ repos, jobs, nav, addRepos }: { repos: RepoView[]; jobs: Job[]; nav: Navigate; addRepos: () => void }) {
  const [company, setCompany] = useState(localStorage.getItem("empresa") ?? "");
  if (!repos.length) {
    return (
      <section className="welcome">
        <Lantern lit size={120} />
        <h1>Comece por um projeto</h1>
        <p>Escolha a pasta de um repositório do GitHub, GitLab ou Bitbucket que já está no seu computador. Depois é só escrever o que você quer mudar.</p>
        <button className="btn btn-primary" onClick={addRepos}>Adicionar projeto</button>
      </section>
    );
  }
  const groups = byCompany(repos);
  const chosen = groups.find((g) => g.name === company);
  const ids = (chosen?.repos ?? repos).map((r) => r.id);
  const pick = (name: string) => {
    setCompany(name);
    localStorage.setItem("empresa", name);
  };
  return (
    <section>
      <div className="home-head">
        <h1>O que vamos mexer hoje?</h1>
        {groups.length > 1 && (
          <label className="picker">
            Empresa
            <select value={chosen?.name ?? ""} onChange={(e) => pick(e.target.value)}>
              <option value="">Todas</option>
              {groups.map((g) => <option key={g.name} value={g.name}>{g.name}</option>)}
            </select>
          </label>
        )}
      </div>
      <Composer key={chosen?.name} repos={chosen?.repos ?? repos} nav={nav} />
      <Board jobs={jobs.filter((j) => j.status !== "clean" && ids.includes(j.repoId))} nav={nav} repos={repos} />
    </section>
  );
}
