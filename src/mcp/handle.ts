/** O que cada ferramenta do MCP faz. Usa a mesma api das telas. */
import type { Route } from "../App";
import { parseDiff, todosOf } from "../activity";
import { api } from "../api";
import { byCompany, matches, NO_COMPANY } from "../companies";
import { blockReason } from "../components/Approve";
import { titleOf } from "../components/Composer";
import type { Finding, Job, Message, PrInfo, RepoPatch, RepoView, Settings, Version } from "../types";
import { absolute, find, hideText, message, restore, show, undoLast, type Args, type Call, type Handler } from "./bridge";

const DAYS = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];

const project = async (wanted: string): Promise<RepoView> => find(await api.listRepos(), wanted, (r) => [String(r.id), r.name, r.path], "project");
const given = (o: Args) => Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined));
const date = (iso: string | null) => (iso ? iso.slice(0, 16).replace("T", " ") : "");
const brief = (s: string, max = 1500) => (s.length > max ? `${s.slice(0, max)}…` : s);

/** Guarda as imagens do computador como anexos do app. */
async function attach(paths: string[] = []): Promise<string[]> {
  const saved: string[] = [];
  for (const p of paths) saved.push(await api.saveAttachment(new Blob([new Uint8Array(await api.readImage(absolute(p)))])));
  return saved;
}

const line = (j: Job) => `${j.id} [${j.status}] ${j.repoName}: ${j.title} (${j.kind}, ${date(j.createdAt)})${j.prUrl ? ` ${j.prUrl}${j.prDraft ? " draft" : ""}` : ""}`;

function said(m: Message): string {
  const extra = [
    ...(m.meta?.questions ?? []).map((q) => `  question: ${q.question}${q.options.length ? ` [${q.options.join(" | ")}]` : ""}`),
    ...(m.meta?.tail ? [`  output of ${m.meta.command}:\n${m.meta.tail}`] : []),
    ...(m.kind === "preview" ? [`  page ${m.meta?.path}${m.meta?.same ? ", no visible difference" : ""}`] : []),
    ...m.attachments.map((a, i) => `  ${m.kind === "preview" ? ["before", "after"][i] ?? "image" : "image"}: ${a}`),
  ];
  return [`${date(m.ts)} ${m.role}${m.kind === "text" ? "" : ` (${m.kind})`}: ${m.text}${m.role === "user" && !m.handled ? " [not read yet]" : ""}`, ...extra].join("\n");
}

const finding = (f: Finding) => `  ${f.severity} ${f.package} ${f.installed ?? ""} ${f.id}: ${f.title}${f.fixedVersions.length ? `, fixed in ${f.fixedVersions.join(", ")}` : ""} (${f.manifest})`;

async function requestText(id: number): Promise<string> {
  const [j, messages, preview] = await Promise.all([api.getJob(id), api.getMessages(id), api.getPreview(id)]);
  const state = [
    line(j),
    j.stage && j.status === "running" ? `stage: ${j.stage}` : "",
    j.planFirst ? "plan first: waiting for a plan or for its approval" : "",
    j.notBefore && j.status === "queued" ? `the usage limit of Claude ended; it continues after ${date(j.notBefore)} UTC` : "",
    j.branch ? `branch: ${j.branch} → ${j.baseBranch}` : "",
    j.issueUrl ? `issue: ${j.issueUrl}` : "",
    j.error ? `error: ${j.error}` : "",
    j.summary ? `summary: ${j.summary}` : "",
    j.status === "failed" && j.worktreePath ? `copy of the project: ${j.worktreePath}` : "",
  ];
  const report = j.findingsBefore;
  if (report) {
    state.push(`vulnerabilities found: ${report.findings.length}`, ...report.findings.map(finding));
    if (j.findingsAfter) state.push(`still there after the fix: ${j.findingsAfter.findings.length}`, ...j.findingsAfter.findings.map(finding));
    if (report.skipped.length) state.push(`not checked, missing tools: ${report.skipped.join(", ")}`);
    if (report.errors.length) state.push(`errors: ${report.errors.join("; ")}`);
  }
  for (const v of ["after", "before"] as const) {
    const run = preview[v];
    if (run) state.push(`result (${v}): ${run.status} ${run.url ?? ""}`);
  }
  if (preview.capturing) state.push("taking the before and after images");
  if (preview.note) state.push(`images: ${preview.note}`);
  return hideText([...state.filter(Boolean), ...(messages.length ? ["", "Conversation:", ...messages.map(said)] : [])].join("\n"));
}

