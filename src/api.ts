// Camada fina e tipada sobre os comandos e eventos do núcleo.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AppInfo,
  Issue,
  Job,
  JobKind,
  LogLine,
  Message,
  PrChecks,
  RepoPatch,
  RepoView,
  Settings,
  ToolStatus,
} from "./types";

export const api = {
  listRepos: () => invoke<RepoView[]>("list_repos"),
  addRepo: (path: string, scanNow: boolean) => invoke<RepoView>("add_repo", { path, scanNow }),
  updateRepo: (id: number, patch: RepoPatch) => invoke<RepoView>("update_repo", { id, patch }),
  removeRepo: (id: number) => invoke<void>("remove_repo", { id }),
  scanRepo: (id: number) => invoke<Job | null>("scan_repo", { id }),
  scanAll: () => invoke<number>("scan_all"),
  createRequest: (r: {
    repoId: number;
    kind: JobKind;
    title: string;
    description: string;
    attachments: string[];
    issueUrl: string | null;
    planFirst: boolean;
  }) => invoke<Job>("create_request", r),
  getMessages: (id: number) => invoke<Message[]>("get_messages", { id }),
  sendMessage: (id: number, text: string, attachments: string[]) => invoke<Job>("send_message", { id, text, attachments }),
  approvePlan: (id: number) => invoke<Job>("approve_plan", { id }),
  getDiff: (id: number) => invoke<string>("get_diff", { id }),
  listIssues: (repoId: number) => invoke<Issue[]>("list_issues", { repoId }),
  prChecks: (id: number) => invoke<PrChecks | null>("pr_checks", { id }),
  saveAttachment: async (file: Blob) => invoke<string>("save_attachment", new Uint8Array(await file.arrayBuffer())),
  readAttachment: (path: string) => invoke<ArrayBuffer>("read_attachment", { path }),
  listJobs: (repoId?: number, limit?: number) => invoke<Job[]>("list_jobs", { repoId, limit }),
  getJob: (id: number) => invoke<Job>("get_job", { id }),
  /** Log completo, lido em páginas. */
  getJobLogs: async (id: number) => {
    const all: LogLine[] = [];
    for (;;) {
      const page = await invoke<LogLine[]>("get_job_logs", { id, afterId: all.at(-1)?.id ?? 0 });
      all.push(...page);
      if (page.length < 5000) return all;
    }
  },
  cancelJob: (id: number) => invoke<boolean>("cancel_job", { id }),
  retryJob: (id: number) => invoke<Job>("retry_job", { id }),
  deleteJob: (id: number) => invoke<void>("delete_job", { id }),
  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<Settings>("save_settings", { settings }),
  getAutostart: () => invoke<boolean>("get_autostart"),
  setAutostart: (enabled: boolean) => invoke<boolean>("set_autostart", { enabled }),
  checkEnvironment: () => invoke<ToolStatus[]>("check_environment"),
  appInfo: () => invoke<AppInfo>("app_info"),
};

export const events = {
  onJobUpdated: (cb: (job: Job) => void): Promise<UnlistenFn> =>
    listen<Job>("job-updated", (e) => cb(e.payload)),
  onJobLog: (cb: (line: LogLine) => void): Promise<UnlistenFn> =>
    listen<LogLine>("job-log", (e) => cb(e.payload)),
  onJobMessage: (cb: (m: Message) => void): Promise<UnlistenFn> =>
    listen<Message>("job-message", (e) => cb(e.payload)),
  onNewRequest: (cb: () => void): Promise<UnlistenFn> => listen("new-request", () => cb()),
  onReposChanged: (cb: () => void): Promise<UnlistenFn> => listen("repos-changed", () => cb()),
  onSettingsChanged: (cb: () => void): Promise<UnlistenFn> => listen("settings-changed", () => cb()),
};

/** Mensagem legível para erros vindos do `invoke`. */
export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return JSON.stringify(e);
}
