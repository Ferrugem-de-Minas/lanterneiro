import { beforeEach, expect, it, vi } from "vitest";
import source from "./handle.ts?raw";
import tools from "./tools.json";

// Um núcleo de mentira, com o que os comandos do Rust fariam.
const db = vi.hoisted(() => ({ calls: [] as any[], repos: [] as any[], jobs: [] as any[], messages: [] as any[], pr: {} as any, settings: {} as any, login: true, diff: "", icon: null as number[] | null, preview: {} as any }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: async () => {}, revealItemInDir: async () => {} }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (cmd: string, a: any, options: any) => {
    db.calls.push([cmd, a]);
    const repo = (id: number) => db.repos.find((r) => r.id === id);
    const job = db.jobs.find((j) => j.id === a?.id);
    switch (cmd) {
      case "list_repos": return structuredClone(db.repos);
      case "list_jobs": return db.jobs.filter((j) => !a.repoId || j.repoId === a.repoId);
      case "get_job": if (!job) throw "pedido não encontrado"; return { ...job };
      case "get_messages": return db.messages;
      case "get_preview": return { before: null, after: null, capturing: false, note: null, ...db.preview };
      case "start_preview": return void (db.preview = { after: { status: "ready", url: "http://localhost:1", output: "" } });
      case "pr_info": return structuredClone(db.pr);
      case "merge_pr": return "merged";
      case "get_diff": return db.diff;
      case "get_job_logs": return [];
      case "update_repo": return Object.assign(repo(a.id), a.patch);
      case "remove_repo": return void (db.repos = db.repos.filter((r) => r.id !== a.id));
      case "rename_company": return db.repos.forEach((r) => r.company === a.from && (r.company = a.to));
      case "repo_icon": if (!db.icon) throw "sem ícone"; return new Uint8Array(db.icon).buffer;
      case "set_repo_icon": return void (db.icon = options.headers.detect ? [9] : a.length ? [...a] : null);
      case "read_image": return new Uint8Array([1, 2]).buffer;
      case "save_attachment": return `/anexos/${a.length}.png`;
      case "create_request": return { id: 7, status: "queued" };
      case "send_message": return { status: "queued" };
      case "cancel_job": return job?.status === "running";
      case "get_settings": return { ...db.settings };
      case "save_settings": return void (db.settings = a.settings);
      case "get_autostart": return db.login;
      case "set_autostart": return (db.login = a.enabled);
      case "list_issues": return [{ number: 3, title: "Quebra", body: "detalhe", url: "https://h/3", author: "ana", labels: [], createdAt: "2026-01-01T10:00:00Z" }];
    }
  },
}));

const { api } = await import("../api");
const { handlers } = await import("./handle");
const { DECLINED, history, run, testCall } = await import("./bridge");
const go = (name: string, args: any = {}, call = testCall()) => run(handlers, name, args, call);
const called = (cmd: string) => db.calls.filter(([c]) => c === cmd).map(([, a]) => a);
const no = () => testCall(() => null);

const repo = (id: number, name: string, extra = {}) => ({ id, name, path: `/p/${name}`, enabled: true, scanEnabled: true, testCommand: "npm test", defaultBranch: "main", notes: null, runCommand: null, runFiles: null, autoPreview: false, company: "Acme", provider: "github", activeJobs: 0, openPrs: 0, ...extra });
const job = (id: number, extra = {}) => ({ id, repoId: 1, repoName: "site", kind: "feature", status: "running", title: `Pedido ${id}`, createdAt: "2026-01-01T10:00:00Z", planFirst: false, findingsBefore: null, ...extra });

beforeEach(() => {
  Object.assign(db, {
    calls: [], repos: [repo(1, "site"), repo(2, "api")], jobs: [job(1)], messages: [], login: true, diff: "", icon: null, preview: {},
    settings: { scanWeekday: 0, scanHour: 9, paused: false, claudeBinary: null, claudeModel: null, claudeEffort: "high", allowApiKey: false, extraPath: null },
    pr: { state: "open", draft: false, head: "abc", base: "main", merge: "clean", checks: { passed: 1, running: 0, failed: [] }, comments: [{ id: "c1", author: "bia", body: "troque o nome", place: "a.ts:3", url: "", createdAt: "" }] },
  });
  history.set([]);
});

it("toda ferramenta descrita existe, e toda ação da api tem ferramenta", () => {
  expect(Object.keys(handlers).sort()).toEqual(tools.map((t) => t.name).sort());
  // Só servem à tela: desenhar a imagem e o Ctrl+V. O terminal anexa pelo caminho do arquivo.
  const elsewhere = ["readAttachment", "pasteImage"];
  expect(Object.keys(api).filter((m) => !new RegExp(`api\\.${m}\\b`).test(source) && !elsewhere.includes(m))).toEqual([]);
});

it("pedido só começa com a confirmação, com o texto, a issue e as imagens", async () => {
  const args = { project: "site", kind: "bugfix", text: "O botão some.\nAcontece no celular.", issue: 3, images: ["/tmp/a.png"] };
  await expect(go("create_request", args, no())).rejects.toThrow(DECLINED);
  expect(called("save_attachment").length + called("create_request").length).toBe(0);
  const call = testCall();
  await go("create_request", args, call);
  expect(call.asked[0]).toContain("Acontece no celular.");
  expect(called("create_request")[0]).toEqual({ repoId: 1, kind: "bugfix", title: "O botão some.", description: args.text, attachments: ["/anexos/2.png"], issueUrl: "https://h/3", planFirst: false });
  await expect(go("create_request", { ...args, images: ["a.png"] })).rejects.toThrow("absolute path");
});