const pause = (ms: number) => new Promise((r) => setTimeout(r, ms));
const working = (j: Job) => j.status === "queued" || j.status === "running";

async function pullRequest(id: number): Promise<{ job: Job; info: PrInfo; sent: Set<string> }> {
  const [job, info, messages] = await Promise.all([api.getJob(id), api.prInfo(id), api.getMessages(id)]);
  return { job, info, sent: new Set(messages.flatMap((m) => m.meta?.comments ?? [])) };
}

async function settingsText(): Promise<string> {
  const [s, openAtLogin] = await Promise.all([api.getSettings(), api.getAutostart()]);
  return show({
    open_at_login: openAtLogin,
    scan_weekday: DAYS[s.scanWeekday],
    scan_hour: s.scanHour,
    pause_scans: s.paused,
    max_concurrent_requests: s.maxConcurrentJobs,
    claude_binary: s.claudeBinary,
    claude_model: s.claudeModel ?? "default",
    claude_effort: s.claudeEffort ?? "default",
    claude_timeout_minutes: s.claudeTimeoutMinutes,
    // O nome com "api_key" cairia no filtro de segredos, e aqui é só sim ou não.
    allow_key_from_environment: s.allowApiKey,
    command_timeout_minutes: s.commandTimeoutMinutes,
    max_fix_attempts: s.maxFixAttempts,
    min_severity: s.minSeverity,
    include_unreachable_go: s.includeUnreachableGo,
    branch_prefix: s.branchPrefix,
    draft_on_test_failure: s.draftOnTestFailure,
    skip_if_open_security_pr: s.skipIfOpenSecurityPr,
    max_changed_files: s.maxChangedFiles,
    pull_request_language: s.prLanguage,
    notify_on_clean: s.notifyOnClean,
    keep_failed_copies_days: s.keepFailedWorktreesDays,
    extra_path: s.extraPath,
  });
}

/** O que o projeto tinha, no formato que volta a gravar. */
const repoValues = (r: RepoView): Required<RepoPatch> => ({
  name: r.name,
  enabled: r.enabled,
  scanEnabled: r.scanEnabled,
  testCommand: r.testCommand ?? "",
  defaultBranch: r.defaultBranch ?? "",
  notes: r.notes ?? "",
  runCommand: r.runCommand ?? "",
  runFiles: r.runFiles ?? "",
  autoPreview: r.autoPreview,
  company: r.company ?? "",
});

/** A imagem de um projeto, ou nada se ele não tem. */
const iconOf = async (id: number) => {
  try {
    return new Uint8Array(await api.repoIcon(id));
  } catch {
    return null;
  }
};

const go = (route: Route) => window.dispatchEvent(new CustomEvent("go", { detail: route }));

async function talk(id: number, text: string, images: string[] | undefined, call: Call): Promise<string> {
  const job = await api.getJob(id);
  if (job.kind === "vuln_scan") throw new Error("a security check has no conversation");
  if (!text.trim()) throw new Error("the message is empty");
  await call.confirm(`Enviar esta mensagem no pedido "${job.title}"?`, [brief(text.trim()), ...(images ?? []).map((p) => `Imagem: ${p}`)], "Enviar");
  const after = await api.sendMessage(id, text, await attach(images));
  call.done(`Mensagem no pedido "${job.title}"`);
  return `sent; the request is ${after.status}`;
}

