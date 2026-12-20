import { useState } from "react";
import type { DiffFile } from "../activity";

const MAX = 400;

export function Diff({ files }: { files: DiffFile[] }) {
  return <div className="diff">{files.map((f) => <File key={f.path} f={f} open={files.length <= 6 && f.lines.length <= MAX} />)}</div>;
}

function File({ f, open }: { f: DiffFile; open: boolean }) {
  const [shown, setShown] = useState(open);
  const [all, setAll] = useState(false);
  const cut = f.path.lastIndexOf("/") + 1;
  return (
    <div className="diff-file">
      <button className="diff-head" aria-expanded={shown} onClick={() => setShown(!shown)}>
        <span className="diff-path" title={f.path}><span className="muted">{f.path.slice(0, cut)}</span>{f.path.slice(cut)}</span>
        {f.status !== "alterado" && <span className="chip">{f.status}</span>}
        <span className="plus">+{f.added}</span><span className="minus">−{f.removed}</span>
      </button>
      {shown && (f.lines.length === 0 ? <p className="muted diff-note">{f.binary ? "Arquivo binário." : "Sem mudança de texto."}</p> : (
        <div className="diff-body">
          {(all ? f.lines : f.lines.slice(0, MAX)).map((l, i) => (
            <div key={i} className={`dl dl-${l.type}`}>
              <span className="dl-n">{l.a ?? ""}</span><span className="dl-n">{l.b ?? ""}</span>
              <span className="dl-t">{l.type === "hunk" ? l.text || "⋯" : l.text || " "}</span>
            </div>
          ))}
          {!all && f.lines.length > MAX && <button className="link diff-note" onClick={() => setAll(true)}>Mostrar mais {f.lines.length - MAX} linhas</button>}
        </div>
      ))}
    </div>
  );
}
