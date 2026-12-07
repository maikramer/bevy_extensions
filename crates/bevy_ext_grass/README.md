# bevy_ext_grass

Relva GPU para Bevy 0.20 sobre o fork de
[`bevy_grass`](https://github.com/GEMI/bevy-grass) em `vendor/bevy_grass`
(tag v0.20.6 + melhorias locais de performance/densidade/variedade; ver o
`VAEL_PATCH.md` dessa pasta):
o jogo injeta o terreno e o layout, o crate faz o bake das máscaras, os
estilos por bioma, o vento e o trampling avian3d.

## O que faz

- **Bake genérico**: `GrassTerrain` (altura, regras de sítio, bioma) e
  `GrassFieldLayout` (retângulos dos campos) são implementados pelo jogo; o
  crate coze uma grelha estática a 4 m (água/estrada/pad/falésia/exclusão) e
  heightmaps + máscaras `R32Float`/`Rg8Unorm` a 2 m no
  `AsyncComputeTaskPool`. Trocar o `GrassProvider` ou a `revision()` do
  terreno refaz o bake (com debounce para edições vivas).
- **Estilos autorados**: `GrassSettingsSpec` e `GrassStyleSpec` são
  componentes `Reflect` (`type_path = "bevy_ext_grass"`) prontos para o
  Jackdaw (`extensions/bevy_ext_grass_jackdaw`) e para `world/settings/*.bsn`.
  A paleta autora tudo o que o renderer tem de variedade: rigidez, torção,
  dobragem, manchas de cor, pontas secas, talos mortos, tufos, chão à mostra
  e, com a feature `fork`, o enviesamento da altura e as manchas de relva
  alta e baixa. Os campos que uma paleta não tem vêm por omissão com os
  valores de sempre, por isso uma antiga desenha igual.
- **Bevy**: plugin, `GrassSystems`, sombras do sol, `NoGrass` automático em
  câmaras de render-para-textura, `GrassTint` para o ciclo dia/noite e
  `bevy_grass::GrassWind` re-exportado para o vento do jogo.
- **avian3d** (feature `avian`, default): `GrassTrampler` + `Collider` viram
  um `GrassInteractorFromCollider`; `GrassTramplerDisc` cobre quem não tem
  collider.

## Ligação num jogo

```rust
use bevy_ext_grass::*;

struct MyTerrain; // implementa GrassTerrain (height/site/revision)

app.add_plugins(GrassSettingsSpecPlugin)
    .add_plugins(GrassPlugin::default())
    .insert_resource(GrassProvider(std::sync::Arc::new(MyTerrain)));

// opcional: pontos que dobram a relva
commands.spawn((GrassTrampler, avian3d::prelude::Collider::capsule(0.3, 1.3)));
```

Sem `GrassProvider` não há campos (cenas de interior ficam sem relva sem
código extra). Sem `GrassSettingsSpec`/`GrassStyleSpec` na cena, usa o estilo
default do crate e o tier `Medium`.

## Features

| Feature | O que liga |
|---|---|
| `avian` (default) | trampling por collider avian3d |
| `fork` (default) | campos que só o fork de `bevy_grass` tem (`vendor/bevy_grass`): `height_bias`, `height_patches`, `height_patch_size` (comprimento) e, nas plantas, `head_shape`, `heart_color`, `heart` (cabeças redondas com miolo) e `head_bulge` (espiga em fuso). **O jogo e a extensão do Jackdaw têm de a ter ligada os dois**, senão os specs têm campos diferentes e o editor descarta-os em silêncio. O pacote publicado verifica-se sem ela (o registry não tem a API): `cargo publish --dry-run --no-default-features --features avian` |
| `debug`/`GRASS_DEBUG=1` | logs do bake e PGMs das máscaras em `/tmp` |

## Testes

```bash
cargo test -p bevy_ext_grass
```

Cobrem a matemática dos campos, o bake com um terreno sintético (incluindo
regras bloqueadas e bioma errado), o mapeamento dos specs e os settings.
