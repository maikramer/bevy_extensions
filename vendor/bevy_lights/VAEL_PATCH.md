# bevy_lights 0.5.0 — patch do Vael

Cópia do crate publicado, ligada por `[patch.crates-io]` no `Cargo.toml` do Vael.

- Os shaders da chama, do leito de brasas, das faúlhas e do fumo leem o tempo
  de `globals.time` (uniform da vista do Bevy) em vez de `material.params.x`.
  O crate escrevia o relógio nos materiais partilhados **em cada frame**, e um
  material modificado faz o Bevy (`mark_meshes_as_changed_if_their_materials_changed`)
  re-extrair e re-especializar todas as malhas que o usam: ~240 peças de fogo
  por frame na vila (trace de 2026-11-25). Agora o material só é tocado quando
  o `FlameLook` muda.
- Diferença de comportamento: `globals.time` segue o `Time` virtual do Bevy,
  não o `Time<Real>`; com o jogo em pausa as chamas param.

Des-vendor quando o upstream fizer o mesmo (ou ao subir de versão: reaplicar).
