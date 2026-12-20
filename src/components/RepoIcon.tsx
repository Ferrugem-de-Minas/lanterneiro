import { useEffect, useState } from "react";
import { api } from "../api";
import type { RepoView } from "../types";

// O mesmo ícone aparece em vários lugares: cada arquivo é lido uma vez só.
const cache = new Map<string, Promise<string>>();

function load(id: number, file: string): Promise<string> {
  let p = cache.get(file);
  if (!p) {
    p = api.repoIcon(id).then((b) => {
      const bytes = new Uint8Array(b);
      const svg = !file.endsWith(".svg") ? undefined : { type: "image/svg+xml" };
      return URL.createObjectURL(new Blob([bytes], svg));
    });
    p.catch(() => cache.delete(file));
    cache.set(file, p);
  }
  return p;
}

const HUES = [12, 38, 85, 150, 190, 225, 265, 325];

function initials(name: string): string {
  const words = name.split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  return ((words[0]?.[0] ?? "?") + (words[1]?.[0] ?? words[0]?.[1] ?? "")).toUpperCase();
}

/** Ícone do projeto; sem imagem, as iniciais numa cor fixa para cada nome. */
export function RepoIcon({ repo, size = 22 }: { repo: Pick<RepoView, "id" | "name" | "icon">; size?: number }) {
  const [url, setUrl] = useState<string>();
  useEffect(() => {
    setUrl(undefined);
    if (!repo.icon) return;
    let alive = true;
    load(repo.id, repo.icon).then((u) => alive && setUrl(u)).catch(() => {});
    return () => {
      alive = false;
    };
  }, [repo.id, repo.icon]);
  const hue = HUES[[...repo.name].reduce((n, c) => (n * 31 + c.charCodeAt(0)) >>> 0, 7) % HUES.length];
  return (
    <span className={url ? "repo-icon has-image" : "repo-icon"} style={{ width: size, height: size, fontSize: size * 0.42, "--hue": hue } as React.CSSProperties} aria-hidden>
      {url ? <img src={url} alt="" onError={() => setUrl(undefined)} /> : initials(repo.name)}
    </span>
  );
}
