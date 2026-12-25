# Lanterneiro

> Tira a ferrugem dos seus projetos.

Em Minas, lanterneiro é quem conserta a lataria do carro. Aqui, ele cuida dos seus
repositórios: você escreve o que quer mudar ou o que está quebrado, e o Claude faz.
Pedir, acompanhar, testar o resultado e aprovar acontece tudo na janela do app, sem terminal.

> **Leve na memória: o Lanterneiro usa cerca de 136 MB de RAM.**
> Sem Electron e sem Chromium embutido: a janela usa o WebKit que o Linux já tem, e o resto roda em Rust.
> Medido no Ubuntu 24.04 depois de um dia aberto, somando todos os processos do app (PSS).

![Todos os pedidos](docs/screenshots/pedidos.png)

- **Peça em qualquer projeto.** Escreva a funcionalidade ou o bug, cole imagens, ou
  aproveite uma issue aberta do GitHub ou GitLab.
- **Veja o plano antes**, se quiser. Nada muda no código até você aprovar.
- **Acompanhe ao vivo**: as tarefas, o que o Claude está fazendo agora e os arquivos que já mudaram.
- **Converse.** Se faltar uma informação, o Claude pergunta. Você pode escrever enquanto
  ele trabalha ou pedir ajustes depois: tudo continua na mesma branch e no mesmo PR.
- **Veja funcionando antes de aprovar**: imagens de antes e depois da página que mudou, e um
  botão que abre a versão nova e a atual lado a lado, em cópias separadas da sua pasta.
- **Aprove ali mesmo.** Testes, verificações do servidor, conflitos e comentários do PR
  aparecem no pedido. O Claude resolve conflitos e comentários quando você pede.
- **Você decide.** O app abre o PR (GitHub e Bitbucket) ou MR (GitLab) e avisa. Nada entra na branch padrão
  sem o seu clique em **Aprovar e juntar**, com confirmação.
- **Muitos projetos?** Eles ficam agrupados por empresa, com ícone e busca (Ctrl+K).

![Um pedido em andamento](docs/screenshots/andamento.png)
![Resultado antes e depois](docs/screenshots/revisao.png)
![Projetos por empresa](docs/screenshots/projetos.png)

_As telas acima usam dados de exemplo._

O Lanterneiro usa a **sua assinatura** do Claude, por meio do Claude Code instalado no
computador. Se quiser, ele também verifica uma vez por semana as dependências vulneráveis de
um projeto; isso é ligado em cada projeto, na aba **Segurança**.

