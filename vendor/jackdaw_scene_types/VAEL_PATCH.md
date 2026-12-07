# jackdaw_scene_types 0.20.2 — patch do Vael

Cópia do crate publicado, ligada por `[patch.crates-io]` no `Cargo.toml` do Vael.

- `y_sort::y_sort` sai logo quando não há nenhum `YSort` no mundo. Antes subia
  aos antepassados de cada `GlobalTransform` mudado em cada frame: ~0,8 ms/frame
  na vila (trace de 2026-11-25).

Des-vendor quando o upstream fizer o mesmo (ou ao subir de versão: reaplicar).
