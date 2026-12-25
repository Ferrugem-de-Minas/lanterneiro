# Arquitetura do Lanterneiro

App desktop (Tauri 2) para pedir funcionalidades e correções de bug ao Claude em
vários repositórios git, acompanhar o trabalho e conversar sobre ele, tudo na
interface. O resultado sai sempre como **PR para revisão humana**. A verificação
semanal de dependências vulneráveis é opcional, por projeto. O app só junta um
PR na branch padrão quando você confirma na tela de revisão.

## Visão geral

```
┌──────────────────────── Interface (React + Vite) ────────────────────────┐
│ Pedidos · Projeto (issues, segurança) · Pedido (conversa, mudanças) · Conf│
└───────────────▲──────────────────────────────────────────▲───────────────┘
        invoke (comandos)                          eventos (job-updated,
                │                        job-log, job-message, repos-changed)
┌───────────────┴──────────────── Núcleo Rust (src-tauri) ─┴───────────────┐
│ commands.rs ──► db.rs (SQLite/WAL)                                       │
│      │                                                                   │
│ scheduler.rs ──► queue.rs (despachante) ──► pipeline.rs (um job)         │
│  · semanal        · concorrência global     · git.rs (worktree, push)    │
│  · PRs abertos    · 1 job por repo          · audit/ (npm, pnpm, yarn,   │
│  · limpeza        · prioridade p/ pedidos     cargo, pip, go, osv)       │
│                   · pausa no limite de uso  · claude.rs (claude -p)      │
│                                             · verify.rs (testes)         │
│ tray.rs · notify.rs · env_path.rs           · providers.rs (gh / glab)   │
└──────────────────────────────────────────────────────────────────────────┘
        │ processos filhos com PATH reconstruído, timeout e cancelamento
        ▼
   git · claude · gh · glab · npm/pnpm/yarn · cargo audit · pip-audit · govulncheck · osv-scanner
```

## Escolhas principais

| Tema | Escolha | Por quê |
|---|---|---|
| Autenticação Claude | Claude Code CLI em modo headless (`claude -p --output-format stream-json`) | Usa o login que você já fez com `claude` → `/login` (assinatura Pro/Max). O app remove `ANTHROPIC_API_KEY`/`ANTHROPIC_AUTH_TOKEN` do ambiente do processo para não cair em cobrança por API sem querer (dá para liberar nas configurações). |
| Isolamento | `git worktree` por job a partir de `origin/<padrão>` | Seu checkout, branch atual e alterações locais nunca são tocados. Jobs de repos diferentes rodam em paralelo. |
| Abertura de PR | `gh` (GitHub) e `glab` (GitLab) | Reaproveitam o login que você já tem no terminal; nenhum token é guardado pelo app. O Bitbucket Cloud não tem CLI oficial: usa a API REST, com um token no cofre de senhas do sistema (`bitbucket.rs`). Outros hosts, inclusive o Bitbucket Data Center: a branch é enviada e o app avisa para abrir o PR à mão. |
| Auditoria | Ferramenta nativa de cada ecossistema, com `osv-scanner` como reserva | Saída mais precisa onde existe ferramenta nativa; o osv-scanner cobre poetry, uv, Gemfile, composer etc. |
| Persistência | SQLite embutido (rusqlite `bundled`) em modo WAL | Sem servidor, sobrevive a reinícios, fácil de inspecionar. |
| Interface | React + TypeScript + Vite, CSS próprio | Sem bibliotecas de UI; build pequeno (≈77 KB gzip). |
| Execução contínua | Plugin autostart (`--minimized`) + ícone na bandeja + instância única | Liga junto com o computador; fechar a janela só a esconde; duas instâncias nunca disputam o mesmo banco. |

## Modelo de dados (SQLite)

- `repos`: `id, name, path (único), remote_url, provider, default_branch?, enabled, scan_enabled, test_command?, notes?, last_scan_at?, created_at`
- `jobs`: `id, repo_id → repos (cascade), kind (vuln_scan|feature|bugfix), status, stage, trigger (schedule|manual|request|retry), priority, title, description, branch, worktree_path, pr_url, pr_draft, summary, error, findings_before (JSON), findings_after (JSON), cost_usd, session_id, restarts, not_before, created_at, started_at, finished_at`
- `repos` também guarda `run_command?`, `run_files?`, `auto_preview` (ver o resultado), `company?` e `icon?` (cópia em `icons/`)
- `jobs` também guarda `preview_path` (página que mostra a mudança), `issue_url`, `plan_first` (só planejar até a aprovação), `base_branch` e `patch` (diff do último envio)
- `messages`: `id, job_id → jobs (cascade), ts, role (user|agent|app), kind (text|plan|question|tests|pr|preview|error; suas: review|conflict), text, attachments (JSON), meta (JSON), handled`
- `job_logs`: `id, job_id → jobs (cascade), ts, level (info|warn|error|cmd|out|err|stage|claude|tool|todo), text`
- `settings`: chave `app` com o JSON de `Settings`
- Migrações versionadas por `PRAGMA user_version` (`db.rs::MIGRATIONS`).

