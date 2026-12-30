# Trocar o `mono` pelo Turborepo

1. Copie `turbo.json` para a raiz.
2. Copie `apps-server-package.json` para `apps/server/package.json`.
3. Em `pnpm-workspace.yaml`, use `packages: ["apps/*"]`.
4. Rode `pnpm add -D -w turbo` e `pnpm turbo dev`.

O `cargo run` não recarrega sozinho: troque o script `dev` por `bacon run-long`
ou `watchexec -r -e rs -- cargo run -p server`. Suba a infra antes, com
`docker compose -f infra/compose.yaml up -d --wait`.
