import { useCallback, useEffect, useState } from "react";
import { api, errorText, events } from "./api";
import type { Job, LogLine, Message, Preview, PrInfo } from "./types";

/** Lista de jobs que se atualiza sozinha com os eventos do núcleo. */
export function useJobs(repoId?: number, limit = 200) {
  const [jobs, setJobs] = useState<Job[]>([]);
  const reload = useCallback(() => {
    api.listJobs(repoId, limit).then(setJobs).catch(console.error);
  }, [repoId, limit]);

  useEffect(() => {
    reload();
    const un = events.onJobUpdated((job) => {
      if (repoId !== undefined && job.repoId !== repoId) return;
      setJobs((prev) => {
        const i = prev.findIndex((j) => j.id === job.id);
        if (i === -1) return [job, ...prev];
        const next = prev.slice();
        next[i] = job;
        return next;
      });
    });
    return () => {
      un.then((f) => f());
    };
  }, [reload, repoId]);

  return { jobs, reload };
}

/** Log de um job, ao vivo. */
export function useLogs(id: number) {
  const [logs, setLogs] = useState<LogLine[]>([]);
  useEffect(() => {
    let alive = true;
    setLogs([]);
    const merge = (more: LogLine[]) =>
      setLogs((prev) => {
        const last = prev.at(-1)?.id ?? 0;
        if (!prev.length || more[0]?.id > last) return [...prev, ...more];
        const byId = new Map([...more, ...prev].map((l) => [l.id, l]));
        return [...byId.values()].sort((a, b) => a.id - b.id);
      });
    const un = events.onJobLog((l) => l.jobId === id && merge([l]));
    un.then(() => api.getJobLogs(id)).then((l) => alive && merge(l)).catch(console.error);
    return () => {
      alive = false;
      un.then((f) => f());
    };
  }, [id]);
  return logs;
}

/** Conversa de um pedido, ao vivo. */
export function useMessages(id: number) {
  const [messages, setMessages] = useState<Message[]>([]);
  const reload = useCallback(() => {
    api.getMessages(id).then(setMessages).catch(console.error);
  }, [id]);
  useEffect(() => {
    setMessages([]);
    const un = events.onJobMessage((m) => m.jobId === id && reload());
    un.then(reload);
    return () => {
      un.then((f) => f());
    };
  }, [id, reload]);
  return { messages, reload };
}

/** PR no servidor: verificações, conflitos e comentários. */
export function usePrInfo(job: Job | null) {
  const [info, setInfo] = useState<PrInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const id = job?.id;
  const open = job?.status === "pr_open";
  const reload = useCallback(() => {
    if (id === undefined || !open) return;
    api.prInfo(id).then((i) => {
      setInfo(i);
      setError(null);
    }).catch((e) => setError(errorText(e)));
  }, [id, open]);
  useEffect(() => {
    setInfo(null);
    setError(null);
    reload();
    if (!open) return;
    const t = setInterval(reload, 30_000);
    return () => clearInterval(t);
  }, [reload, open, job?.finishedAt]);
  return { info, error, reload };
}

/** Versões abertas para ver o resultado. */
export function usePreview(id: number) {
  const [preview, setPreview] = useState<Preview | null>(null);
  useEffect(() => {
    const un = events.onPreview((p) => p.jobId === id && setPreview(p));
    un.then(() => api.getPreview(id)).then(setPreview).catch(console.error);
    return () => {
      un.then((f) => f());
    };
  }, [id]);
  return preview;
}

/** Relógio para durações que andam sozinhas. */
export function useTick(active: boolean, ms = 1000) {
  const [, set] = useState(0);
  useEffect(() => {
    if (!active) return;
    const t = setInterval(() => set((n) => n + 1), ms);
    return () => clearInterval(t);
  }, [active, ms]);
}
