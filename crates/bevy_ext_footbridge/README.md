# bevy_ext_footbridge

Pontes procedurais para Bevy 0.20, **sobre as peças do `bevy_ext_fence`**: uma
linha autorada no `.bsn` vira o tabuleiro — de cordas, de vigas com
guarda-corpo e pilares, ou o cais de estacas — com o look de *Ofício Talhado*
das cercas.

Chama-se *footbridge* para não se confundir com a bridge de debug
(`bevy_ext_bridge_protocol`/`_runtime`). Tudo o que se autora chama-se bridge.

## Uso

```rust
use bevy_ext_footbridge::{BridgePlugin, FenceGroundProvider};

app.add_plugins(BridgePlugin);
// O chão é o das cercas: sem ele as pontas ficam à cota autorada.
ground.0 = Some(std::sync::Arc::new(MyGround));
```

Uma ponte é um `<Entity>` com `bevy_ext_scene::BridgeSpec`:

```ron
<Entity name="ponte-das-cordas" translation="-34 0 -6"
        bridge-style="rope_plank" bridge-points="0 2 0; 14 2 0"
        bridge-follow="points" />
```

`bridge-style` referencia um [`BridgeStyle`] (em `world/settings/bridges.bsn`);
os restantes `bridge-*` são sobreposições da ponte: `bridge-kind`, `bridge-width`,
`bridge-rise`, `bridge-end-lift`, `bridge-spacing`, `bridge-material`,
`bridge-seed`, `bridge-collider`, `bridge-follow`.

## Famílias

| Tipo | Tabuleiro | O que mais nasce |
|---|---|---|
| `rope` | tábuas soltas que pendem, sobre duas varas | moirões por fora, duas cordas por lado em catenária com voltas de amarração; nas pontas, moirão de amarração recuado e escora para o chão |
| `plank` | tábuas sobre vigas, com travessões de bordo | guarda-corpo de travessas e pilares de estacas; sem moirões (`post_spacing = 0`), o cais |

## Camadas

| Módulo | O que faz |
|---|---|
| `layout` | A linha vira a curva do tabuleiro e as peças (`Beam`/`Tube` do `bevy_ext_fence`). Puro e determinístico. |
| `bevy_ext_fence::mesh` | As peças viram malhas — o mesmo gerador das cercas (`build_with`). |
| `bevy_ext_fence::material` | O mesmo cache de materiais por conjunto de texturas do pool. |
| `plugin` | ECS: nasce em `Added<BridgeSpec>`, refaz em `Changed`, em lotes; colisor Avian de caixas que seguem a curva (feature `physics`). |

## Testes

```bash
cargo test -p bevy_ext_footbridge
```
