import type { Navigate } from "../App";
import { fmtDuration, fmtRelative, KIND_LABEL } from "../format";
import type { Job } from "../types";
import { Badge, Empty, StatusBadge } from "./ui";

export function JobList({ jobs, nav, showRepo = true }: { jobs: Job[]; nav: Navigate; showRepo?: boolean }) {
  if (!jobs.length) return <Empty title="Nenhuma atividade ainda" />;
  return (
    <div className="table-wrap">
      <table className="table">
        <thead>
          <tr>
            <th>Tipo</th>
            <th>Título</th>
            {showRepo && <th>Repositório</th>}
            <th>Status</th>
            <th>Criado</th>
            <th>Duração</th>
          </tr>
        </thead>
        <tbody>
          {jobs.map((j) => (
            <tr key={j.id} className="row-link" onClick={() => nav({ view: "job", id: j.id })}>
              <td>
                <Badge tone={j.kind === "vuln_scan" ? "warn" : "info"}>{KIND_LABEL[j.kind]}</Badge>
              </td>
              <td className="strong ellipsis">{j.title}</td>
              {showRepo && <td>{j.repoName}</td>}
              <td>
                <StatusBadge status={j.status} stage={j.stage} />
                {j.prDraft && j.status === "pr_open" && <span className="muted small"> rascunho</span>}
              </td>
              <td className="muted">{fmtRelative(j.createdAt)}</td>
              <td className="muted">{j.startedAt ? fmtDuration(j.startedAt, j.finishedAt) : "—"}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