## Ciclo de vida de um job

```
queued ──► running ──┬──► clean          (varredura sem achados)
   ▲                 ├──► pr_open ──► merged / closed   (acompanhado pelo agendador)
   │                 ├──► waiting_user   (pergunta, plano ou resposta; volta para a fila quando você escreve)
   │                 ├──► pushed         (host sem suporte a PR automático)
   │                 ├──► no_changes     (Claude não conseguiu corrigir; você é avisado)
   │                 ├──► failed         (erro; worktree fica para inspeção)
   │                 └──► cancelled
   └── limite de uso do Claude / app encerrado no meio (volta para a fila)
```

Etapas dentro de `running` (campo `stage`, visível na interface):

1. **preparando worktree**: `git fetch origin --prune`, `git worktree add -b <branch> <dir> origin/<padrão>`.
2. **auditando dependências** (só varredura): detecta lockfiles até 3 níveis, roda as auditorias e filtra pela severidade mínima. Sem achados, termina como `clean`.
3. **corrigindo / implementando com Claude**: prompt com as regras e os achados (ou o pedido). O Claude edita, instala e roda testes dentro do worktree e devolve uma resposta estruturada (`--json-schema`): título e corpo do PR, o que corrigiu, o que não conseguiu corrigir e por quê.
4. **verificando**: o app roda **por conta própria** o comando de verificação do repo e, na varredura, audita de novo e compara antes e depois (corrigidas, pendentes e novas).
5. **nova rodada** (até `maxFixAttempts`): se os testes falharam, se sobrou vulnerabilidade sem justificativa ou se surgiu uma nova, a mesma sessão do Claude é retomada (`--resume`) com o feedback.
6. **commit → push → abrindo PR**: commit com a sua identidade git; push com refspec explícito `HEAD:refs/heads/<branch-do-job>`; `gh pr create` ou `glab mr create`. Se a verificação falhou, o PR sai como **rascunho**, com o motivo no topo.
7. Notificação nativa e atualização do ícone da bandeja ("N PRs aguardando revisão").

### Conversa de um pedido

- A primeira mensagem e o job são gravados juntos, antes de o despachante poder escolhê-lo.
- `send_message` grava a mensagem com `handled = 0`. Pedido parado volta para a fila; pedido
  rodando lê as mensagens pendentes ao fim da rodada atual, antes dos testes e do push. Elas
  só contam como entregues depois que a rodada do Claude termina.
- Cada retomada usa a mesma branch, o mesmo worktree (se ainda existir) e a mesma sessão
  (`--resume`). Se a sessão sumiu, uma nova recebe a conversa inteira. Sem worktree, ele é
  recriado a partir da branch do pedido no servidor.
- PR já aceito ou fechado: o próximo envio usa uma branch nova e abre outro PR.
- Com `plan_first`, o Claude roda só com ferramentas de leitura até `approve_plan`.
- O worktree fica guardado enquanto o pedido espera você, falhou ou foi parado.
- `get_diff` mostra o worktree ao vivo por um índice git temporário, sem tocar no índice real.
- Texto de issue entra no prompt marcado como descrição escrita por terceiros; ele só vira
  pedido depois que você o lê na caixa de texto e envia.

### Ver o resultado (`preview.rs`)

- Duas cópias por pedido, em `previews/<job>-after` (ponta da branch no servidor) e `-before`
  (de onde ela saiu), como worktrees soltos. Ao abrir outro pedido, as cópias antigas são apagadas.
- O `run_command` roda com `PORT` livre. O endereço vem da saída do comando ou dessa porta; portas
  que já estavam em uso são ignoradas (Linux), para nunca mostrar outro programa.
- A versão abre numa janela própria. É uma página externa: o Tauri recusa qualquer comando vindo
  dela. Fechar a janela encerra o projeto e os processos filhos.
- Imagens: Chrome em modo headless com perfil descartável, uma captura por vez. Começam sozinhas
  quando o PR abre, se o projeto tem `run_command`, `auto_preview` e o Claude indicou uma página.

### Aprovar, conflitos e comentários

- `pr_info` lê estado, conflitos, verificações e comentários do PR a cada 30 s, com a tela aberta.
- `merge_pr` confere de novo o PR, exige o mesmo commit que estava na tela, usa o método que o
  repositório permite (squash, merge ou rebase) e nunca usa `--admin`.
- Conflito: o app inicia o merge de `origin/<padrão>` no worktree, o Claude resolve os arquivos e o
  commit normal conclui. Marcas de conflito que sobram voltam ao Claude ou param o pedido.
- Comentários entram no prompt marcados como texto de terceiros, só quando você pede.

## Agendamento

- A cada minuto, um repo fica devido quando `agora ≥ próximo (dia, hora) semanal depois de last_scan_at` (ou da data de cadastro). Se o computador estava desligado no horário, a varredura roda assim que o app abrir.
- Se já existe um PR de segurança aberto para o repo (configurável), a semana é pulada, para não empilhar PRs duplicados.
- A cada 5 minutos, o estado dos PRs abertos é consultado (`gh pr view`, `glab mr view`) e os jobs passam a `merged` ou `closed`.
- A cada 6 horas, worktrees de jobs com falha ou parados mais antigos que `keepFailedWorktreesDays` são removidos.

