import { useCallback, useEffect, useState } from "react";
import { api, events } from "./api";
import type { Job } from "./types";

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
