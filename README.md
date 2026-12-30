# Pagamentos

API em Rust (Axum), interface em React e um orquestrador próprio, o `mono`.

## Requisitos

Linux ou macOS, Rust estável, Node 22+, pnpm 10 e Docker com Compose.

## Comandos (na raiz)

| Comando | O que faz |
| --- | --- |
| `./mono dev` | Sobe infra, API e interface, nesta ordem, com recarga |
| `./mono dev --skip infra:up` | O mesmo, sem Docker |
| `./mono test` | Testa todos os projetos |
| `./mono test -f server` | Testa só a API |
| `./mono ci` | lint, testes e build, igual ao GitHub Actions |
| `./mono graph dev` | Mostra a ordem de execução |
| `./mono list` | Lista projetos, tarefas e pipelines |
| `./mono infra:down` | Desliga os serviços externos |

Interface: http://127.0.0.1:5173. API: http://127.0.0.1:3000/health.

## Estrutura

    mono.toml            tarefas, dependências e pipelines
    mono                 script de entrada
    tools/mono           orquestrador em Rust
    server          API Axum
    client          interface React
    packages/contracts   openapi.json gerado pela API # Removido temporiariamente
    infra/compose.yaml   PostgreSQL, Redis e RabbitMQ

## Contrato entre Rust e TypeScript

`server:openapi` gera `openapi.json` a partir das rotas anotadas com `utoipa`.
`client:types` transforma esse arquivo em tipos TypeScript. Mudou a API de forma
incompatível, o client deixa de compilar. Faça commit dos arquivos gerados: o CI
confere se estão atualizados. Com o `dev` aberto, rode `./mono client:types`
depois de mudar uma rota.

## Limites conhecidos do `mono`

- O cache só evita repetir tarefas; não guarda nem restaura artefatos.
- Não há cache remoto.
- Mudanças em `Cargo.toml` não reiniciam o `dev`; salve um arquivo em `src`.
- Não funciona no Windows fora do WSL (usa sinais e grupos de processos Unix).
- As senhas de `mono.toml` e `compose.yaml` são só para uso local.
