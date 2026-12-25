import type { JobKind, JobStatus, Provider, Severity } from "./types";

export const STATUS_LABEL: Record<JobStatus, string> = {
  queued: "Na fila",
  running: "Trabalhando",
  waiting_user: "Esperando você",
  clean: "Nada a corrigir",
  pr_open: "Para revisar",
  pushed: "Branch enviada",
  merged: "Concluído",
  closed: "PR fechado",
  no_changes: "Sem solução automática",
  failed: "Falhou",
  cancelled: "Cancelado",
};

export type Tone = "neutral" | "info" | "good" | "warn" | "bad" | "accent" | "live";

export const STATUS_TONE: Record<JobStatus, Tone> = {
  queued: "neutral",
  running: "live",
  waiting_user: "warn",
  clean: "good",
  pr_open: "accent",
  pushed: "accent",
  merged: "good",
  closed: "neutral",
  no_changes: "warn",
  failed: "bad",
  cancelled: "neutral",
};

export const KIND_LABEL: Record<JobKind, string> = {
  vuln_scan: "Segurança",
  feature: "Funcionalidade",
  bugfix: "Bug",
};

export const PROVIDER_LABEL: Record<Provider, string> = {
  github: "GitHub",
  gitlab: "GitLab",
  bitbucket: "Bitbucket",
  unknown: "Outro host",
};

export const SEVERITY_LABEL: Record<Severity, string> = {
  critical: "Crítica",
  high: "Alta",
  moderate: "Moderada",
  low: "Baixa",
  unknown: "Desconhecida",
};

export const SEVERITY_TONE: Record<Severity, Tone> = {
  critical: "bad",
  high: "bad",
  moderate: "warn",
  low: "neutral",
  unknown: "neutral",
};

export const WEEKDAYS = ["Segunda", "Terça", "Quarta", "Quinta", "Sexta", "Sábado", "Domingo"];

const dateFmt = new Intl.DateTimeFormat("pt-BR", { dateStyle: "short", timeStyle: "short" });
const timeFmt = new Intl.DateTimeFormat("pt-BR", { hour: "2-digit", minute: "2-digit", second: "2-digit" });

export function fmtDate(iso: string | null | undefined): string {
  return iso ? dateFmt.format(new Date(iso)) : "—";
}

export function fmtTime(iso: string): string {
  return timeFmt.format(new Date(iso));
}

export function fmtRelative(iso: string | null | undefined): string {
  if (!iso) return "—";
  const diff = new Date(iso).getTime() - Date.now();
  const abs = Math.abs(diff);
  const rtf = new Intl.RelativeTimeFormat("pt-BR", { numeric: "auto" });
  const units: [Intl.RelativeTimeFormatUnit, number][] = [
    ["day", 86_400_000],
    ["hour", 3_600_000],
    ["minute", 60_000],
  ];
  for (const [unit, ms] of units) {
    if (abs >= ms) return rtf.format(Math.round(diff / ms), unit);
  }
  return diff >= 0 ? "em instantes" : "agora há pouco";
}

export function fmtDuration(start: string | null, end: string | null): string {
  if (!start) return "—";
  const ms = (end ? new Date(end) : new Date()).getTime() - new Date(start).getTime();
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}min ${s % 60}s`;
  return `${Math.floor(m / 60)}h ${m % 60}min`;
}
