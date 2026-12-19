# Lanterneiro

> Tira a ferrugem dos seus repositórios.

Em Minas, lanterneiro é quem conserta a lataria do carro e tira a ferrugem. Aqui,
ele faz isso com as dependências vulneráveis dos seus projetos.

App desktop (Tauri 2 + Rust + React) que mantém seus repositórios git com o
Claude, usando a **sua assinatura** por meio do Claude Code CLI.

- Você cadastra as pastas dos repositórios.
- O app inicia junto com o computador e fica na bandeja.
- **Uma vez por semana** ele audita as dependências de cada repositório. Se
  houver vulnerabilidade, o Claude corrige numa branch separada, o app roda os
  testes, faz push e abre um PR (GitHub) ou MR (GitLab), e você recebe uma
  notificação para revisar e fazer o merge.
- Você também pode pedir **features** e **correções de bug** pela interface:
  mesmo fluxo de branch, testes, PR e notificação.
- O app **nunca faz merge** e **nunca faz push na branch padrão**.

A arquitetura completa está em [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

![Repositórios](docs/screenshots/repositorios.png)
![Resultado de uma varredura](docs/screenshots/varredura.png)

_As telas acima usam dados de exemplo._

## Requisitos

Essenciais:

| Ferramenta | Para quê | Instalação |
|---|---|---|
| git | worktrees, commit e push | https://git-scm.com |
| Claude Code CLI | o trabalho de correção e implementação | `npm install -g @anthropic-ai/claude-code` (ou o instalador oficial). Depois rode `claude` uma vez e faça `/login` com a sua conta Pro/Max. |
| GitHub CLI e/ou GitLab CLI | abrir os PRs/MRs | https://cli.github.com e depois `gh auth login`; https://gitlab.com/gitlab-org/cli e depois `glab auth login` |

Auditoria (instale as dos ecossistemas que você usa; o `osv-scanner` sozinho já cobre quase tudo):

| Ecossistema | Ferramenta usada | Instalação |
|---|---|---|
| Qualquer um (reserva) | `osv-scanner` | `brew install osv-scanner` ou `go install github.com/google/osv-scanner/v2/cmd/osv-scanner@latest` |
| npm / pnpm / Yarn 1 | `npm audit`, `pnpm audit`, `yarn audit` | vêm com o Node.js / pnpm / yarn |
| Rust | `cargo audit` | `cargo install cargo-audit --locked` |
| Python (requirements*.txt) | `pip-audit` | `pipx install pip-audit` |
| Go | `govulncheck` | `go install golang.org/x/vuln/cmd/govulncheck@latest` |
| poetry, uv, Pipfile, Gemfile, composer, Yarn Berry… | `osv-scanner` | acima |

A tela **Configurações → Ferramentas** mostra o que está instalado e
autenticado, com o comando de instalação do que faltar.

Para compilar o app: Rust estável, Node.js 20+ e as dependências de sistema do
Tauri (https://tauri.app/start/prerequisites/). No Linux (Debian/Ubuntu):

```bash
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libsoup-3.0-dev libxdo-dev build-essential pkg-config libssl-dev
```

## Rodar e gerar o instalador

```bash
npm install
npm run tauri dev        # desenvolvimento com recarga
npm run tauri build      # instalador em src-tauri/target/release/bundle/
```

O build gera `.dmg`/`.app` no macOS, `.msi`/`.exe` no Windows e
`.deb`/`.rpm`/`.AppImage` no Linux.

## Versões e atualização automática

Cada push na `master` roda o workflow `.github/workflows/ci.yml`, que testa, compila, assina e
publica uma versão nova para Linux (`.AppImage` e `.deb`) em
[Releases](https://github.com/Ferrugem-de-Minas/lanterneiro/releases). Mudanças só em documentação não
geram versão.

O app instalado procura versão nova ao abrir e a cada 5 minutos, baixa em segundo plano e pergunta
antes de reiniciar. Prefira o **AppImage**: ele se atualiza sem pedir senha. O `.deb` pede a senha
do computador a cada atualização.

O número da versão é o `<maior>.<menor>` do `tauri.conf.json` mais o número da execução do workflow.

Testes do núcleo (incluem um teste de ponta a ponta com git real e um Claude
simulado):

```bash
cd src-tauri && cargo test
```

## Primeiro uso

1. Instale e abra o app. Na primeira execução ele se registra para iniciar com
   o sistema (dá para desligar em Configurações).
2. Em **Configurações → Ferramentas**, confira se o Claude aparece como
   "logado com a assinatura" e se o `gh`/`glab` está autenticado.
3. Em **Repositórios → Adicionar repositório**, escolha uma ou várias pastas.
   Cada uma precisa ter um remote `origin`. O app detecta o host, a branch
   padrão e sugere um comando de verificação (ex.: `npm ci && npm run build && npm test`).
   Revise esse comando no detalhe do repositório: é ele que decide se o PR sai
   pronto ou como rascunho.
4. Com "Varrer ao cadastrar" marcado, a primeira varredura entra na fila na
   hora. Depois disso, ela roda toda semana no dia e na hora configurados
   (padrão: segunda, a partir das 9h).
5. Para pedir uma feature ou correção, abra o repositório, escolha o tipo,
   escreva título e descrição e envie. Você é avisado quando o PR estiver pronto.

Fechar a janela só a esconde; o app continua na bandeja. Para sair de verdade,
use **Sair** no menu da bandeja.

## Como cada job funciona

1. Cria um `git worktree` isolado a partir de `origin/<branch padrão>`
   (seu checkout e suas alterações locais não são tocados).
2. Varredura: roda as auditorias e filtra pela severidade mínima.
3. O Claude trabalha no worktree, sem permissão para commit, push ou `gh`/`glab`.
4. O app roda o comando de verificação e, na varredura, audita de novo para
   confirmar o que foi corrigido. Se algo falhar, retoma a mesma sessão do
   Claude com o erro (até 2 rodadas extras, configurável).
5. Commit, push da branch `ai-maintainer/...` e abertura do PR, que traz a
   tabela das vulnerabilidades corrigidas e pendentes, o resultado dos testes e
   os arquivos alterados. Se os testes falharam, o PR sai como rascunho.
6. Notificação nativa. O app acompanha o PR e marca como mergeado ou fechado
   quando você agir.

## Configurações principais

| Configuração | Padrão |
|---|---|
| Dia e hora da varredura semanal | segunda, 9h (horários perdidos rodam quando o app abre) |
| Jobs em paralelo | 2 (no máximo 1 por repositório) |
| Severidade mínima | baixa (severidade desconhecida sempre entra) |
| Rodadas extras de correção | 2 |
| PR em rascunho se os testes falharem | sim |
| Pular a semana se o PR de segurança anterior ainda estiver aberto | sim |
| Prefixo das branches | `ai-maintainer/` |
| Idioma dos PRs | português do Brasil |
| Permitir `ANTHROPIC_API_KEY` | não (força o uso da assinatura) |

Por repositório: ativo, varredura semanal, branch padrão, comando de verificação
e instruções extras para o Claude ("não atualize o React", "use pnpm"…).

## Sobre a assinatura do Claude

O app chama o Claude Code instalado na sua máquina (`claude -p`). Ele usa o
login que você fez no CLI, então cada job consome o limite de uso do seu plano.
Quando o limite acaba, o job volta para a fila sozinho e roda de novo depois do
horário de liberação. Com muitos repositórios, deixe "Jobs em paralelo" baixo
e, se quiser, escolha um modelo e um nível de esforço mais leves para as
varreduras em Configurações.

## Problemas comuns

- **"programa `npm` não encontrado" só quando o app inicia com o sistema**: o
  app reconstrói o PATH a partir do seu shell de login, mas gerenciadores como
  nvm/asdf podem ficar de fora. Adicione as pastas em Configurações → Pastas
  extras no PATH.
- **O Claude diz que não está logado**: rode `claude` no terminal e use `/login`.
- **O PR não abriu, só a branch foi enviada**: instale e autentique o `gh` ou
  o `glab`, ou o host não é GitHub/GitLab.
- **macOS bloqueia o app baixado**: builds sem assinatura da Apple precisam de
  clique direito → Abrir na primeira vez.

## Dados

Banco SQLite, logs e worktrees ficam na pasta de dados do app (mostrada no
rodapé de Configurações): `~/Library/Application Support/dev.albert.repo-maintainer`
no macOS, `%APPDATA%\dev.albert.repo-maintainer` no Windows e
`~/.local/share/dev.albert.repo-maintainer` no Linux.
