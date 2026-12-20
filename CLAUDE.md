# Project instructions

## Language

Everything public on GitHub is written in English, even when the conversation with the maintainer is in Portuguese:

- commit messages, pull requests, issues and release notes;
- the repository description and topics;
- `README.md` and new files in `docs/`.

Brazilian Portuguese is kept in two places:

- **`README.pt-BR.md`**: the translation of `README.md`. Each file links to the other at the top. When you change one, change the other in the same commit.
- **The app interface**: it is in Portuguese today. Write new interface text in Portuguese too, and don't mix languages on a screen. Move it to English or add translations only when asked.

If `README.md` is still in Portuguese, don't mix languages in it. Move the text to `README.pt-BR.md` and write the English `README.md` when the maintainer asks, and always before the repository becomes public.

Don't rewrite old commits or translate existing code comments just to change their language.

## Terminal tools (MCP)

- Everything the app does can be asked from the terminal, through the tools in `src/mcp/`. A new action, field or setting in the app needs its tool too, described in `tools.json`; a test checks that both match.
- Tool names, parameters, descriptions and replies to Claude are always in English, without `tr`. The confirmation window and the **Claude** panel follow the language of the interface.
- Reading is free. What is hard to undo, reaches someone else or runs code waits for the confirmation window, which shows exactly what will happen.
- Passwords, tokens and codes are typed in that window, and secrets in replies come as `‹hidden›`. Never send them to Claude.

## Commits and releases

- Every push to `master` that changes anything other than `.md` files or `docs/` builds and publishes a new version, and installed apps update themselves to it.
- The release notes are the message of the last commit in the push, so write it for users: what changed for them, in plain English.
- Commit messages follow Conventional Commits: `feat:`, `fix:`, `docs:`, `refactor:`, `test:`, `chore:` and so on, with `!` for breaking changes (`feat!:`). After the type, say what changed for users, because this line opens the release notes: `feat: open the folder picker where you added the last project`.
- For a change that doesn't affect the app (a license, for example), add `[skip ci]` to the commit message.
- Never commit tokens, passwords, keys or real server names, including in screenshots and examples.
