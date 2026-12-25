// Espelho dos tipos serializados pelo núcleo em Rust (src-tauri/src/models.rs).

export type Provider = "github" | "gitlab" | "bitbucket" | "unknown";
export type JobKind = "vuln_scan" | "feature" | "bugfix";
export type JobStatus =
  | "queued"
  | "running"
  | "waiting_user"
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
  runCommand: string | null;
  runFiles: string | null;
  autoPreview: boolean;
  company: string | null;
  icon: string | null;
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
  runCommand?: string;
  runFiles?: string;
  autoPreview?: boolean;
  company?: string;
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
  issueUrl: string | null;
  planFirst: boolean;
  baseBranch: string | null;
  previewPath: string | null;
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

export interface Question {
  question: string;
  options: string[];
}

export interface Message {
  id: number;
  jobId: number;
  ts: string;
  role: "user" | "agent" | "app";
  kind: "text" | "plan" | "question" | "tests" | "pr" | "preview" | "error" | "review" | "conflict";
  text: string;
  attachments: string[];
  meta: { questions?: Question[]; ok?: boolean; tail?: string; command?: string; url?: string; draft?: boolean; path?: string; same?: boolean; comments?: string[] } | null;
  handled: boolean;
}

export interface Issue {
  number: number;
  title: string;
  body: string;
  url: string;
  author: string;
  labels: string[];
  createdAt: string;
}

export interface PrChecks {
  passed: number;
  running: number;
  failed: string[];
}

export interface PrComment {
  id: string;
  author: string;
  body: string;
  place: string | null;
  url: string;
  createdAt: string;
}

export type PrState = "open" | "merged" | "closed";

export interface PrInfo {
  state: PrState;
  draft: boolean;
  head: string;
  base: string;
  merge: "clean" | "conflict" | "blocked" | "unknown";
  checks: PrChecks;
  comments: PrComment[];
}

export type Version = "before" | "after";

export interface PreviewRun {
  status: "starting" | "ready" | "done" | "failed";
  url: string | null;
  output: string;
}

export interface Preview {
  jobId: number;
  before: PreviewRun | null;
  after: PreviewRun | null;
  capturing: boolean;
  note: string | null;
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
