// Traduz o log técnico em algo que qualquer pessoa entende.
import type { Job, LogLine } from "./types";

export interface Todo {
  text: string;
  status: "pending" | "in_progress" | "completed";
}

export interface Step {
  id: number;
  ts: string;
  verb: string;
  what: string;
  kind: "read" | "edit" | "run" | "search" | "say" | "stage" | "warn";
}

const VERBS: Record<string, [string, Step["kind"]]> = {
  Read: ["Lendo", "read"],
  Edit: ["Editando", "edit"],
  Write: ["Escrevendo", "edit"],
  Bash: ["Rodando", "run"],
  Grep: ["Procurando", "search"],
  Glob: ["Procurando arquivos", "search"],
};

function short(path: string, root: string | null): string {
  if (root && path.startsWith(root)) return path.slice(root.length + 1) || "o projeto";
  return root ? path.split(`${root}/`).join("") : path;
}

export function toStep(l: LogLine, root: string | null): Step | null {
  const base = { id: l.id, ts: l.ts };
  if (l.level === "tool") {
    const i = l.text.indexOf(": ");
    const name = l.text.slice(0, i);
    const [verb, kind] = VERBS[name] ?? [name, "run"];
    return { ...base, verb, kind, what: short(l.text.slice(i + 2), root) };
  }
  if (l.level === "claude") {
    if (l.text.startsWith("Sessão iniciada")) return null;
    return { ...base, verb: "", kind: "say", what: l.text };
  }
  if (l.level === "stage") return { ...base, verb: "", kind: "stage", what: l.text[0].toUpperCase() + l.text.slice(1) };
  if (l.level === "error") return { ...base, verb: "", kind: "warn", what: l.text };
  return null;
}

/** A última coisa que o Claude fez, para os cartões. */
export function lastStep(logs: LogLine[], root: string | null): Step | null {
  for (let i = logs.length - 1; i >= 0; i--) {
    const s = toStep(logs[i], root);
    if (s) return s;
  }
  return null;
}

/** Lista de tarefas que o próprio Claude mantém enquanto trabalha. */
export function todosOf(logs: LogLine[]): Todo[] {
  let list: (Todo & { id: string })[] = [];
  let created = 0;
  for (const l of logs) {
    // Cada rodada começa uma lista nova; a numeração segue a da sessão do Claude.
    if (l.level === "stage" && l.text === "trabalhando") list = [];
    if (l.level !== "todo") continue;
    let e: { tool: string; input: Record<string, unknown> };
    try {
      e = JSON.parse(l.text);
    } catch {
      continue; // linha cortada pelo limite do log
    }
    const str = (k: string) => (typeof e.input?.[k] === "string" ? (e.input[k] as string) : undefined);
    if (e.tool === "TodoWrite" && Array.isArray(e.input?.todos)) {
      list = (e.input.todos as { content: string; status: Todo["status"] }[]).map((t, i) => ({ id: String(i + 1), text: t.content, status: t.status }));
    } else if (e.tool === "TaskCreate") {
      list = [...list, { id: String(++created), text: str("subject") ?? "", status: "pending" }];
    } else if (e.tool === "TaskUpdate") {
      const status = str("status");
      list = status === "deleted"
        ? list.filter((t) => t.id !== str("taskId"))
        : list.map((t) => (t.id === str("taskId") ? { ...t, text: str("subject") ?? t.text, status: (status as Todo["status"]) ?? t.status } : t));
    }
  }
  return list;
}

/** Etapas mostradas na trilha de progresso. */
export function trail(job: Job): { label: string; state: "done" | "now" | "next" }[] {
  const steps = job.planFirst ? ["Preparar", "Planejar"] : ["Preparar", "Programar", "Testar", "Enviar"];
  const at: Record<string, number> = {
    iniciando: 0, preparando: 0, planejando: 1, trabalhando: 1, "corrigindo os testes": 1, testando: 2,
    commit: 3, enviando: 3, "abrindo PR": 3,
  };
  const now = job.status === "queued" ? -1 : job.status === "running" ? (at[job.stage ?? ""] ?? 0) : job.status === "waiting_user" ? 1 : steps.length;
  return steps.map((label, i) => ({ label, state: i < now ? "done" : i === now ? "now" : "next" }));
}

export interface DiffLine {
  type: "add" | "del" | "ctx" | "hunk";
  text: string;
  a?: number;
  b?: number;
}

export interface DiffFile {
  path: string;
  status: "novo" | "apagado" | "renomeado" | "alterado";
  added: number;
  removed: number;
  lines: DiffLine[];
  binary: boolean;
}

export function parseDiff(patch: string): DiffFile[] {
  const files: DiffFile[] = [];
  let f: DiffFile | null = null;
  let a = 0;
  let b = 0;
  let inHunk = false;
  for (const line of patch.split("\n")) {
    if (line.startsWith("diff --git ")) {
      f = { path: line.slice(line.lastIndexOf(" b/") + 3), status: "alterado", added: 0, removed: 0, lines: [], binary: false };
      files.push(f);
      inHunk = false;
      continue;
    }
    if (!f) continue;
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@(.*)/.exec(line);
    if (hunk) {
      [a, b, inHunk] = [Number(hunk[1]), Number(hunk[2]), true];
      f.lines.push({ type: "hunk", text: hunk[3].trim() });
    } else if (!inHunk) {
      if (line.startsWith("new file")) f.status = "novo";
      else if (line.startsWith("deleted file")) f.status = "apagado";
      else if (line.startsWith("rename to ")) [f.status, f.path] = ["renomeado", line.slice(10)];
      else if (line.startsWith("Binary files")) f.binary = true;
    } else if (line[0] === "+") {
      f.added++;
      f.lines.push({ type: "add", text: line.slice(1), b: b++ });
    } else if (line[0] === "-") {
      f.removed++;
      f.lines.push({ type: "del", text: line.slice(1), a: a++ });
    } else if (line[0] === " ") {
      f.lines.push({ type: "ctx", text: line.slice(1), a: a++, b: b++ });
    }
  }
  return files;
}
