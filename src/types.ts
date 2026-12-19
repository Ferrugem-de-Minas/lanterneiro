// Espelho dos tipos serializados pelo núcleo em Rust (src-tauri/src/models.rs).

export type Provider = "github" | "gitlab" | "unknown";
export type JobKind = "vuln_scan" | "feature" | "bugfix";
export type JobStatus =
  | "queued"
  | "running"
  | "clean"
  | "pr_open"
  | "pushed"
  | "merged"
  | "closed"
  | "no_changes"
  | "failed"
  | "cancelled";
export type Trigger = "schedule" | "manual" | "request" | "retry";
export type Severity = "unknown" | "low" | "moderate" | "high" | "critical";

export interface Repo {
  id: number;
  name: string;
  path: string;
  remoteUrl: string | null;
  provider: Provider;
  defaultBranch: string | null;
  enabled: boolean;
  scanEnabled: boolean;
  testCommand: string | null;
  notes: string | null;
  lastScanAt: string | null;
  createdAt: string;
}

export interface RepoView extends Repo {
  openPrs: number;
  activeJobs: number;
  lastJobStatus: JobStatus | null;
  nextScanAt: string | null;
}

export interface RepoPatch {
  name?: string;
  enabled?: boolean;
  scanEnabled?: boolean;
  testCommand?: string;
  defaultBranch?: string;
  notes?: string;
}

export interface Finding {
  tool: string;
  ecosystem: string;
  manifest: string;
  package: string;
  installed: string | null;
  affectedRange: string | null;
  fixedVersions: string[];
  fixHint: string | null;
  id: string;
  aliases: string[];
  title: string;
  severity: Severity;
  url: string | null;
  reachable: boolean | null;
}

export interface AuditReport {
  findings: Finding[];
  skipped: string[];
  errors: string[];
  targets: string[];
}

export interface Job {
  id: number;
  repoId: number;
  repoName: string;
  kind: JobKind;
  status: JobStatus;
  stage: string | null;
  trigger: Trigger;
  title: string;
  description: string | null;
  branch: string | null;
  worktreePath: string | null;
  prUrl: string | null;
  prDraft: boolean;
  summary: string | null;
  error: string | null;
  findingsBefore: AuditReport | null;
  findingsAfter: AuditReport | null;
  costUsd: number | null;
  sessionId: string | null;
  restarts: number;
  notBefore: string | null;
  createdAt: string;
  startedAt: string | null;
  finishedAt: string | null;
}

export interface LogLine {
  id: number;
  jobId: number;
  ts: string;
  level: string;
  text: string;
}

export interface Settings {
  scanWeekday: number;
  scanHour: number;
  paused: boolean;
  maxConcurrentJobs: number;
  claudeBinary: string | null;
  claudeModel: string | null;
  claudeEffort: string | null;
  claudeTimeoutMinutes: number;
  allowApiKey: boolean;
  commandTimeoutMinutes: number;
  maxFixAttempts: number;
  minSeverity: Severity;
  includeUnreachableGo: boolean;
  branchPrefix: string;
  draftOnTestFailure: boolean;
  skipIfOpenSecurityPr: boolean;
  maxChangedFiles: number;
  prLanguage: string;
  notifyOnClean: boolean;
  keepFailedWorktreesDays: number;
  extraPath: string | null;
  autostartInitialized: boolean;
}

export interface ToolStatus {
  id: string;
  name: string;
  category: "essencial" | "host" | "auditoria";
  found: boolean;
  ok: boolean;
  version: string | null;
  detail: string | null;
  hint: string;
}

export interface AppInfo {
  version: string;
  dataDir: string;
  runningJobs: number;
}