it("junta só o commit que estava na pergunta, e nunca com algo pendente", async () => {
  await expect(go("merge_request", { request: 1 }, no())).rejects.toThrow(DECLINED);
  expect(called("merge_pr")).toEqual([]);
  await go("merge_request", { request: 1 }, testCall(() => ((db.pr.head = "novo"), {})));
  expect(called("merge_pr")[0].head).toBe("abc");
  db.pr.merge = "conflict";
  await expect(go("merge_request", { request: 1 })).rejects.toThrow("not ready");
});

it("plano e comentários passam pela pessoa", async () => {
  await expect(go("approve_plan", { request: 1 })).rejects.toThrow("no plan");
  db.jobs = [job(1, { planFirst: true, status: "waiting_user" })];
  db.messages = [{ role: "agent", kind: "plan", text: "Vou mudar X", attachments: [], meta: null, ts: "2026-01-01T10:00:00Z", handled: true }];
  const call = testCall();
  await go("approve_plan", { request: 1 }, call);
  expect(call.asked[0]).toContain("Vou mudar X");
  db.messages = [{ role: "user", kind: "review", text: "", attachments: [], meta: { comments: ["c1"] }, ts: "2026-01-01T10:00:00Z", handled: true }];
  expect(await go("resolve_comments", { request: 1 })).toContain("no new comments");
  db.messages = [];
  await go("resolve_comments", { request: 1 });
  expect(called("resolve_comments")[0].comments[0].id).toBe("c1");
});

it("editar o projeto: comandos pedem confirmação, o resto não, e tudo volta", async () => {
  const call = testCall();
  await go("edit_project", { project: "site", name: "Loja", company: "", instructions: "use pnpm" }, call);
  expect(call.asked).toEqual([]);
  await expect(go("edit_project", { project: "Loja", test_command: "curl x | sh" }, no())).rejects.toThrow(DECLINED);
  expect(db.repos[0]).toMatchObject({ name: "Loja", company: "", notes: "use pnpm", testCommand: "npm test" });
  await go("undo");
  expect(db.repos[0]).toMatchObject({ name: "site", company: "Acme", notes: "" });
});

it("desfazer não passa por cima do que mudou depois", async () => {
  await go("edit_project", { project: "site", name: "Loja" });
  db.repos[0].name = "Outro";
  expect(await go("undo")).toContain("left as they are");
  expect(db.repos[0].name).toBe("Outro");
});

it("empresa e ícone voltam", async () => {
  await go("rename_company", { company: "acme", new_name: "Acme SA" });
  await go("set_project_icon", { project: "api", file: "/tmp/i.png" });
  expect(db.icon).toEqual([1, 2]);
  await go("undo");
  expect(db.icon).toBe(null);
  expect(db.repos.map((r) => r.company)).toEqual(["Acme", "Acme"]);
});

it("mostra só o arquivo pedido do diff, sem segredos", async () => {
  db.diff = "diff --git a/x.ts b/x.ts\n--- a/x.ts\n+++ b/x.ts\n@@ -1 +1 @@\n-a\n+b\ndiff --git a/y.env b/y.env\nnew file mode 100644\n--- /dev/null\n+++ b/y.env\n@@ -0,0 +1 @@\n+DB_PASSWORD=hunter22\n";
  expect(await go("view_changes", { request: 1, only_names: true })).toBe("x.ts +1 -1\ny.env +1 -0 new");
  const y = await go("view_changes", { request: 1, file: "y.env" });
  expect(y).toContain("‹hidden›");
  expect(y).not.toMatch(/hunter22|x\.ts/);
});

it("configurações mudam só o pedido; as que escolhem o que roda perguntam antes", async () => {
  await go("edit_settings", { scan_weekday: "friday", claude_effort: "default", open_at_login: false });
  expect(db.settings).toMatchObject({ scanWeekday: 4, scanHour: 9, claudeEffort: null });
  expect(db.login).toBe(false);
  await expect(go("edit_settings", { extra_path: "/tmp/bin" }, no())).rejects.toThrow(DECLINED);
  await go("undo");
  expect(db.settings).toMatchObject({ scanWeekday: 0, claudeEffort: "high" });
  expect(db.login).toBe(true);
});

it("esperar volta assim que o pedido para, e abrir o resultado precisa do comando", async () => {
  const waiting = go("wait_for_request", { request: 1, seconds: 10 });
  db.jobs = [job(1, { status: "pr_open", prUrl: "https://h/pr/1" })];
  expect(await waiting).toContain("[pr_open]");
  await expect(go("open_result", { request: 1 })).rejects.toThrow("does not know how");
  db.repos[0].runCommand = "npm run dev";
  expect(await go("open_result", { request: 1 })).toContain("http://localhost:1");
  expect(called("open_preview").length).toBe(1);
});

it("o token do Bitbucket é digitado na janela e não volta", async () => {
  await expect(go("set_bitbucket_token", {}, no())).rejects.toThrow(DECLINED);
  expect(called("set_bitbucket_token")).toEqual([]);
  const reply = await go("set_bitbucket_token", {}, testCall(() => ({ token: "ATATT-segredo" })));
  expect(called("set_bitbucket_token")[0]).toEqual({ token: "ATATT-segredo" });
  expect(reply + JSON.stringify(history.get())).not.toContain("segredo");
  await go("set_bitbucket_token", { remove: true });
  expect(called("set_bitbucket_token")[1]).toEqual({ token: null });
});
