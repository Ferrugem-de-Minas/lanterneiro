import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { history, message, undoable, undoFromScreen, type Entry } from "./bridge";

/** Botão "Claude": como ligar o Claude Code ao app e o que ele já fez nesta sessão. */
export function McpButton({ className }: { className?: string }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" className={className} onClick={() => setOpen(true)} title="Usar pelo terminal com o Claude">
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
          <path d="M4 5h16v14H4zM8 10l3 2-3 2M13 15h3" />
        </svg>{" "}
        Claude
      </button>
      {open && createPortal(<Panel close={() => setOpen(false)} />, document.body)}
    </>
  );
}

function Panel({ close }: { close: () => void }) {
  const entries = useSyncExternalStore(history.subscribe, history.get);
  const [command, setCommand] = useState("");
  const [copied, setCopied] = useState(false);
  const closeButton = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    invoke<string>("mcp_command").then(setCommand);
    closeButton.current?.focus();
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && close();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [close]);

  return (
    <div className="mcp-backdrop" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div className="mcp-ask" role="dialog" aria-modal="true" aria-label="Claude pelo terminal">
        <p className="mcp-title">Claude pelo terminal</p>
        <p>Com o Lanterneiro aberto, peça o que quiser pelo Claude Code do terminal. Para ligar os dois, rode uma vez:</p>
        <div className="mcp-command">
          <code>{command}</code>
          <button
            type="button"
            onClick={async () => {
              await navigator.clipboard.writeText(command);
              setCopied(true);
            }}
          >
            {copied ? "Copiado" : "Copiar"}
          </button>
        </div>
        <p className="mcp-title mcp-line">Feito pelo terminal</p>
        {entries.length ? (
          [...entries].reverse().map((entry) => <Request key={entry.at} entry={entry} />)
        ) : (
          <p className="mcp-from">Nada ainda nesta sessão.</p>
        )}
        <div className="mcp-buttons">
          <button ref={closeButton} type="button" onClick={close}>
            Fechar
          </button>
        </div>
      </div>
    </div>
  );
}

function Request({ entry }: { entry: Entry }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const undo = async () => {
    setBusy(true);
    setError("");
    await undoFromScreen(entry).catch((e) => setError(`Não consegui desfazer tudo: ${message(e)}`));
    setBusy(false);
  };
  const kept = entry.kept;
  return (
    <div className="mcp-entry">
      <p className="mcp-from">{new Date(entry.at).toLocaleTimeString("pt-BR", { hour: "2-digit", minute: "2-digit" })}</p>
      <ul>
        {entry.steps.map((s, i) => (
          <li key={i}>{s.label}</li>
        ))}
      </ul>
      {entry.undone ? (
        <p className="mcp-from">
          Desfeito.
          {kept > 0 &&
            ` ${kept} ${kept === 1 ? "item ficou como está, porque mudou" : "itens ficaram como estão, porque mudaram"} depois.`}
        </p>
      ) : (
        entry.steps.some((s) => s.undo) && (
          <button type="button" disabled={busy || undoable() !== entry} onClick={undo}>
            Desfazer
          </button>
        )
      )}
      {error && <p className="mcp-error">{error}</p>}
    </div>
  );
}
