import { useEffect, useState } from "react";
import { api, errorText, events } from "../api";
import { Badge, Field, Toggle, toast } from "../components/ui";
import { SEVERITY_LABEL, WEEKDAYS } from "../format";
import type { AppInfo, Settings, Severity, ToolStatus } from "../types";

export function SettingsView() {
  const [s, setS] = useState<Settings | null>(null);
  const [autostart, setAutostart] = useState<boolean | null>(null);
  const [tools, setTools] = useState<ToolStatus[] | null>(null);
  const [checking, setChecking] = useState(false);
  const [info, setInfo] = useState<AppInfo | null>(null);

  const load = () => api.getSettings().then(setS);
  const check = () => {
    setChecking(true);
    api
      .checkEnvironment()
      .then(setTools)
      .catch((e) => toast(errorText(e), "bad"))
      .finally(() => setChecking(false));
  };

  useEffect(() => {
    load();
    api.getAutostart().then(setAutostart).catch(() => setAutostart(null));
    api.appInfo().then(setInfo);
    check();
    const un = events.onSettingsChanged(load);
    return () => {
      un.then((f) => f());
    };
  }, []);

  if (!s) return <p className="muted">Carregando…</p>;
  const set = <K extends keyof Settings>(k: K, v: Settings[K]) => setS({ ...s, [k]: v });
  const num = (v: string) => Number.parseInt(v, 10) || 0;
  const opt = (v: string) => (v.trim() ? v : null);

  async function save() {
    try {
      setS(await api.saveSettings(s!));
      toast("Configurações salvas.", "good");
    } catch (e) {
      toast(errorText(e), "bad");
    }
  }

  return (
    <section>
      <header className="page-head">
        <div>
          <h1>Configurações</h1>
          <p className="muted">Valem para todos os projetos.</p>
        </div>
        <div className="actions">
          <button className="btn btn-primary" onClick={save}>
            Salvar
          </button>
        </div>
      </header>

      <div className="grid-2">
        <div className="card">
          <h3>Aplicativo e segurança</h3>
          <Toggle
            checked={!!autostart}
            onChange={(v) =>
              api
                .setAutostart(v)
                .then(setAutostart)
                .catch((e) => toast(errorText(e), "bad"))
            }
            label="Iniciar junto com o computador (fica na bandeja)"
          />
          <Toggle checked={s.paused} onChange={(v) => set("paused", v)} label="Pausar as verificações de segurança automáticas" />
          <div className="row gap">
            <Field label="Dia da verificação de segurança">
              <select className="input" value={s.scanWeekday} onChange={(e) => set("scanWeekday", num(e.target.value))}>
                {WEEKDAYS.map((d, i) => (
                  <option key={d} value={i}>
                    {d}
                  </option>
                ))}
              </select>
            </Field>
            <Field label="A partir de">
              <select className="input" value={s.scanHour} onChange={(e) => set("scanHour", num(e.target.value))}>
                {Array.from({ length: 24 }, (_, h) => (
                  <option key={h} value={h}>
                    {String(h).padStart(2, "0")}:00
                  </option>
                ))}
              </select>
            </Field>
          </div>
          <p className="muted small">Se o computador estiver desligado nesse horário, a verificação roda assim que o app abrir.</p>
          <Field label="Pedidos ao mesmo tempo" hint="Um por projeto. Cada pedido usa a sua assinatura do Claude; valores altos esgotam o limite mais rápido.">
            <input className="input" type="number" min={1} max={8} value={s.maxConcurrentJobs} onChange={(e) => set("maxConcurrentJobs", num(e.target.value))} />
          </Field>
          <Field label="Severidade mínima para corrigir">
            <select className="input" value={s.minSeverity} onChange={(e) => set("minSeverity", e.target.value as Severity)}>
              {(["low", "moderate", "high", "critical"] as Severity[]).map((v) => (
                <option key={v} value={v}>
                  {SEVERITY_LABEL[v]} ou maior
                </option>
              ))}
            </select>
          </Field>
          <Toggle checked={s.skipIfOpenSecurityPr} onChange={(v) => set("skipIfOpenSecurityPr", v)} label="Não abrir novo PR de segurança enquanto o anterior estiver aberto" />
          <Toggle checked={s.notifyOnClean} onChange={(v) => set("notifyOnClean", v)} label="Notificar também quando não houver vulnerabilidades" />
          <Toggle checked={s.includeUnreachableGo} onChange={(v) => set("includeUnreachableGo", v)} label="Go: incluir vulnerabilidades em código não chamado" />
        </div>

        <div className="card">
          <h3>Claude e PRs</h3>
          <Field label="Executável do Claude Code" hint="Vazio = procurar `claude` no PATH.">
            <input className="input mono" value={s.claudeBinary ?? ""} onChange={(e) => set("claudeBinary", opt(e.target.value))} placeholder="claude" />
          </Field>
          <div className="row gap">
            <Field label="Modelo" hint="Vazio = padrão do Claude Code.">
              <input className="input mono" value={s.claudeModel ?? ""} onChange={(e) => set("claudeModel", opt(e.target.value))} placeholder="padrão" />
            </Field>
            <Field label="Esforço">
              <select className="input" value={s.claudeEffort ?? ""} onChange={(e) => set("claudeEffort", opt(e.target.value))}>
                <option value="">padrão</option>
                {["low", "medium", "high", "xhigh", "max"].map((v) => (
                  <option key={v} value={v}>
                    {v}
                  </option>
                ))}
              </select>
            </Field>
          </div>
          <div className="row gap">
            <Field label="Tempo máximo do Claude (min)">
              <input className="input" type="number" value={s.claudeTimeoutMinutes} onChange={(e) => set("claudeTimeoutMinutes", num(e.target.value))} />
            </Field>
            <Field label="Tempo máximo por comando (min)">
              <input className="input" type="number" value={s.commandTimeoutMinutes} onChange={(e) => set("commandTimeoutMinutes", num(e.target.value))} />
            </Field>
          </div>
          <Field label="Rodadas extras quando a verificação falha">
            <input className="input" type="number" min={0} max={5} value={s.maxFixAttempts} onChange={(e) => set("maxFixAttempts", num(e.target.value))} />
          </Field>
          <Toggle checked={s.draftOnTestFailure} onChange={(v) => set("draftOnTestFailure", v)} label="Se os testes falharem, abrir PR como rascunho (senão, descartar)" />
          <Toggle checked={s.allowApiKey} onChange={(v) => set("allowApiKey", v)} label="Permitir ANTHROPIC_API_KEY do ambiente (desligado = sempre a assinatura)" />
          <div className="row gap">
            <Field label="Prefixo das branches">
              <input className="input mono" value={s.branchPrefix} onChange={(e) => set("branchPrefix", e.target.value)} />
            </Field>
            <Field label="Idioma dos PRs">
              <input className="input" value={s.prLanguage} onChange={(e) => set("prLanguage", e.target.value)} />
            </Field>
          </div>
          <Field label="Pastas extras no PATH" hint="Use se o app não encontrar npm, go, gh… ao iniciar com o sistema.">
            <input className="input mono" value={s.extraPath ?? ""} onChange={(e) => set("extraPath", opt(e.target.value))} placeholder="/opt/homebrew/bin" />
          </Field>
        </div>
      </div>

      <div className="card">
        <div className="row between">
          <h3>Ferramentas</h3>
          <button className="btn btn-small" onClick={check} disabled={checking}>
            {checking ? "Verificando…" : "Verificar de novo"}
          </button>
        </div>
        {!tools ? (
          <p className="muted">Verificando o ambiente…</p>
        ) : (
          <table className="table">
            <tbody>
              {tools.map((t) => (
                <tr key={t.id}>
                  <td>
                    <div className="strong">{t.name}</div>
                    <div className="muted small">{t.category}</div>
                  </td>
                  <td>{t.ok ? <Badge tone="good">ok</Badge> : t.found ? <Badge tone="warn">atenção</Badge> : <Badge tone={t.category === "essencial" ? "bad" : "neutral"}>{t.id === "bitbucket" ? "sem token" : "não instalado"}</Badge>}</td>
                  <td className="small">
                    {t.version && <div className="mono">{t.version}</div>}
                    {t.detail && <div>{t.detail}</div>}
                    {!t.ok && <div className="muted mono">{t.hint}</div>}
                    {t.id === "bitbucket" && <BitbucketToken saved={t.ok} changed={check} />}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
      {info && (
        <p className="muted small">
          Versão {info.version} · dados em <span className="mono">{info.dataDir}</span>
        </p>
      )}
    </section>
  );
}

/** O token não volta para a tela: só dá para trocar ou apagar. */
function BitbucketToken({ saved, changed }: { saved: boolean; changed: () => void }) {
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);
  const send = (value: string | null) => {
    setBusy(true);
    api
      .setBitbucketToken(value)
      .then(() => {
        setToken("");
        toast(value ? "Token do Bitbucket salvo." : "Token do Bitbucket apagado.", "good");
        changed();
      })
      .catch((e) => toast(errorText(e), "bad"))
      .finally(() => setBusy(false));
  };
  if (saved)
    return (
      <button className="btn btn-small" disabled={busy} onClick={() => send(null)}>
        Apagar token
      </button>
    );
  return (
    <form
      className="row gap"
      onSubmit={(e) => {
        e.preventDefault();
        send(token);
      }}
    >
      <input className="input mono" type="password" autoComplete="off" aria-label="Token de API do Bitbucket" placeholder="Token de API do Bitbucket" value={token} onChange={(e) => setToken(e.target.value)} />
      <button className="btn btn-small" disabled={busy || !token.trim()}>
        {busy ? "Conferindo…" : "Salvar token"}
      </button>
    </form>
  );
}
