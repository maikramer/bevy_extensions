# Forks vendorizados (Bevy 0.20)

**Revisão 2026-12-08 (ronda de atualização)**: os 13 forks foram comparados com
o upstream (índice do crates.io + repositório, por SHA). **Todos estão na última
versão publicada** e nenhum patch local foi aceite a montante — nenhuma condição
de des-vendor está reunida. A acompanhar:
- o `main` do Jackdaw (`jbuehler23/jackdaw`) tem 39 commits por publicar que
  tocam o `jackdaw_runtime` e o `jackdaw_scene_types` (dock/feathers): a
  próxima tag obriga a rebasear os três patches de performance;
- `rerecast` 1.0.0 saiu a 2026-11-15 (sem `bevy_reflect`), mas o
  `bevy_rerecast_core` 0.6.1 ainda pede `rerecast ^0.5` e os fixes do
  `poly_mesh.rs` não estão a montante — fica na linha 0.5.1;
- `bevy_fluid` (git, `rev 2bfa8d7`, no `Cargo.toml` do Vael) **não** passa para o
  registry: o 0.1.0 publicado difere em 8 ficheiros de `src/` e declara
  `glam ^0.34.3` e `pollster ^1`, fora da árvore do Bevy 0.20 (glam 0.33);
- `noetic` 0.0.5 e `bevy_skeleton_modifiers` 0.1.1 continuam presos: o upstream
  ainda declara `bevy =0.20.0` e `=0.19.1`.

Os `Cargo.lock` destas pastas vêm dentro do `.crate` publicado. Só os que estão
em `exclude` no `Cargo.toml` da raiz resolvem sozinhos; os do `bevy_lights`,
`jackdaw_runtime` e `jackdaw_scene_types` não estão em `members` nem em
`exclude` e dão «current package believes it's in a workspace when it's not» —
os patches desses três testam-se pelo workspace do Vael.

**Adição 2026-12-07 — `bevy_elements/`**: cópia do crate publicado
(`bevy_elements` 0.8.1, bevy-coven) com a **escala de jogo da lua e do céu
nocturno**, ligada por `[patch.crates-io]` no `Cargo.toml` do Vael **e** no da
engine (por enquanto só o jogo o usa). A noite do Vael está presa a um piso de
exposição onde as luzes práticas leem; a essa exposição a lua física (0,31 lux
na lua cheia) e o céu sem lua não chegam a um nível de cor.
`CelestialSettings::{moon_gain, night_sky_gain}` (1,0 = o crate físico)
multiplicam a luz que a cena recebe — a lua com a fase, a altura, as nuvens e o
horizonte do crate — sem mexer na medição da exposição. Detalhe, testes e
condição de des-vendor em [`bevy_elements/VAEL_PATCH.md`](bevy_elements/VAEL_PATCH.md).

