# bevy_ext_verlet

Cordas e panos de Verlet para Bevy 0.20. Port do solver de corda do
[Verlet Rope 4](https://github.com/Tshmofen/verlet-rope-4) e da grelha de
pano do [Godot-Silkload](https://github.com/gaoran0623/Godot-Silkload), os
dois MIT (licenças em `THIRD_PARTY_NOTICES.md`).

```rust
use bevy::prelude::*;
use bevy_ext_verlet::*;

fn setup(mut commands: Commands) {
    // Corda entre dois pontos (local à entidade), 6 % de folga.
    commands.spawn((
        Transform::from_xyz(0.0, 2.0, 0.0),
        VerletRope { end: Vec3::new(4.0, 0.0, 0.0), slack: 1.06, ..default() },
    ));
    // Estandarte preso pela aresta de cima.
    commands.spawn((
        Transform::from_xyz(3.0, 3.0, 0.0),
        VerletCloth { size: Vec2::new(1.0, 1.6), pin: ClothPin::Top, ..default() },
    ));
}
```

- `VerletRope`: pontas em espaço local (ou `start_follow`/`end_follow` para
  seguir outra entidade), `free_end` para uma ponta solta, malha em tubo.
- `VerletCloth`: grelha no plano XY local, presa em cima, nos cantos de cima,
  de lado ou nos quatro cantos; vento por triângulo (pressão + atrito de
  pele) e material de dupla face com transmissão difusa.
- `VerletCollider`: esfera em qualquer entidade.
- Recursos: `VerletWind`, `VerletGround` (plano de recurso) e
  `VerletSettings` (distância de sono, sub-passo fixo, corte de deltas
  longos). Com a feature `terrain` (por omissão), o chão é o `TerrainRuntime`.

Os componentes são `Reflect` (`bevy_ext_verlet::VerletRope`, …) e autoram-se
num `.bsn`. A simulação corre em `PostUpdate`, depois da propagação; a malha
é filha do dono.
