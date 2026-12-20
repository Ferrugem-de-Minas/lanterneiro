import type { Navigate } from "../App";
import { Board } from "../components/Board";
import { Composer } from "../components/Composer";
import { Lantern } from "../components/Lantern";
import type { Job, RepoView } from "../types";

export function HomeView({ repos, jobs, nav, addRepos }: { repos: RepoView[]; jobs: Job[]; nav: Navigate; addRepos: () => void }) {
  if (!repos.length) {
    return (
      <section className="welcome">
        <Lantern lit size={120} />
        <h1>Comece por um projeto</h1>
        <p>Escolha a pasta de um repositório do GitHub ou GitLab que já está no seu computador. Depois é só escrever o que você quer mudar.</p>
        <button className="btn btn-primary" onClick={addRepos}>Adicionar projeto</button>
      </section>
    );
  }
  return (
    <section>
      <h1>O que vamos mexer hoje?</h1>
      <Composer repos={repos} nav={nav} />
      <Board jobs={jobs.filter((j) => j.status !== "clean")} nav={nav} />
    </section>
  );
}
