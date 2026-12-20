import { openUrl } from "@tauri-apps/plugin-opener";
import { SEVERITY_LABEL, SEVERITY_TONE } from "../format";
import type { Finding } from "../types";
import { Badge } from "./ui";

export function Findings({ before, after }: { before: Finding[]; after: Finding[] | null }) {
  const key = (f: Finding) => `${f.manifest}|${f.package.toLowerCase()}|${f.id}`;
  const remaining = after ? new Set(after.map(key)) : null;
  return (
    <>
      <h2>Vulnerabilidades ({before.length})</h2>
      <div className="table-wrap">
        <table className="table">
          <thead>
            <tr>
              <th>Pacote</th>
              <th>Advisory</th>
              <th>Severidade</th>
              <th>Arquivo</th>
              <th>Correção</th>
              {remaining && <th>Resultado</th>}
            </tr>
          </thead>
          <tbody>
            {before.map((f) => (
              <tr key={key(f)}>
                <td>
                  <span className="mono">{f.package}</span> <span className="muted">{f.installed ?? f.affectedRange ?? ""}</span>
                  {f.title && <div className="muted small">{f.title}</div>}
                </td>
                <td>
                  {f.url ? (
                    <button className="link mono" onClick={() => openUrl(f.url!)}>
                      {f.id}
                    </button>
                  ) : (
                    <span className="mono">{f.id}</span>
                  )}
                </td>
                <td>
                  <Badge tone={SEVERITY_TONE[f.severity]}>{SEVERITY_LABEL[f.severity]}</Badge>
                </td>
                <td className="mono small">{f.manifest}</td>
                <td className="small">{f.fixHint ?? (f.fixedVersions.length ? f.fixedVersions.join(", ") : "—")}</td>
                {remaining && <td>{remaining.has(key(f)) ? <Badge tone="warn">pendente</Badge> : <Badge tone="good">corrigida</Badge>}</td>}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}
