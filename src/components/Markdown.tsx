import { Fragment, type ReactNode } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";

const INLINE = /(`[^`]+`)|(\*\*[^*]+\*\*)|\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)|(https?:\/\/[^\s<>)]+)/g;

function inline(text: string): ReactNode[] {
  const out: ReactNode[] = [];
  let at = 0;
  for (const m of text.matchAll(INLINE)) {
    out.push(text.slice(at, m.index));
    const key = m.index;
    if (m[1]) out.push(<code key={key}>{m[1].slice(1, -1)}</code>);
    else if (m[2]) out.push(<strong key={key}>{inline(m[2].slice(2, -2))}</strong>);
    else {
      const url = m[4] ?? m[5];
      out.push(<button type="button" key={key} className="link" onClick={() => openUrl(url)}>{m[3] ?? url}</button>);
    }
    at = m.index + m[0].length;
  }
  out.push(text.slice(at));
  return out;
}

/** O subconjunto de markdown que o Claude usa nas respostas. Nunca gera HTML cru. */
export function Markdown({ text }: { text: string }) {
  const blocks: ReactNode[] = [];
  const lines = text.split("\n");
  const item = /^\s*(?:[-*]|(\d+)[.)])\s+(.*)/;
  for (let i = 0; i < lines.length; ) {
    const l = lines[i];
    const key = i;
    if (!l.trim()) {
      i++;
    } else if (l.trimStart().startsWith("```")) {
      const code: string[] = [];
      for (i++; i < lines.length && !lines[i].trimStart().startsWith("```"); i++) code.push(lines[i]);
      i++;
      blocks.push(<pre key={key}>{code.join("\n")}</pre>);
    } else if (/^#{1,6}\s/.test(l)) {
      blocks.push(<h4 key={key}>{inline(l.replace(/^#+\s*/, ""))}</h4>);
      i++;
    } else if (item.test(l)) {
      const ordered = /^\s*\d/.test(l);
      const items: string[] = [];
      for (; i < lines.length && lines[i].trim(); i++) {
        const m = item.exec(lines[i]);
        if (m) items.push(m[2]);
        else items[items.length - 1] += ` ${lines[i].trim()}`;
      }
      const li = items.map((t, n) => <li key={n}>{inline(t.replace(/^\[[ x]\]\s*/, ""))}</li>);
      blocks.push(ordered ? <ol key={key}>{li}</ol> : <ul key={key}>{li}</ul>);
    } else {
      const para: string[] = [];
      for (; i < lines.length && lines[i].trim() && !item.test(lines[i]) && !/^(#{1,6}\s|\s*```)/.test(lines[i]); i++) para.push(lines[i]);
      blocks.push(<p key={key}>{para.map((t, n) => <Fragment key={n}>{n > 0 && <br />}{inline(t)}</Fragment>)}</p>);
    }
  }
  return <div className="md">{blocks}</div>;
}