## Fila e concorrência

- Despachante único (`queue.rs`), acordado por `Notify` ou a cada 5 s.
- Respeita `maxConcurrentJobs` (padrão 2) e **no máximo um job por repositório** ao mesmo tempo.
- Ordem: prioridade (pedidos antes de varreduras), depois mais antigos primeiro.
- Cancelamento: `CancellationToken` por job; o processo é criado como líder de grupo (Unix) ou encerrado com `taskkill /T` (Windows), então npm/cargo/testes iniciados pelo Claude também morrem.

## Tratamento de falhas

| Situação | Comportamento |
|---|---|
| Limite de uso da assinatura | O job volta para a fila com `not_before` (horário informado pelo Claude ou +1 h) e a fila inteira pausa até lá. |
| App fechado ou computador desligado no meio de um job | Na próxima inicialização, o job volta para a fila uma vez (`restarts`); na segunda interrupção, falha. |
| Ferramenta de auditoria ausente | Usa o osv-scanner; sem ele, o alvo entra em "não auditados" no resumo. |
| Falha de uma auditoria | As demais continuam; só falha o job se **todas** falharem. |
| Testes falham após as rodadas | PR em rascunho (padrão) ou descarte (`draftOnTestFailure = false`). |
| Claude não altera nada | Pedido: a resposta aparece na conversa e ele espera você. Varredura: `no_changes` com o motivo; notificação "precisa da sua atenção". |
| `gh`/`glab` ausente | Branch enviada, status `pushed`, aviso para instalar o CLI. |
| Tempo limite | `claudeTimeoutMinutes` para o Claude e `commandTimeoutMinutes` por comando; a árvore de processos é encerrada. |
| Commit gigante (ex.: `node_modules` fora do `.gitignore`) | Pastas de dependências são excluídas do `git add`; acima de `maxChangedFiles` o job falha antes do push. |

## Segurança

- **Nunca faz push na branch padrão** e só junta um PR pelo comando `merge_pr`, chamado pela sua confirmação. `git::assert_safe_branch` recusa o nome da branch padrão, nomes protegidos (`main`, `master`, `develop`, `release/*`…) e qualquer branch sem o prefixo do app; o push usa refspec explícito e confere a branch do worktree antes.
- O Claude roda com `--permission-mode acceptEdits`, ferramentas liberadas (`Read, Edit, Write, Glob, Grep, Bash, TodoWrite`) e bloqueios para `git push/commit/remote/checkout/switch/rebase/reset --hard`, `gh`, `glab`, `WebFetch` e `WebSearch`. Commit, push e PR só acontecem depois das verificações do próprio app.
- O system prompt manda tratar conteúdo de arquivos, documentação de dependências e saída de comandos como dados, não como instruções (proteção contra prompt injection vinda de pacotes).
- Claude, GitHub e GitLab usam o login dos respectivos CLIs. A única credencial guardada é o token do Bitbucket, no cofre de senhas do sistema.
- Processos filhos rodam com `GIT_TERMINAL_PROMPT=0` e `GH_PROMPT_DISABLED=1`, sem janelas de console no Windows.
- Interface com CSP restrita e capabilities mínimas (`dialog:allow-open`, `dialog:allow-ask`, `opener:default`).

## Estrutura de arquivos

```
src-tauri/src/
  lib.rs          montagem do app: plugins, estado, bandeja, fila, agendador
  commands.rs     comandos chamados pela interface
  models.rs       tipos de domínio (Repo, Job, LogLine…)
  settings.rs     configurações e saneamento de valores
  db.rs           SQLite + migrações + testes
  queue.rs        fila e despachante
  scheduler.rs    varredura semanal, acompanhamento de PRs, limpeza
  pipeline.rs     ciclo de vida de um job (+ teste de ponta a ponta)
  git.rs          worktrees, commit, push seguro, detecção de host
  audit/mod.rs    detecção de ecossistemas, execução e diff antes/depois
  audit/parse.rs  parsers de npm, pnpm, yarn, cargo, pip-audit, govulncheck, osv
  claude.rs       execução headless do Claude Code e leitura do stream
  prompts.rs      prompts e corpo do PR
  verify.rs       sugestão e execução do comando de verificação
  providers.rs    gh / glab
  preview.rs      projeto rodando nas duas versões e imagens de antes e depois
  icons.rs        ícones dos projetos
  process.rs      execução de processos com log, timeout e cancelamento
  env_path.rs     reconstrói o PATH quando o app inicia com o sistema
  env_check.rs    diagnóstico das ferramentas instaladas
  tray.rs         ícone e menu da bandeja
  notify.rs       notificações nativas
src/              interface React
```

## Próximos passos possíveis

- Bitbucket/Gitea via API (hoje só a branch é enviada).
- Agrupar PRs de segurança de vários manifestos de um monorepo em PRs separados por ecossistema.
- Assinatura de commits (o app já respeita `commit.gpgsign` do seu git config).
