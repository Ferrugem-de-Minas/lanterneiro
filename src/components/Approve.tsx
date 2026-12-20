import { useEffect, useRef, useState } from "react";
import { api, errorText } from "../api";
import { PROVIDER_LABEL } from "../format";
import type { Job, PrInfo, RepoView } from "../types";
import { toast } from "./ui";

/** Por que ainda não dá para aprovar, se for o caso. */
export function blockReason(info: PrInfo): string | null {
  if (info.draft) return "Os testes falharam: peça a correção na conversa";
  if (info.merge === "conflict") return `Conflito com a ${info.base}`;
  if (info.merge === "blocked") return "Uma regra do repositório ainda segura este PR";
  if (info.merge === "unknown") return "O servidor ainda está conferindo se há conflito";
  return null;
}

/** Aprovar e juntar, sempre com uma confirmação que diz para onde vai. */
export function Approve({ job, repo, info, reload }: { job: Job; repo?: RepoView; info: PrInfo | null; reload: () => void }) {
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  const box = useRef<HTMLDialogElement>(null);
  // O commit confirmado é o que estava na tela, mesmo que o PR mude com a pergunta aberta.
  const seen = useRef<PrInfo | null>(null);
  useEffect(() => {
    if (asking) box.current?.showModal();
    else box.current?.close();
  }, [asking]);

  const why = info ? blockReason(info) : "Consultando o PR";

  async function merge() {
    if (!seen.current) return;
    setBusy(true);
    try {
      const state = await api.mergePr(job.id, seen.current.head);
      toast(state === "merged" ? `Pronto, as mudanças estão na ${seen.current.base}.` : "O servidor aceitou e vai juntar quando chegar a vez deste PR.", "good");
    } catch (e) {
      toast(errorText(e), "bad");
      reload();
    } finally {
      setBusy(false);
      setAsking(false);
    }
  }

  const i = seen.current;
  return (
    <>
      <button className="btn btn-primary" disabled={!!why} title={why ?? undefined} onClick={() => {
        seen.current = info;
        setAsking(true);
      }}>Aprovar e juntar</button>
      <dialog ref={box} className="dialog" onClose={() => setAsking(false)} aria-labelledby="aprovar">
        {i && (
          <>
            <h2 id="aprovar">Juntar na {i.base}?</h2>
            <p>As mudanças entram na branch <code>{i.base}</code> de <strong>{job.repoName}</strong>, no {repo ? PROVIDER_LABEL[repo.provider] : "servidor"}. Se o projeto publica sozinho a partir dela, isso também publica.</p>
            {i.checks.failed.length > 0 && <div className="callout callout-bad">Verificações que falharam no servidor: {i.checks.failed.join(", ")}</div>}
            {i.checks.running > 0 && <div className="callout callout-warn">O servidor ainda não terminou de verificar.</div>}
            <div className="row gap dialog-foot">
              <button className="btn" disabled={busy} onClick={() => setAsking(false)}>Voltar</button>
              <button className="btn btn-primary" disabled={busy} onClick={merge}>{busy ? "Juntando…" : `Juntar na ${i.base}`}</button>
            </div>
          </>
        )}
      </dialog>
    </>
  );
}
