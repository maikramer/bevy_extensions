# VAEL_PATCH.md — fork do `bevy_elements`

Proveniência: crate publicado [`bevy-coven/bevy_elements`](https://github.com/bevy-coven/bevy_elements)
**0.8.1** (fingerprint `8da38e9d`, extraído do registry a 2026-12-07), copiado
integralmente — `src/`, `tests/`, `examples/`, `docs/` e as licenças MIT OR
Apache-2.0. Ligado por `[patch.crates-io]` no `Cargo.toml` do Vael **e** no da
engine (`vendor/bevy_elements`). Antes disto o jogo usava o crate do registry
sem modificações: não havia cópia alterada.

O upstream pede que os consumidores não façam patch de uma cópia
(`AGENTS.md` deles, *Source of truth*). A escala de jogo é uma decisão do Vael
(a noite dele está presa a um piso de exposição) e não um fix do crate; fica
aqui até o upstream oferecer o mesmo.

Des-vendor quando o upstream publicar uma escala de jogo equivalente
(`moon_gain`/`night_sky_gain` ou outra) numa versão que o Vael possa usar.

## Alterações locais (todas marcadas com `VAEL:` no sítio)

1. **`CelestialSettings` ganha duas escalas** (`src/celestial/mod.rs`), ambas
   `1.0` por omissão — o comportamento físico do crate não muda:
   - `moon_gain`: multiplica a iluminância da lua **na luz que a cena
     recebe** — a `Moon` `DirectionalLight` (fase, altura, nuvens e horizonte
     são sempre os do crate), a parte da lua na luz difusa do céu e a nuvem
     iluminada pela lua.
   - `night_sky_gain`: multiplica a luz própria do céu nocturno (airglow,
     luz zodiacal, estrelas) **só no `AmbientLight` da câmara** — a luz que a
     cena recebe. A cor de fundo por trás da atmosfera e a luz do céu que
     ilumina as nuvens ficam físicas: as estrelas são desenhadas nas mesmas
     unidades (`stars::star_illuminance_lux`) e um fundo levantado com a luz
     apagava-as todas; uma nuvem clara sob um céu negro lia mal.
   - **A exposição não se mexe**: `scene_illuminance` continua a medir a lua
     física (`CelestialFrame::moon_lux`). A luz vai em
     `CelestialFrame::played_moon_lux`. Assim uma noite de lua cheia lê mais
     clara que uma sem lua em vez de a câmara se fechar e anular a diferença.
2. **`cloud_ambient` passa a `sky_ambient`** com a radiância do céu nocturno
   como argumento; `cloud_ambient` fica como o céu físico (referência dos
   testes do crate).
3. **`update_ambient` com o probe do crate aceso**: devolve ao ambiente só a
   parte da luz do céu que a escala de jogo acrescentou (o cubemap composto
   nunca a teve). Com a escala a `1.0` é zero, como no upstream.
4. **A lua das nuvens é a lua jogada** (`src/clouds/mod.rs`): a cor da nuvem
   iluminada pela lua (`pick_light`), a iluminância difusa do céu e o
   `sky_ambient` das nuvens leem `played_moon_lux`. A lua é uma fonte de luz
   consistente — chão, céu e nuvem juntos; só o piso do céu nocturno é uma
   licença de jogo, e fica no ambiente.

5. **O passe de heat haze tem ordem explícita** (`src/heat_haze/gpu.rs`):
   estava em `Core3dSystems::PostProcess` só com `before(tonemapping)`, e
   portanto sem ordem contra o `cas` do Bevy (que só se ordena contra o fxaa
   e o smaa) nem contra o motion blur — todos viram o par ping-pong do
   `ViewTarget::post_process_write`. Com uma fogueira no ecrã, um quarto dos
   frames nocturnos do Vael saía mais escuro e mais quente, com o mundo
   principal igual de frame a frame (2026-12-08). Agora corre
   `after(motion_blur) · before(bloom) · before(tonemapping) · before(cas)`,
   no set público `HeatHazePass` (um host ordena os seus passes contra ele).
   O `Cargo.toml` do crate passa a pedir `bevy_anti_alias` e
   `bevy_post_process` (as âncoras); no workspace já estavam ligadas.

Campos novos em `CelestialFrame` (`played_moon_lux`) e em
`CelestialSettings`; os literais de `examples/isometric.rs` e
`tests/gpu_dressing.rs` ganharam `..default()`.

Testes novos no crate (`src/celestial/mod.rs`):
`the_game_scale_lights_the_scene_and_leaves_the_exposure_alone` e
`the_scaled_night_sky_is_the_same_glow_at_the_games_scale`.

Consumidor: `Vael/src/environment/skylight.rs` (`SkyLook`), que escreve as
duas escalas no crate. O jogo pesa-as antes: o `moon_gain` pela altura da lua
vista (o crate liga a luz da lua de golpe a −0,5°; no Vael ela entra de zero no
horizonte a inteira aos 5°) e o `night_sky_gain` pelo anoitecer. Documentação
do jogo: `Vael/docs/LIGHTING.md`.
