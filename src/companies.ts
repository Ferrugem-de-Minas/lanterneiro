import type { RepoView } from "./types";

export const NO_COMPANY = "Sem empresa";

export interface Company {
  name: string;
  repos: RepoView[];
}

/** Projetos agrupados por empresa, em ordem alfabética; os sem empresa no fim. */
export function byCompany(repos: RepoView[]): Company[] {
  const map = new Map<string, RepoView[]>();
  for (const r of repos) map.set(r.company ?? "", [...(map.get(r.company ?? "") ?? []), r]);
  return [...map]
    .sort(([a], [b]) => (a ? 0 : 1) - (b ? 0 : 1) || a.localeCompare(b, "pt-BR"))
    .map(([name, list]) => ({ name: name || NO_COMPANY, repos: list }));
}

const plain = (s: string) => s.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

/** Busca sem ligar para acentos, por nome do projeto ou da empresa. */
export function matches(r: RepoView, query: string): boolean {
  const text = plain(`${r.name} ${r.company ?? ""}`);
  return plain(query).split(/\s+/).every((w) => text.includes(w));
}
