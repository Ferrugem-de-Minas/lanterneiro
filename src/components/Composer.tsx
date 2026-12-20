import { useEffect, useRef, useState } from "react";
import { api, errorText } from "../api";
import type { Navigate } from "../App";
import type { Issue, JobKind, RepoView } from "../types";
import { byCompany } from "../companies";
import { useAttachments } from "./Attachments";
import { toast } from "./ui";

export interface Draft {
  text: string;
  kind: JobKind;
  issue: Issue | null;
}

/** Primeira linha (ou frase) do pedido, do tamanho de um título. */
export function titleOf(text: string): string {
  const line = text.trim().split("\n")[0].trim();
  if (line.length <= 90) return line;
  const sentence = /^(.{20,90}?)[.!?]\s/.exec(line);
  if (sentence) return sentence[1];
  const cut = line.slice(0, 88);
  return `${cut.slice(0, Math.max(cut.lastIndexOf(" "), 40))}…`;
}

const stored = (k: string) => localStorage.getItem(k);

/** Onde todo trabalho começa: o que você quer e em qual projeto. */
export function Composer({ repos, repoId, nav, draft }: { repos: RepoView[]; repoId?: number; nav: Navigate; draft?: Draft | null }) {
  const key = `rascunho-${repoId ?? "geral"}`;
  const enabled = repos.filter((r) => r.enabled);
  const [text, setText] = useState(stored(key) ?? "");
  const [kind, setKind] = useState<JobKind>("feature");
  const [issue, setIssue] = useState<Issue | null>(null);
  const [plan, setPlan] = useState(stored("plano-antes") === "1");
  const [picked, setPicked] = useState(Number(stored("ultimo-projeto")) || 0);
  const [sending, setSending] = useState(false);
  const files = useAttachments();
  const area = useRef<HTMLTextAreaElement>(null);
  const form = useRef<HTMLFormElement>(null);
  const [open, setOpen] = useState(false);
  const groups = byCompany(enabled);
  const target = repoId ?? (enabled.some((r) => r.id === picked) ? picked : enabled[0]?.id);

  useEffect(() => {
    localStorage.setItem(key, text);
  }, [key, text]);
  useEffect(() => {
    if (!draft) return;
    setText(draft.text);
    setKind(draft.kind);
    setIssue(draft.issue);
    area.current?.focus();
  }, [draft]);
  useEffect(() => {
    const focus = () => area.current?.focus();
    window.addEventListener("focus-composer", focus);
    return () => window.removeEventListener("focus-composer", focus);
  }, []);
  useEffect(() => {
    const el = area.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 360)}px`;
  }, [text]);

  // Recolhe só depois do clique terminar: antes, a tela andaria debaixo do mouse.
  useEffect(() => {
    if (!open) return;
    const out = (e: MouseEvent) => !form.current?.contains(e.target as Node) && setOpen(false);
    document.addEventListener("click", out);
    return () => document.removeEventListener("click", out);
  }, [open]);
  const full = open || !!text.trim() || files.paths.length > 0;

  async function send() {
    if (!text.trim() || !target || sending) return;
    setSending(true);
    try {
      const title = titleOf(text);
      const job = await api.createRequest({
        repoId: target,
        kind,
        title,
        description: text.trim() === title ? "" : text.trim(),
        attachments: files.paths,
        issueUrl: issue?.url ?? null,
        planFirst: plan,
      });
      setText("");
      setIssue(null);
      files.clear();
      localStorage.setItem("ultimo-projeto", String(target));
      localStorage.setItem(key, "");
      nav({ view: "job", id: job.id });
    } catch (e) {
      toast(errorText(e), "bad");
    } finally {
      setSending(false);
    }
  }

  return (
    <form ref={form} className={full ? "composer" : "composer is-small"} onFocus={() => setOpen(true)} onSubmit={(e) => { e.preventDefault(); send(); }}>
      <div className="composer-top">
        <div className="segmented" role="radiogroup" aria-label="Tipo de pedido">
          {(["feature", "bugfix"] as JobKind[]).map((k) => (
            <button type="button" key={k} role="radio" aria-checked={kind === k} className={kind === k ? "seg active" : "seg"} onClick={() => setKind(k)}>
              {k === "feature" ? "Funcionalidade" : "Bug"}
            </button>
          ))}
        </div>
        {repoId === undefined && (
          <label className="picker">
            em
            <select value={target} onChange={(e) => setPicked(Number(e.target.value))} aria-label="Projeto">
              {groups.length > 1
                ? groups.map((g) => <optgroup key={g.name} label={g.name}>{g.repos.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}</optgroup>)
                : enabled.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}
            </select>
          </label>
        )}
        {issue && (
          <span className="chip">Issue #{issue.number}
            <button type="button" onClick={() => setIssue(null)} aria-label="Desvincular issue">×</button>
          </span>
        )}
      </div>
      <textarea
        ref={area}
        rows={3}
        value={text}
        onChange={(e) => setText(e.target.value)}
        onPaste={files.onPaste}
        onKeyDown={(e) => {
          if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
            e.preventDefault();
            send();
          }
        }}
        aria-label="Seu pedido"
        placeholder={kind === "feature" ? "O que você quer que o projeto faça?" : "O que está errado? Conte como acontece e o que você esperava."}
      />
      {files.list}
      <div className="composer-foot">
        {files.button}
        <label className="check" title="O Claude estuda o projeto e mostra o que pretende fazer. Nada muda até você aprovar.">
          <input type="checkbox" checked={plan} onChange={(e) => {
            setPlan(e.target.checked);
            localStorage.setItem("plano-antes", e.target.checked ? "1" : "0");
          }} />
          Mostrar um plano antes
        </label>
        <button className="btn btn-primary push" disabled={sending || !text.trim() || !target} title="Ctrl+Enter">
          {sending ? "Enviando…" : "Pedir ao Claude"}
        </button>
      </div>
    </form>
  );
}