**Adição 2026-11-29 — `noetic/`**: cópia do repositório upstream
[`Heryk13/noetic`](https://github.com/Heryk13/noetic) (0.0.5, MIT/Apache) no
commit [`5d473f9`](https://github.com/Heryk13/noetic/commit/5d473f9070b03a3af351ed74978f5963ac44a4b7),
ligada por **path-dep** do Vael (`noetic = { path = … }`; não é
`[patch.crates-io]`). Runtime de cérebros de animais para a vida selvagem do
Vael (`Vael/src/fauna/wildlife/`): necessidades, sentidos, fuga, manadas,
território — só pensa, o jogo move o corpo. Única alteração de conteúdo: o pin
`bevy = "=0.20.0"` → `"0.20.1"` (o exacto não resolve ao lado do Vael). Tem
workspace próprio, suíte própria (núcleo 119 + runtime 3 a 2026-11-29) e o
que ficou de fora da cópia em [`noetic/VAEL_PATCH.md`](noetic/VAEL_PATCH.md).
Des-vendor quando o upstream admitir `bevy ^0.20.1`.

- `bevy_flora` **0.48.0**, commit publicado [`c696c5e7`](https://github.com/bevy-coven/bevy_flora/commit/c696c5e73c801d11ef2c22de93cbaba9a2984b5a).
  O teste de costuras das malhas segue o [upstream `0e51f9b3`](https://github.com/bevy-coven/bevy_flora/commit/0e51f9b3d11a53e0941b1e1931db1194c3526101).
  A transição gradual de `TreeCondition` convive com a neve por copa e os
  grupos de pinhas do Vael. O `MeshTag` usa 7 bits para o visual do pool,
  11 para a condição e 14 para a copa. A neve tem 62 intervalos e o valor
  reservado zero indica que vale a neve global.
- `bevy_grass` **0.20.6** inclui as mudanças em `src/` e os testes de
  propriedades do upstream até [`b0215ad9`](https://github.com/GEMI/bevy-grass/commit/b0215ad9f808481839150e156a59c00fbac3480e).
- `avian3d` **0.8.0** incorpora as duas mudanças de runtime do upstream
  até [`85e38751`](https://github.com/avianphysics/avian/commit/85e38751db4028363d02c683a8905da41f4edbaf).
- `rerecast` **0.5.1** mantém os patches de robustez usados pelo Vael.
  `bevy_rerecast_core` 0.6.1 requer `rerecast ^0.5`. Consulte
  [VIBER_PATCH.md](rerecast/VIBER_PATCH.md) para os deltas desta linha.

**Adição 2026-11-29 — `bevy_audionimbus/`**: cópia do crate publicado
(`bevy_audionimbus` 0.2.1) com o fix do orçamento de reflexos, ligada por
`[patch.crates-io]` no `Cargo.toml` do Vael **e** no da engine (é o
`bevy_ext_audio` que o usa). A thread de reflexões só passava inputs às fontes
escolhidas, e o Steam Audio só desliga uma fonte quando recebe inputs: as que
saíssem do orçamento ficavam no passe, contadas contra o máximo («Simulating
reflections for N sources, which is more than the max (8)» a cada frame) e
roubando o lugar às mais próximas. Detalhe, testes e como correr em
[`bevy_audionimbus/VAEL_PATCH.md`](bevy_audionimbus/VAEL_PATCH.md). Des-vendor
quando o upstream fizer o mesmo.

**Adição 2026-11-25 — `bevy_lights/`, `jackdaw_runtime/`, `jackdaw_scene_types/`**:
cópias dos crates publicados (`bevy_lights` 0.5.0, `jackdaw_*` 0.20.2) com
patches de performance, ligadas por `[patch.crates-io]` no `Cargo.toml` do
Vael. O fogo do `bevy_lights` lê o tempo de `globals.time` em vez de escrever
os materiais partilhados por frame (re-extraía ~240 malhas/frame); o
`y_sort`/`snap_cameras` do Jackdaw saem logo sem `YSort`/`PixelCanvas` e o
`promote_material_texture_formats` só olha para os materiais que mudaram.
Detalhe e medições em cada `VAEL_PATCH.md` e em `Vael/docs/PERF_BASELINE.md`
(*Varrimento do mapa e trabalho por frame*). Des-vendor quando o upstream
fizer o mesmo.

**Adição 2026-11-24 — `bevy_grass/`**: fork de longa duração do upstream
`GEMI/bevy-grass` tag **`v0.20.6`** (rev `6e93deb8`, a mesma revisão do
pacote do crates.io que o `bevy_ext_grass` pinava). Ao contrário dos outros
entries deste ficheiro, não é um port nem um fix a re-aplicar: é onde vivem
as melhorias de **performance, densidade e variedade** (trigo, flores, outros
capins, comprimento) que o upstream declara fora de alcance
(`docs/roadmap.md`, *Non-goals*). Ligado por **path-dep**
(`{ version = "=0.20.6", path }`), não por `[patch.crates-io]`: a extensão
`bevy_ext_grass_jackdaw` compila num shim com workspace próprio, onde um
patch da raiz não se aplica. Tem workspace próprio, suíte própria (251 + 39
doctests + 27 GPU + 3 do bench a 2026-11-24) e o que ficou de fora da tag em
[`bevy_grass/VAEL_PATCH.md`](bevy_grass/VAEL_PATCH.md). Sem des-vendor
previsto. Melhorias dentro dele até 2026-11-24: **comprimento**
(`height_bias`, `height_patches`/`height_patch_size`), **cabeças**
(`head_shape`, `heart_color`, `heart`, `head_bulge`; flag `GRASS_HEAD`) e o
grupo de presets `GrassStyle::VAEL` (`FLOWERING_MEADOW`, `WHEAT_FIELD`,
`PASTURE`).
Chegam ao `.bsn` pela feature `fork` do `bevy_ext_grass`.

**Adição 2026-11-15 — `bevy_skeleton_modifiers/`**: fork do upstream
`jmwmulle/bevy_skeleton_modifiers` tag `v0.1.1` (rev `9d2175e`, 2026-10-09),
portado a Bevy **0.20.1** + glam **0.33** (o upstream declara no próprio
release que 0.1.1 não migra para Bevy 0.20). Ligado por **path-dep** do
`bevy_ext_physics` (não `[patch.crates-io]` — não há versão registry
compatível a interceptar). Diffs e gate (suíte golden do Godot 4.7.2, 29/29
com o golden `ccd_warm` saltado por divergência caótica da glibc local,
pré-existente ao port) em
[`bevy_skeleton_modifiers/VAEL_PATCH.md`](bevy_skeleton_modifiers/VAEL_PATCH.md).
Des-vendor quando o upstream publicar bevy 0.20. Consumidor: a migração do IK
do `bevy_ext_physics/src/ik.rs` para a pilha de modificadores do crate
(TwoBoneIk/SpringBoneChain; pés, look-at da cabeça e springs de criaturas).

**Atualização 2026-11-11**: os quatro forks restantes do ecossistema de
navegação saíram no crates.io com Bevy 0.20 e foram **removidos do vendor**:

| Fork removido | Substituído por | Verificação |
|---------------|-----------------|-------------|
| `bevy_rerecast` 0.5.0 | **0.6.0** (crates.io, 2026-10-26) | `default-features = false, features = ["bevy_mesh"]` (sem editor/debug) |
| `bevy_rerecast_core` 0.5.0 | **0.6.0** (transitivo) | bevy 0.20 + `bevy_shape` |
| `bevy_landmass` 0.13.0 (branch) | **0.13.0** (crates.io, 2026-10-27) | release do mesmo branch bevy-0.20 |
| `landmass_rerecast` 0.3.0 | **0.4.0** (crates.io, 2026-10-27) | ponte para o rerecast 0.5 |

O `rerecast` **0.5.0** também resolve do registry, mas os dois fixes de
robustez do Viber não entraram nessa versão. Continua a ser o **único** path
vendor: `vendor/rerecast` é o 0.5.0 publicado + os dois fixes de
`src/poly_mesh.rs` (`VIBER_PATCH.md`), ligado por `[patch.crates-io]`.

Validação: `cargo check --lib` e `cargo test --test nav_navmesh` (7/7) +
`cargo test --lib nav::` (4/4) no Viber; `cargo check` do crate `vael` no HEAD
contra a engine migrada. O lock não tem dependências git.

**Atualização 2026-11-07**: os pins `bevy_* = "0.20.0-rc.2"` dos 5 forks
passaram a **`"0.20.1"`** (38 linhas). O requisito pré-release já resolvia
para 0.20.x no lockfile, mas dizia uma versão que já não é a que testamos —
com o `bevy` do engine e do editor em `0.20.1` (docs/CRATES.md, ronda de
2026-11-07) o pin acompanha. Nenhuma alteração de código nos forks.

**Atualização 2026-10-18**: o fork `bevy_rapier3d` foi **REMOVIDO** — o
upstream publicou o **0.37.0** (crates.io, 2026-10-10), que é exatamente a
versão oficial bevy-0.20: `bevy ^0.20`, `rapier3d 0.36.1`, `nalgebra 0.35`
(`convert-glam033`) — o port que o fork fazia à mão (soft bodies, `bevy_shape`
→ `bevy::math::bounding`, `.context()`) já lá está. O `bevy_rapier3d` resolve
agora do registry (features `dim3`/`async-collider`/`debug-render-3d`,
`default-features = false` mantidas). Compila e a suíte passa sem alterações
de API no nosso código.

**Atualização 2026-10-09**: o Bevy **0.20.0 final** saiu no crates.io
(2026-10-08); a tabela `[patch.crates-io]` de tags git foi **removida** e o
`bevy = "0.20"` resolve agora do registry.

Histórico: os forks foram criados quando o Bevy 0.20.0-rc.2 (tag GitHub
2026-09-25) ainda não estava no crates.io e os crates do ecossistema estavam
presos ao Bevy 0.19.

## Forks na altura em que foram criados

| Fork | Proveniência | Upstream | Estado no dia do fork |
|------|--------------|----------|----------------------|
| ~~`bevy_rapier3d` 0.36.0~~ **REMOVIDO 2026-10-18** | crates.io 0.36.0 (2026-08-08); repo `dimforge/bevy_rapier` **arquivado** 2026-09-24 — código vive agora em `dimforge/rapier` `bindings/bevy_rapier` | https://github.com/dimforge/rapier | substituído pelo **0.37.0** oficial (bevy ^0.20, rapier3d 0.36.1) do registry |
| ~~`bevy_rerecast` 0.5.0 + `bevy_rerecast_core` 0.5.0~~ **REMOVIDO 2026-11-11** | crates.io 0.5.0 (2026-08-05) | https://github.com/janhohenheim/rerecast | main ainda bevy 0.19; o 0.6.0 saiu a 2026-10-26 |
| ~~`bevy_landmass` 0.13.0~~ **REMOVIDO 2026-11-11** | git `andriyDev/landmass` branch `bevy-0.20`, rev `945b31cf1e7249e7bd24b08ad3f4cd7737916767` (2026-09) | https://github.com/andriyDev/landmass | port bevy-0.20-rc.1; o release 0.13.0 saiu a 2026-10-27 |
| ~~`landmass_rerecast` 0.3.0~~ **REMOVIDO 2026-11-11** | mesmo repo/rev do `bevy_landmass` | idem | ainda bevy ^0.19 no branch (WIP); o 0.4.0 saiu a 2026-10-27 |
| `rerecast` 0.4.0 → **0.5.0** | crates.io 0.4.0, rebase para 0.5.0 (2026-10-26) | https://github.com/janhohenheim/rerecast | bevy-independente. Os 2 fixes de robustez da triangulação (`VIBER_PATCH.md`) continuam fora do upstream |

## Alterações locais do fork rerecast (0.5.0)

* `bevy_reflect` 0.20.0 → **0.20.1** e glam **0.33.2** (a versão do
  `bevy_math` 0.20.1; o `^0.33` upstream resolveria igual);
* `tests/` e dev-dependencies removidas — nunca se constrói os testes do
  fork e eram elas que reancoravam o lock;
* os dois fixes de `src/poly_mesh.rs` (ver `VIBER_PATCH.md`).

Notas históricas dos forks já removidos (mantidas para referência):

* cross-deps entre forks por `path` (landmass_rerecast → bevy_landmass /
  bevy_rerecast; bevy_rerecast → bevy_rerecast_core);
* `bevy_rerecast`: removido o optional `bevy_rerecast_editor_integration`
  (arrastava UI de editor + bevy 0.19 para o Cargo.lock mesmo sem a feature) —
  no registry resolve-se com `default-features = false`;
* dev-dependencies e alvos `[[example]]/[[test]]/[[bench]]` removidos — nunca
  se constrói os testes deles e os dev-deps (egui/inspector…) é que traziam
  bevy 0.19 de volta à resolução;
* `bevy_landmass`: `landmass` (core) volta a vir do crates.io (é
  bevy-independente) — o release 0.13.0 mantém `landmass` 0.9 do registry;
* `bevy_rapier3d`: **rapier3d `=0.35.0-glamx0.2` → `0.36.0`** e nalgebra
  `0.34` (`convert-glam032`) → `0.35` (`convert-glam033`). O rapier 0.35 usa
  glam 0.32 (via `glamx` 0.2) e o bevy_rapier conta com o `Vec3` do rapier ser
  o MESMO tipo do Bevy — com o Bevy 0.20 em glam 0.33 isso dava ~200 erros de
  tipo. O rapier 0.36 (`glamx` 0.3 → glam 0.33) traz soft bodies: um
  `SoftBodySet` vazio em `RapierContextSimulation::soft_bodies` para as
  assinaturas novas de `step`/`remove`/`render`, `RigidBodyType::SoftFrame`
  mapeado para `RigidBody::Dynamic`, `ContactPair::manifolds()` (método),
  `handle_soft_body_tear_event` no-op, e `IntegrationParameters::soft_bodies`
  espelhado com `#[reflect(ignore)]`;
* `bevy_rerecast_core` / `bevy_rapier3d`: `bevy::math::bounding` → crate
  `bevy_shape` (raiz: `bevy_shape::Aabb3d`) — dependência `bevy_shape`
  acrescentada e redirecionada no `[patch.crates-io]`; `.context()` do anyhow
  pelo caminho completo (o prelude do bevy_ecs 0.20 traz `ContextExt`).
