# `bevy_ext_building`

Sistema de edifícios vivos para Bevy 0.20 (com física opcional via `avian3d`):

- **Trepadeiras 3D procedurais** (`vines`): crescem ao longo dos dias de jogo,
  contornam cantos e aberturas (portas/janelas), sobem ao telhado e mudam de
  tom com a estação do ano (`Ivy`, `MossVine`, `Wisteria`, `Thorn`, `Withered`).
- **Degradação para ruínas** (`lifecycle`, `ruin_mesh`): estágios contínuos
  `Intact → Weathered → Dilapidated → Ruined → Collapsed`, rasgão de telhado
  com caibros partidos e telhas soltas, alvenaria esboroada e montes de entulho.
- **Peças destacáveis com física Avian** (`plugin`, `anatomy`): destaca peças
  reais filhas (portadas, portas) ou gera destroços talhados (`Brick`,
  `RoofTile`, `TimberBeam`, `WindowShutter`, `Door`, `RubbleChunk`).
- **Neve e preparação para incêndio**: `BuildingRoofBreachedEvent` para
  invalidar `SnowShelter`/tampas de neve, `FireState` com ignição, propagação
  pelo vento entre edifícios vizinhos, extinção pela chuva, fuligem e
  `BuildingFireAnchor` para sistemas de luz/partículas do host.
- **Predefinições reflectidas** (`specs`): `BuildingSettings` + 8
  `BuildingProfile` editáveis no Jackdaw (`world/settings/buildings.bsn`).

```bash
cargo test -p bevy_ext_building --lib
```
