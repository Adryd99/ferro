# Ferro

Motore 3D in Rust per giochi FPS su PC (Windows e Linux), pensato perché l'unico sviluppatore
sia un agente AI: niente editor grafico, tutto si crea e si verifica da file di testo RON e
dalla CLI `ferro`. Primo gioco: il trainer angoli (`games/angle_trainer`).

- Design: [docs/design.md](docs/design.md)
- Decisioni (ADR): [docs/decisions/](docs/decisions/)
- Stato delle milestone: [docs/milestones/](docs/milestones/)
- Regole per l'agente: [CLAUDE.md](CLAUDE.md)

## Requisiti

- Rust tramite `rustup` (la versione è bloccata in `rust-toolchain.toml` e si installa da sola).
- Windows: Visual Studio Build Tools (MSVC). Linux: per i test grafici headless, Mesa
  lavapipe (`mesa-vulkan-drivers`).
- Git LFS per gli asset binari.

## Comandi principali

```sh
cargo ferro --help                         # CLI da sorgente
cargo test --workspace                     # test, variante con finestra
cargo test --workspace --no-default-features   # test, variante headless
cargo lint && cargo lint-headless          # clippy -D warnings
```