A arquitetura completa está em [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Uso pelo terminal (MCP)

Enquanto está aberto, o Lanterneiro atende pedidos do [Claude Code](https://claude.com/claude-code) do terminal. Cadastre uma vez:

```bash
claude mcp add --scope user lanterneiro -- lanterneiro mcp
```

No AppImage, troque o segundo `lanterneiro` pelo caminho do arquivo; o botão **Claude** mostra o comando pronto. Depois é
só pedir: "peça no projeto da loja a correção do frete zerado e me avise quando o PR abrir".

- Com o app fechado, as ferramentas avisam que é preciso abrir.
- Cobre o app inteiro: projetos, empresas, ícones, pedidos, planos, conversa, acompanhamento, imagens do resultado,
  revisão e merge do PR, issues e configurações.
- **Espera a sua confirmação na janela do Lanterneiro:** criar pedidos, responder ao Claude que trabalha no projeto,
  aprovar planos, juntar o PR e excluir.
- O botão **Claude** mostra o que foi feito, com **Desfazer** para o pedido inteiro. O que você mudou depois fica
  como você deixou. O histórico some quando o app fecha.
- O Claude recebe o que pedir: pedidos, código e registros. Tokens e senhas viram `‹hidden›` antes; um segredo num
  lugar comum pode passar.
- A comunicação passa por um soquete local (`$XDG_RUNTIME_DIR/lanterneiro.sock`) que só o seu usuário acessa. Não abre
  porta de rede.

Os nomes das ferramentas e as respostas para o Claude são sempre em inglês. O código está em `src-tauri/src/mcp.rs` e `src/mcp/`; as ferramentas estão descritas em `tools.json`.

## Requisitos

Essenciais:

| Ferramenta | Para quê | Instalação |
|---|---|---|
| git | worktrees, commit e push | https://git-scm.com |
| Claude Code CLI | o trabalho de correção e implementação | `npm install -g @anthropic-ai/claude-code` (ou o instalador oficial). Depois rode `claude` uma vez e faça `/login` com a sua conta Pro/Max. |
| GitHub CLI e/ou GitLab CLI | abrir os PRs/MRs | https://cli.github.com e depois `gh auth login`; https://gitlab.com/gitlab-org/cli e depois `glab auth login` |
| Token do Bitbucket Cloud | abrir os PRs no Bitbucket | crie em https://id.atlassian.com/manage-profile/security/api-tokens, com escopos `read:repository`, `read:pullrequest` e `write:pullrequest`, e salve em **Configurações → Ferramentas** |

Só para a verificação de segurança (instale as dos ecossistemas que você usa; o `osv-scanner` sozinho já cobre quase tudo):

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

1. Instale e abra o app. Na primeira execução ele se registra para iniciar com o sistema
   (dá para desligar em Configurações).
2. Se faltar algo essencial, um aviso aparece no topo. Em **Configurações → Ferramentas**,
   confira se o Claude aparece como "logado com a assinatura" e se o `gh`/`glab` está autenticado.
3. Clique em **Adicionar projeto** e escolha uma ou várias pastas. Cada uma precisa ter um
   remote `origin`. O app detecta o host, a branch padrão e sugere um comando de testes
   (ex.: `npm ci && npm run build && npm test`). Revise em **Ajustes do projeto**: é ele que
   decide se o PR sai pronto ou como rascunho.
4. Escreva o pedido e clique em **Pedir ao Claude** (Ctrl+Enter). Ctrl+N começa outro de qualquer tela.

Fechar a janela só a esconde; o app continua na bandeja. Para sair de verdade, use **Sair**
no menu da bandeja.

## Como um pedido funciona

1. O app cria um `git worktree` isolado a partir de `origin/<branch padrão>`: a sua pasta e as
   suas alterações locais não são tocadas.
2. Com **Mostrar um plano antes**, o Claude só lê o projeto e descreve o que fará. Ele
   começa quando você aprova.
3. O Claude trabalha no worktree, sem permissão para commit, push ou `gh`/`glab`. Se faltar
   uma informação essencial, ele pergunta e espera.
4. O app roda o comando de testes. Se falhar, devolve o erro ao Claude (até 2 rodadas extras, configurável).
5. Commit, push da branch `ai-maintainer/...` e abertura do PR. Se os testes continuam
   falhando, ele sai como rascunho. Pedidos feitos a partir de uma issue a fecham no merge.
6. Você revisa na aba **Resultado** e aprova. A aprovação vale para o commit que estava na tela e
   respeita as regras do repositório: se ele exige outra revisão, o botão espera.
7. Uma mensagem nova retoma a mesma conversa e atualiza o mesmo PR. Se ele já foi
   aceito ou fechado, as mudanças vão para um PR novo.

### Ver o resultado

Na primeira vez, o app sugere o comando que abre o projeto (ex.: `npm install && npm run dev`).
Ele roda numa cópia separada, com uma porta livre em `$PORT`. Arquivos fora do git, como o `.env`,
só são copiados se você marcar; não use os que apontam para dados reais. As imagens de antes e
depois precisam do Google Chrome, do Chromium ou do Edge instalado e mostram a página sem login.

A verificação de segurança audita as dependências, pede a correção ao Claude, testa, audita
de novo e abre um PR com a tabela do que foi corrigido e do que ficou pendente.

## Configurações principais

| Configuração | Padrão |
|---|---|
| Dia e hora da verificação de segurança | segunda, 9h (horários perdidos rodam quando o app abre) |
| Pedidos ao mesmo tempo | 2 (no máximo 1 por projeto) |
| Severidade mínima | baixa (severidade desconhecida sempre entra) |
| Rodadas extras de correção | 2 |
| PR em rascunho se os testes falharem | sim |
| Pular a semana se o PR de segurança anterior ainda estiver aberto | sim |
| Prefixo das branches | `ai-maintainer/` |
| Idioma dos PRs | português do Brasil |
| Permitir `ANTHROPIC_API_KEY` | não (força o uso da assinatura) |

Por projeto: ativo, verificação de segurança (desligada ao adicionar), branch padrão,
comando de testes, comando que abre o projeto, empresa, ícone e instruções extras para o Claude
("não atualize o React", "use pnpm"…). Em **Organizar**, na barra lateral, dá para mudar a empresa
de vários projetos de uma vez.

## Sobre a assinatura do Claude

O app chama o Claude Code instalado na sua máquina (`claude -p`). Ele usa o
login que você fez no CLI, então cada job consome o limite de uso do seu plano.
Quando o limite acaba, o job volta para a fila sozinho e roda de novo depois do
horário de liberação. Com muitos repositórios, deixe "Pedidos ao mesmo tempo" baixo
e, se quiser, escolha um modelo e um nível de esforço mais leves em
Configurações.

## Problemas comuns

- **"programa `npm` não encontrado" só quando o app inicia com o sistema**: o
  app reconstrói o PATH a partir do seu shell. Se algo ainda ficar de fora, adicione a
  pasta em Configurações → Pastas extras no PATH.
- **O Claude diz que não está logado**: rode `claude` no terminal e use `/login`.
- **O PR não abriu, só a branch foi enviada**: instale e autentique o `gh` ou
  o `glab`, ou salve o token do Bitbucket nas configurações. Outros hosts, inclusive
  o Bitbucket Data Center, precisam que você abra o PR à mão.
- **macOS bloqueia o app baixado**: builds sem assinatura da Apple precisam de
  clique direito → Abrir na primeira vez.

## Dados

Banco SQLite, logs, imagens anexadas e worktrees ficam na pasta de dados do app (mostrada no
rodapé de Configurações): `~/Library/Application Support/dev.albert.repo-maintainer`
no macOS, `%APPDATA%\dev.albert.repo-maintainer` no Windows e
`~/.local/share/dev.albert.repo-maintainer` no Linux.

## Licença

MIT. Veja [LICENSE](LICENSE).