export const handlers: Record<string, Handler> = {
  // ---------- projetos ----------
  list_projects: async (a) => {
    const repos = (await api.listRepos()).filter((r) => !a.search || matches(r, a.search));
    const one = (r: RepoView) => `  ${r.id} ${r.name}${r.enabled ? "" : " [inactive]"}${r.activeJobs ? `, ${r.activeJobs} working` : ""}${r.openPrs ? `, ${r.openPrs} to review` : ""}${r.lastJobStatus ? `, last: ${r.lastJobStatus}` : ""} — ${r.path}`;
    return byCompany(repos).map((g) => `${g.name === NO_COMPANY ? "No company" : g.name}\n${g.repos.map(one).join("\n")}`).join("\n") || "No projects found.";
  },

  view_project: async (a) => {
    const r = await project(a.project);
    return show({
      id: r.id, name: r.name, company: r.company, folder: r.path, remote: r.remoteUrl, provider: r.provider, active: r.enabled, default_branch: r.defaultBranch,
      test_command: r.testCommand, run_command: r.runCommand, copy_files: r.runFiles?.split("\n").filter(Boolean), auto_screenshots: r.autoPreview, instructions: r.notes,
      weekly_scan: r.scanEnabled, last_scan: r.lastScanAt, next_scan: r.nextScanAt, has_icon: !!r.icon, working: r.activeJobs, to_review: r.openPrs,
    });
  },

  add_projects: async (a, call) => {
    const lines: string[] = [];
    for (const path of a.paths as string[]) {
      if (call.cancelled()) break;
      try {
        let r = await api.addRepo(absolute(path), false);
        if (a.company !== undefined) r = await api.updateRepo(r.id, { company: a.company });
        // Com algum pedido feito depois, o projeto fica.
        call.done(`Projeto "${r.name}" adicionado`, async () => {
          if ((await api.listJobs(r.id, 1)).length) return false;
          await api.removeRepo(r.id);
          return true;
        });
        if (a.scan_now) await api.scanRepo(r.id);
        lines.push(`${r.id} ${r.name}${r.company ? ` (${r.company})` : ""}: added, default branch ${r.defaultBranch ?? "not found"}, test command ${r.testCommand ?? "not found"}`);
      } catch (e) {
        lines.push(`${path}: not added, ${message(e)}`);
      }
    }
    return lines.join("\n");
  },

  edit_project: async (a, call) => {
    const r = await project(a.project);
    const patch: RepoPatch = given({
      name: a.name, company: a.company, enabled: a.active, defaultBranch: a.default_branch, testCommand: a.test_command, runCommand: a.run_command,
      runFiles: a.copy_files?.join("\n"), autoPreview: a.auto_screenshots, notes: a.instructions, scanEnabled: a.weekly_scan,
    });
    if (!Object.keys(patch).length) throw new Error("nothing to change");
    if (a.name !== undefined && !a.name.trim()) throw new Error("the name is empty");
    const before = repoValues(r);
    // O app roda isto sozinho depois: a pessoa vê antes.
    const runs = [
      patch.testCommand && patch.testCommand !== before.testCommand ? `Comando de testes: ${patch.testCommand}` : "",
      patch.runCommand && patch.runCommand !== before.runCommand ? `Comando que abre o projeto: ${patch.runCommand}` : "",
      patch.runFiles && patch.runFiles !== before.runFiles ? `Arquivos copiados da sua pasta: ${a.copy_files.join(", ")}` : "",
    ].filter(Boolean);
    if (runs.length) await call.confirm(`Mudar o que o Lanterneiro roda em "${r.name}"?`, runs, "Salvar");
    const after = await api.updateRepo(r.id, patch);
    call.done(`Ajustes de "${r.name}"`, restore(async () => repoValues(await project(String(r.id))), repoValues(after), () => api.updateRepo(r.id, before)));
    return `saved: ${Object.keys(a).filter((k) => k !== "project").join(", ")}`;
  },

  remove_projects: async (a, call) => {
    const repos = await Promise.all((a.projects as string[]).map(project));
    await call.confirm(repos.length === 1 ? `Remover "${repos[0].name}" do Lanterneiro?` : `Remover ${repos.length} projetos do Lanterneiro?`, [...repos.map((r) => `${r.name} (${r.path})`), "Os pedidos e as conversas são apagados. A pasta e o repositório continuam no lugar."], "Remover");
    const lines: string[] = [];
    for (const r of repos) {
      try {
        await api.removeRepo(r.id);
        call.done(`Projeto "${r.name}" removido`);
        lines.push(`${r.name}: removed`);
      } catch (e) {
        lines.push(`${r.name}: not removed, ${message(e)}`);
      }
    }
    return lines.join("\n");
  },

  rename_company: async (a, call) => {
    const names = [...new Set((await api.listRepos()).flatMap((r) => r.company ?? []))];
    const from = find(names, a.company, (n) => [n], "company");
    const to = a.new_name.trim();
    if (!to) throw new Error("the new name is empty");
    if (to === from) return "it already has this name";
    const joined = names.includes(to);
    await api.renameCompany(from, to);
    // Juntou com outra: não dá mais para saber de quem era cada projeto.
    call.done(`Empresa "${from}" agora é "${to}"`, joined ? undefined : async () => (await api.renameCompany(to, from), true));
    return joined ? `"${from}" joined "${to}"` : `renamed to "${to}"`;
  },

  set_project_icon: async (a, call) => {
    if (!a.file === !a.action) throw new Error('use "file" or "action"');
    const r = await project(a.project);
    const before = await iconOf(r.id);
    if (a.file) await api.setRepoIcon(r.id, new Blob([new Uint8Array(await api.readImage(absolute(a.file)))]));
    else if (a.action === "find") await api.findRepoIcon(r.id);
    else await api.setRepoIcon(r.id);
    const bytes = async () => [...((await iconOf(r.id)) ?? [])];
    call.done(`Ícone de "${r.name}"`, restore(bytes, await bytes(), () => api.setRepoIcon(r.id, before ? new Blob([before]) : undefined)));
    return a.action === "remove" ? "removed" : "saved";
  },

  suggest_run_command: async (a) => show(await api.suggestRun((await project(a.project)).id)),

  list_issues: async (a) => {
    const r = await project(a.project);
    const [issues, jobs] = await Promise.all([api.listIssues(r.id), api.listJobs(r.id, 1000)]);
    const list = a.issue ? issues.filter((i) => i.number === a.issue) : issues;
    if (!list.length) return a.issue ? `there is no open issue #${a.issue}` : "There are no open issues.";
    return hideText(
      list
        .map((i) => {
          const job = jobs.find((j) => j.issueUrl === i.url);
          return `#${i.number} ${i.title} (${i.author}, ${date(i.createdAt)}${i.labels.length ? `, ${i.labels.join(", ")}` : ""})${job ? ` [request ${job.id}: ${job.status}]` : ""}${a.issue ? `\n${i.url}\n\n${i.body}` : ""}`;
        })
        .join("\n"),
    );
  },

  // ---------- pedidos ----------
  create_request: async (a, call) => {
    const r = await project(a.project);
    if (!r.enabled) throw new Error(`"${r.name}" is inactive; activate it with edit_project`);
    const text = a.text.trim();
    if (!text) throw new Error("the text is empty");
    let issueUrl: string | null = null;
    if (a.issue) {
      issueUrl = (await api.listIssues(r.id)).find((i) => i.number === a.issue)?.url ?? null;
      if (!issueUrl) throw new Error(`there is no open issue #${a.issue} in "${r.name}"`);
    }
    const title = a.title?.trim() || titleOf(text);
    await call.confirm(
      a.kind === "feature" ? `Pedir esta funcionalidade em "${r.name}"?` : `Pedir a correção deste bug em "${r.name}"?`,
      [...(text.startsWith(title) ? [] : [title]), brief(text), ...(issueUrl ? [`Issue #${a.issue}`] : []), ...(a.images ?? []).map((p: string) => `Imagem: ${p}`), a.plan_first ? "O Claude mostra um plano antes e espera você aprovar." : "O Claude começa a trabalhar e abre um PR no fim."],
      "Pedir ao Claude",
    );
    const job = await api.createRequest({ repoId: r.id, kind: a.kind, title, description: text === title ? "" : text, attachments: await attach(a.images), issueUrl, planFirst: !!a.plan_first });
    call.done(`Pedido "${title}" em "${r.name}"`);
    return `request ${job.id} created, ${job.status}. Follow it with wait_for_request`;
  },

  list_requests: async (a) => {
    const id = a.project && (await project(a.project)).id;
    const jobs = (await api.listJobs(id, 1000)).filter((j) => (!a.status || j.status === a.status) && (!a.kind || j.kind === a.kind));
    const limit = a.limit ?? 50;
    return `${jobs.slice(0, limit).map(line).join("\n") || "No requests found."}${jobs.length > limit ? `\n… ${jobs.length - limit} more` : ""}`;
  },

  view_request: (a) => requestText(a.request),

  wait_for_request: async (a, call) => {
    const end = Date.now() + (a.seconds ?? 120) * 1000;
    while (working(await api.getJob(a.request)) && Date.now() < end) {
      if (call.cancelled()) throw new Error("canceled");
      await pause(Math.min(1500, Math.max(0, end - Date.now())));
    }
    const text = await requestText(a.request);
    return working(await api.getJob(a.request)) ? `${text}\n\nIt is still working: call wait_for_request again.` : text;
  },

  view_progress: async (a) => {
    const [job, logs] = await Promise.all([api.getJob(a.request), api.getJobLogs(a.request)]);
    const todos = todosOf(logs).map((t) => `[${t.status}] ${t.text}`);
    const wanted = logs.filter((l) => l.level !== "todo" && (!a.search || l.text.toLowerCase().includes(a.search.toLowerCase())));
    const lines = wanted.slice(-(a.lines ?? 60)).map((l) => `${l.ts.slice(11, 19)} ${l.level}: ${brief(l.text, 2000)}`);
    return hideText([line(job), ...(job.stage ? [`stage: ${job.stage}`] : []), ...(todos.length ? ["", "Tasks:", ...todos] : []), "", lines.join("\n") || "Nothing happened yet."].join("\n"));
  },

  view_changes: async (a) => {
    const patch = await api.getDiff(a.request);
    const files = parseDiff(patch);
    if (!files.length) return "No files changed.";
    if (a.only_names) return files.map((f) => `${f.path} +${f.added} -${f.removed}${{ novo: " new", apagado: " deleted", renomeado: " renamed", alterado: "" }[f.status]}`).join("\n");
    if (!a.file) return hideText(patch);
    const file = find(files, a.file, (f) => [f.path], "changed file");
    return hideText(patch.split(/^(?=diff --git )/m)[files.indexOf(file)] ?? "");
  },

  send_message: (a, call) => talk(a.request, a.text, a.images, call),

  approve_plan: async (a, call) => {
    const [job, messages] = await Promise.all([api.getJob(a.request), api.getMessages(a.request)]);
    if (!job.planFirst || job.status !== "waiting_user") throw new Error(`there is no plan waiting for approval; the request is ${job.status}`);
    const plan = messages.filter((m) => m.kind === "plan").at(-1);
    if (!plan) throw new Error("Claude did not write the plan yet; see view_request");
    await call.confirm(`Aprovar o plano de "${job.title}"?`, [brief(plan.text, 6000)], "Aprovar e começar");
    await api.approvePlan(a.request);
    call.done(`Plano de "${job.title}" aprovado`);
    return "approved; Claude is starting";
  },

  stop_request: async (a, call) => {
    const job = await api.getJob(a.request);
    if (!(await api.cancelJob(a.request))) return `nothing to stop; the request is ${job.status}`;
    call.done(`Pedido "${job.title}" parado`);
    return "stopped";
  },

  retry_request: async (a, call) => {
    const job = await api.retryJob(a.request);
    call.done(`Nova tentativa de "${job.title}"`);
    return `request ${job.id} is ${job.status}`;
  },

  delete_requests: async (a, call) => {
    const jobs = await Promise.all([...new Set(a.requests as number[])].map((id) => api.getJob(id)));
    await call.confirm(jobs.length === 1 ? `Apagar o pedido "${jobs[0].title}"?` : `Apagar ${jobs.length} pedidos?`, [...(jobs.length > 1 ? jobs.map((j) => `${j.repoName}: ${j.title}`) : []), "A conversa é apagada. O PR e a branch no servidor continuam lá."], "Apagar");
    const lines: string[] = [];
    for (const j of jobs) {
      try {
        await api.deleteJob(j.id);
        call.done(`Pedido "${j.title}" apagado`);
        lines.push(`${j.id}: deleted`);
      } catch (e) {
        lines.push(`${j.id}: not deleted, ${message(e)}`);
      }
    }
    return lines.join("\n");
  },

  // ---------- PR ----------
  view_pull_request: async (a) => {
    const { job, info, sent } = await pullRequest(a.request);
    const why = blockReason(info);
    return hideText(
      [
        `${job.prUrl} ${info.state}${info.draft ? " draft" : ""}, into ${info.base}`,
        `conflicts: ${{ clean: "none", conflict: "yes, use resolve_conflicts", blocked: "none, but a rule of the repository still holds it", unknown: "the server is still checking" }[info.merge]}`,
        `checks: ${info.checks.passed} passed, ${info.checks.running} running${info.checks.failed.length ? `, failed: ${info.checks.failed.join(", ")}` : ""}`,
        why ? `not ready to merge: ${why}` : "ready to merge",
        ...info.comments.map((c) => `comment ${c.id} by ${c.author}${c.place ? ` at ${c.place}` : ""}${sent.has(c.id) ? " [already sent to Claude]" : ""}: ${c.body}`),
      ].join("\n"),
    );
  },

  merge_request: async (a, call) => {
    const { job, info } = await pullRequest(a.request);
    const why = blockReason(info);
    if (why) throw new Error(`not ready to merge: ${why}`);
    await call.confirm(
      `Juntar "${job.title}" na ${info.base}?`,
      [
        `As mudanças entram na branch ${info.base} de ${job.repoName}. Se o projeto publica sozinho a partir dela, isso também publica.`,
        job.prUrl ?? "",
        ...(info.checks.failed.length ? [`Verificações que falharam no servidor: ${info.checks.failed.join(", ")}`] : []),
        ...(info.checks.running ? ["O servidor ainda não terminou de verificar."] : []),
      ].filter(Boolean),
      `Juntar na ${info.base}`,
    );
    // O commit que vai é o que estava na pergunta: se chegou outro depois, o app recusa.
    const state = await api.mergePr(a.request, info.head);
    call.done(`"${job.title}" aprovado para a ${info.base}`);
    return state === "merged" ? `merged into ${info.base}` : "the server accepted it and will merge when its turn comes";
  },

  resolve_comments: async (a, call) => {
    const { job, info, sent } = await pullRequest(a.request);
    const chosen = a.comments ? (a.comments as string[]).map((id) => find(info.comments, id, (c) => [c.id], "comment")) : info.comments.filter((c) => !sent.has(c.id));
    if (!chosen.length) return "there are no new comments";
    await call.confirm(`Pedir ao Claude para resolver ${chosen.length === 1 ? "este comentário" : `estes ${chosen.length} comentários`} em "${job.title}"?`, chosen.map((c) => `${c.author}${c.place ? ` em ${c.place}` : ""}: ${brief(c.body, 600)}`), "Pedir ao Claude");
    await api.resolveComments(a.request, chosen);
    call.done(`Comentários do PR de "${job.title}" enviados ao Claude`);
    return `sent ${chosen.length} comment(s) to Claude`;
  },

  resolve_conflicts: async (a, call) => {
    const { job, info } = await pullRequest(a.request);
    if (info.merge !== "conflict") throw new Error("the pull request has no conflicts");
    await api.resolveConflicts(a.request);
    call.done(`Conflitos de "${job.title}" enviados ao Claude`);
    return "Claude is going to resolve the conflicts";
  },

  // ---------- resultado ----------
  open_result: async (a, call) => {
    const version: Version = a.version ?? "after";
    const job = await api.getJob(a.request);
    const repo = await project(String(job.repoId));
    if (!repo.runCommand) throw new Error(`the app does not know how "${repo.name}" opens; use suggest_run_command and edit_project with run_command`);
    const state = async () => (await api.getPreview(a.request))[version];
    if ((await state())?.status !== "ready") await api.startPreview(a.request, version);
    // Instalar dependências pode passar do tempo da chamada: devolve o andamento e a próxima continua.
    const end = Date.now() + 200_000;
    let run = await state();
    while ((!run || run.status === "starting") && Date.now() < end) {
      if (call.cancelled()) throw new Error("canceled");
      await pause(700);
      run = await state();
    }
    const tail = hideText(run?.output.trim().split("\n").slice(-30).join("\n") ?? "");
    if (run?.status === "starting") return `still opening; call open_result again.\n${tail}`;
    if (run?.status !== "ready") throw new Error(`it did not open:\n${tail}`);
    if (a.show_window !== false) await api.openPreview(a.request, version);
    call.done(`Resultado de "${job.title}" aberto`);
    return `open at ${run.url}`;
  },

  close_result: async (a) => {
    await api.stopPreview(a.request, a.version ?? "after");
    return "stopped";
  },

  take_screenshots: async (a) => {
    await api.capturePreview(a.request);
    return "taking the images; see them with view_request";
  },

  scan_dependencies: async (a, call) => {
    if (!a.project) {
      const n = await api.scanAll();
      if (n) call.done(`Verificação de segurança em ${n} projeto(s)`);
      return n ? `${n} check(s) in the queue` : "every project already has a pending check";
    }
    const r = await project(a.project);
    if (!r.enabled) throw new Error(`"${r.name}" is inactive; activate it with edit_project`);
    const job = await api.scanRepo(r.id);
    if (job) call.done(`Verificação de segurança em "${r.name}"`);
    return job ? `request ${job.id} is ${job.status}` : "there is already a pending check";
  },

  // ---------- app ----------
  view_settings: settingsText,

  edit_settings: async (a, call) => {
    const before = { settings: await api.getSettings(), login: await api.getAutostart() };
    const text = (v: string | undefined) => (v === undefined ? undefined : v.trim() || null);
    const patch: Partial<Settings> = given({
      scanWeekday: a.scan_weekday && DAYS.indexOf(a.scan_weekday), scanHour: a.scan_hour, paused: a.pause_scans, maxConcurrentJobs: a.max_concurrent_requests,
      claudeBinary: text(a.claude_binary), claudeModel: text(a.claude_model), claudeEffort: a.claude_effort === "default" ? null : a.claude_effort, claudeTimeoutMinutes: a.claude_timeout_minutes,
      allowApiKey: a.allow_api_key, commandTimeoutMinutes: a.command_timeout_minutes, maxFixAttempts: a.max_fix_attempts, minSeverity: a.min_severity, includeUnreachableGo: a.include_unreachable_go,
      branchPrefix: a.branch_prefix, draftOnTestFailure: a.draft_on_test_failure, skipIfOpenSecurityPr: a.skip_if_open_security_pr, maxChangedFiles: a.max_changed_files, prLanguage: a.pull_request_language,
      notifyOnClean: a.notify_on_clean, keepFailedWorktreesDays: a.keep_failed_copies_days, extraPath: text(a.extra_path),
    });
    const runs = [
      patch.claudeBinary ? `Programa do Claude: ${patch.claudeBinary}` : "",
      patch.extraPath ? `Pastas extras no PATH: ${patch.extraPath}` : "",
      patch.allowApiKey ? "Usar a chave da API do ambiente, que é cobrada à parte da assinatura." : "",
    ].filter(Boolean);
    if (runs.length) await call.confirm("Mudar como o Lanterneiro roda o Claude?", runs, "Salvar");
    const write = async (v: typeof before) => {
      await api.saveSettings(v.settings);
      if ((await api.getAutostart()) !== v.login) await api.setAutostart(v.login);
    };
    const read = async () => ({ settings: await api.getSettings(), login: await api.getAutostart() });
    await write({ settings: { ...before.settings, ...patch }, login: a.open_at_login ?? before.login });
    call.done("Configurações alteradas", restore(read, await read(), () => write(before)));
    return settingsText();
  },

  set_bitbucket_token: async (a, call) => {
    if (a.remove) {
      await call.confirm("Apagar o token do Bitbucket?", ["O app deixa de abrir e acompanhar PRs no Bitbucket."], "Apagar");
      await api.setBitbucketToken(null);
      call.done("Token do Bitbucket apagado");
      return "token removed";
    }
    const typed = await call.ask(
      "Salvar um token do Bitbucket?",
      ["Crie em id.atlassian.com, em Segurança, Tokens de API, com escopos para o Bitbucket: read:repository, read:pullrequest e write:pullrequest.", "Fica no cofre de senhas do sistema."],
      "Salvar",
      [{ key: "token", label: "Token de API do Bitbucket", secret: true }],
    );
    await api.setBitbucketToken(typed.token);
    call.done("Token do Bitbucket salvo");
    return "token checked and saved";
  },

  view_status: async () => {
    const [info, tools] = await Promise.all([api.appInfo(), api.checkEnvironment()]);
    return [
      `Lanterneiro ${info.version}, ${info.runningJobs} request(s) running, data in ${info.dataDir}`,
      ...tools.map((t) => `${t.name} (${{ essencial: "essential", host: "server", auditoria: "security check" }[t.category]}): ${t.ok ? "ok" : t.found ? "needs attention" : "missing"}${t.version ? `, ${t.version}` : ""}${t.ok ? "" : ` — ${[t.detail, t.hint].filter(Boolean).join("; ")}`}`),
    ].join("\n");
  },

  open_page: async (a) => {
    if (a.page === "project") {
      if (!a.project) throw new Error('missing "project"');
      go({ view: "repo", id: (await project(a.project)).id });
    } else if (a.page === "request") {
      if (!a.request) throw new Error('missing "request"');
      go({ view: "job", id: (await api.getJob(a.request)).id });
    } else go({ view: a.page });
    return `showing ${a.page}`;
  },

  undo: undoLast,
};
