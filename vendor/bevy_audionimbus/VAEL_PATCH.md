# bevy_audionimbus 0.2.1 — patch do Vael

Cópia do crate publicado (crates.io, commit upstream `8cb4dd7`), ligada por
`[patch.crates-io]` no `Cargo.toml` do Vael e no da engine. O `Cargo.toml.orig`
é o manifesto original; o `Cargo.toml` usa `audionimbus` 0.18 e a dev-dependência descrita abaixo.

- **Fontes que saem do orçamento de reflexos saem do passe** (`src/sim.rs`,
  `reflections_thread`). O `publish` já dava os `max_sources` lugares às fontes
  mais próximas, mas a thread só passava inputs às escolhidas — e o Steam Audio
  só muda o `enabled` de uma fonte quando recebe inputs (`iplSourceSetInputs`).
  Uma fonte que perdia o lugar ficava no passe para sempre: contada contra o
  máximo (o Steam Audio avisa «Simulating reflections for N sources, which is
  more than the max (M)» em **todas** as passagens e corta as mais recentes,
  por ordem de inserção) e ray-traced para um reverb que o processador já não
  tocava. No Vael todos os sons posicionais pedem reflexos — 15 loops de
  cachoeira e 2 de água nascem ao arranque, a qualquer distância —, pelo que a
  conta passava 8 desde o boot. Agora, ao sair do orçamento, a thread envia à
  fonte inputs sem o parâmetro de reflexos, e ela deixa de contar. O mesmo
  vale para uma fonte que o jogo já largou mas o simulador ainda tem (um
  one-shot que acabou): ela só sai do simulador no commit da thread directa,
  que corre em paralelo — sem ser desligada, contava mais uma passagem
  (um aviso isolado por one-shot; foi o que a primeira verificação ao vivo
  mostrou).
- `[dev-dependencies]`: `audionimbus-sys = "=4.8.2-rc.6"`, só para os testes —
  a macro `log_callback!` do `audionimbus` nomeia o crate `audionimbus_sys` no
  sítio onde é chamada, e o tipo do callback não é reexportado.
- `Cargo.lock` local: nasceu ao correr a suíte a partir desta pasta, com as
  versões do `Cargo.lock` da engine. Como dependência por caminho ele é
  ignorado (manda o lock do workspace).
- Teste de regressão em `src/sim.rs`
  (`a_source_that_leaves_the_budget_leaves_the_reflections_pass`): instala o
  callback de log do Steam Audio, confirma (fase de controlo) que o aviso é
  capturado e verifica duas trocas: uma fonte mais próxima toma o lugar da
  outra, e o jogo larga uma fonte que o simulador ainda tem — nenhuma faz o
  aviso aparecer.
  Corre a partir desta pasta, com o target da engine para reaproveitar artefactos:
  `CARGO_TARGET_DIR=../../target cargo test --lib --no-default-features --features kira,auto-install`.
  Sem o fix o teste falha com «the first source stayed in the reflections
  pass» (ou, sem o desligar das fontes largadas, «a dropped source stayed in
  the reflections pass»).
  A engine tem um teste equivalente pela API pública
  (`bevy_ext_audio/src/audio_space.rs`,
  `a_source_that_leaves_the_reflection_budget_is_switched_off`), que corre no
  `cargo test -p bevy_ext_audio` normal.

Des-vendor quando o upstream fizer o mesmo (ou ao subir de versão: reaplicar).
