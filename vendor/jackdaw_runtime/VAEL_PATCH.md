# jackdaw_runtime 0.20.2 — patch do Vael

Cópia do crate publicado, ligada por `[patch.crates-io]` no `Cargo.toml` do Vael.

- `pixel_canvas::snap_cameras` sai logo quando não há nenhuma câmara com
  `PixelCanvas`. Antes subia aos antepassados de cada `GlobalTransform`
  mudado em cada frame: ~0,9 ms/frame na vila (trace de 2026-11-25, dezenas
  de esqueletos animados).

Des-vendor quando o upstream fizer o mesmo (ou ao subir de versão: reaplicar).
- `promote_material_texture_formats` olha só para as texturas dos materiais
  que mudaram (e para imagens recarregadas que algum material usa). Antes, um
  único `StandardMaterial` modificado por frame (o emissivo de uma lanterna)
  fazia varrer as texturas de todos os ~580 materiais: ~0,6 ms/frame.
