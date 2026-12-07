# VAEL_PATCH.md — fork do `noetic`

Proveniência: upstream [`Heryk13/noetic`](https://github.com/Heryk13/noetic)
commit **`5d473f9070b03a3af351ed74978f5963ac44a4b7`** (0.0.5, 2026-12-02).
Inclui passos `Teach`, passos condicionados a capacidades e o abrigo `Home`.
A revisão anterior era `7a24992cac31466c62569f72a33668cedcbfc991` (`main`, versão 0.0.4 do
workspace; sem tag), actualizado a 2026-11-30 a partir do `c7026c7` (0.0.2) de
2026-11-29. Entre os dois: debug remoto, extensões em Rust (acções, condições,
sensores, curvas), estágios de vida e aprendizagem, humanos e facções.
MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Ligado por **path-dep**
directo do Vael (`noetic = { path = "../bevy_extensions/vendor/noetic/crates/noetic" }`):
o crates.io não serve — vê a alteração 1.

Des-vendor quando o upstream admitir `bevy ^0.20.1` (ou ao subir de versão:
reaplicar).

## Alterações locais (todas documentadas por comentário no sítio)

1. **Pin do Bevy** (`Cargo.toml` da raiz): `bevy = "=0.20.0"` → `"0.20.1"`.
   O pin exacto não resolve ao lado do `bevy = "0.20.1"` do Vael e de todos os
   `bevy_ext_*` (duas árvores de Bevy no mesmo build). 0.20.0 → 0.20.1 são dez
   commits de correcção e nenhum toca numa API que o runtime usa. O
   `[workspace]` do upstream fica como está: é o que resolve os
   `version.workspace = true` e os `[lints] workspace = true` dos crates.
2. **Ficheiros fora da cópia** (nenhum altera o código):
   - `.git/` — a proveniência é o SHA acima;
   - `CLAUDE.md` — instruções do upstream para agentes de código; não são
     regras deste monorepo;
   - `.cargo/config.toml` — só o linker `rust-lld` de Windows;
   - `Cargo.lock` — fixava o Bevy 0.20.0; regenera no primeiro build deste
     workspace (o lock que importa ao jogo é o da raiz do Vael);
   - `docs/*.xlsx`, `docs/diagrams/*.png`, `docs/images/`,
     `docs/prototype/` — binários de documentação (~5 MB). Ficam os `.md` e
     os `.mmd`;
   - `.github/` — a CI do upstream.
3. **Sem a feature `debug`** no Vael: ela acrescenta um segundo `RemotePlugin`
   (pânico ao lado do BRP do jogo) e apaga os métodos que não são dela. O Vael
   serve os mesmos três métodos `noetic.*` no seu BRP
   (`Vael/src/fauna/wildlife/remote.rs`), com os tipos públicos de `debug.rs`.

## O que o crate não traz

O runtime **só pensa**: escreve um `MoveIntent` por passo fixo e o jogo move
o corpo. Não tem (2026-11-30, 0.0.4): predação (um animal não vê outro como
presa nem ameaça; as lutas são só da mesma espécie), quantidade de comida, um
evento Bevy de morte/ruído/dano, nem entrada de ruído. Desde a 0.0.3 o jogo
pode escrever sensores e condições em Rust: o Vael regista o sensor
`predator` (as presas sentem os predadores) e a condição `prey_near` (a caça
entra na escolha). O resto continua em `Vael/src/fauna/wildlife/`, sem tocar
neste fork. Detalhe em
`Vael/docs/WILDLIFE.md`.

## Como correr

Nesta pasta (tem workspace próprio; o `target/` fica aqui e é ignorado):

```bash
cargo test -p noetic_core     # sem Bevy
cargo test -p noetic          # runtime; compila o Bevy com as features por omissão
cargo check -p noetic_editor  # editor 2D de cérebros (opcional; não verificado a 2026-11-30)
```

Estado da suíte a 2026-11-30 (Bevy 0.20.1, rustc 1.100.0): `noetic_core`
154 (145 unitários + 6 + 3 golden), `noetic` 7 (5 unitários + 1 de
integração + 1 doctest), headless.

## Como actualizar o fork

```bash
git clone https://github.com/Heryk13/noetic /tmp/noetic-upstream
git -C /tmp/noetic-upstream diff 5d473f9..<novo-sha> --stat -- crates assets examples tests
```

Copiar os ficheiros alterados para cá, manter o pin `"0.20.1"` (ou trocar pelo
que o upstream passar a admitir), correr a suíte acima e o `cargo check
--release -p vael` no Vael antes de commitar.
