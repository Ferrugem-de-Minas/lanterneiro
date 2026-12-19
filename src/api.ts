// Camada fina e tipada sobre os comandos e eventos do núcleo.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AppInfo,
  Job,
  JobKind,
  LogLine,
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
  createRequest: (repoId: number, kind: JobKind, title: string, description: string) =>
    invoke<Job>("create_request", { repoId, kind, title, description }),
  listJobs: (repoId?: number, limit?: number) => invoke<Job[]>("list_jobs", { repoId, limit }),
  getJob: (id: number) => invoke<Job>("get_job", { id }),
  getJobLogs: (id: number, afterId?: number) => invoke<LogLine[]>("get_job_logs", { id, afterId }),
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
  onReposChanged: (cb: () => void): Promise<UnlistenFn> => listen("repos-changed", () => cb()),
  onSettingsChanged: (cb: () => void): Promise<UnlistenFn> => listen("settings-changed", () => cb()),
};

/** Mensagem legível para erros vindos do `invoke`. */
export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return JSON.stringify(e);
}
