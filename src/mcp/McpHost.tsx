import { useEffect, useState, useSyncExternalStore, type FormEvent } from "react";
import { createPortal } from "react-dom";
import { questions, startMcp, type Question } from "./bridge";
import { handlers } from "./handle";
import "./mcp.css";

/** Atende o MCP enquanto o app está aberto e mostra as confirmações em qualquer tela. */
export function McpHost() {
  useEffect(() => startMcp(handlers), []);
  const question = useSyncExternalStore(questions.subscribe, questions.get)[0];
  // Direto no body: acima de qualquer janela do app que esteja aberta.
  return question ? createPortal(<Ask key={ids.of(question)} question={question} />, document.body) : null;
}

// Cada pergunta monta do zero: o que foi digitado em uma não pode sobrar na próxima.
const ids = {
  seen: new WeakMap<Question, number>(),
  next: 1,
  of(q: Question) {
    if (!this.seen.has(q)) this.seen.set(q, this.next++);
    return this.seen.get(q);
  },
};

function Ask({ question }: { question: Question }) {
  const [values, setValues] = useState<Record<string, string>>({});
  const missing = question.fields.some((f) => !f.optional && !values[f.key]);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!missing) question.answer(Object.fromEntries(question.fields.map((f) => [f.key, values[f.key] ?? ""])));
  };
  return (
    <div className="mcp-backdrop">
      <form className="mcp-ask" role="alertdialog" aria-modal="true" aria-label={question.title} onSubmit={submit}>
        <p className="mcp-from">Pedido do terminal</p>
        <p className="mcp-title">{question.title}</p>
        {question.items.length > 0 && (
          <ul>
            {question.items.map((item, i) => (
              <li key={i}>{item}</li>
            ))}
          </ul>
        )}
        {question.fields.map((f) => (
          <label key={f.key} className="mcp-field">
            <span>{f.label}</span>
            <input
              type={f.secret ? "password" : "text"}
              autoComplete="off"
              value={values[f.key] ?? ""}
              onChange={(e) => setValues({ ...values, [f.key]: e.target.value })}
            />
          </label>
        ))}
        {question.fields.some((f) => f.secret) && <p className="mcp-from">O que você digitar aqui fica no app e não vai para o Claude.</p>}
        {/* O foco não vai para nenhum botão: um Enter digitado em outro campo não confirma nada. */}
        <div className="mcp-buttons">
          <button type="button" onClick={() => question.answer(null)}>
            Cancelar
          </button>
          <button type="submit" className="mcp-yes" disabled={missing}>
            {question.yes}
          </button>
        </div>
      </form>
    </div>
  );
}
