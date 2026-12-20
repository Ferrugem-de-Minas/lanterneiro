import { useRef, useState } from "react";
import type { Question } from "../types";

/** Texto da resposta depois de escolher uma opção sugerida. */
export function withOption(text: string, questions: Question[], q: Question, option: string): string {
  const prefix = questions.length > 1 ? `${q.question} ` : "";
  // Trocar de ideia substitui a opção anterior da mesma pergunta.
  const others = q.options.map((o) => prefix + o);
  const lines = text.split("\n").filter((l) => l.trim() && !others.includes(l));
  return [...lines, prefix + option].join("\n");
}

/** As perguntas e as respostas sugeridas, que preenchem o texto. */
export function Options({ questions, text, onPick }: { questions: Question[]; text: string; onPick: (text: string) => void }) {
  return questions.map((q) => (
    <div key={q.question} className="question">
      <p><strong>{q.question}</strong></p>
      {q.options.length > 0 && <div className="row gap wrap">{q.options.map((o) => {
        const next = withOption(text, questions, q, o);
        return <button type="button" key={o} aria-pressed={text.split("\n").includes(questions.length > 1 ? `${q.question} ${o}` : o)} className="btn btn-small option" onClick={() => onPick(next)}>{o}</button>;
      })}</div>}
    </div>
  ));
}

/** Perguntas do Claude com opções, respondidas no próprio lugar. */
export function Answer({ questions, onSend, placeholder = "Sua resposta" }: { questions: Question[]; onSend: (text: string) => Promise<unknown>; placeholder?: string }) {
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const area = useRef<HTMLTextAreaElement>(null);
  async function send() {
    if (!text.trim() || sending) return;
    setSending(true);
    await onSend(text.trim());
    setSending(false);
  }
  return (
    <form className="answer" onSubmit={(e) => { e.preventDefault(); send(); }}>
      <Options questions={questions} text={text} onPick={(t) => {
        setText(t);
        area.current?.focus();
      }} />
      <div className="answer-row">
        <textarea ref={area} className="input" rows={1} value={text} placeholder={placeholder} aria-label={placeholder} onChange={(e) => setText(e.target.value)} onKeyDown={(e) => {
          if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
            e.preventDefault();
            send();
          }
        }} />
        <button className="btn btn-primary" disabled={!text.trim() || sending}>Responder</button>
      </div>
    </form>
  );
}
