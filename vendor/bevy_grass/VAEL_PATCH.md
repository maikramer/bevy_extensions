# VAEL_PATCH.md — fork do `bevy_grass`

Proveniência: upstream [`GEMI/bevy-grass`](https://github.com/GEMI/bevy-grass),
tag **`v0.20.6`** (rev `6e93deb85e623bcbd2b0212ba11e22c893f4446b`,
2026-10-24), clonada a 2026-11-24. MIT (Gediminas Mikelenas; ver `LICENSE`).
É a mesma revisão do pacote do crates.io que o `bevy_ext_grass` pinava:
`src/`, `assets/`, `examples/`, `Cargo.toml`, `README` e `CHANGELOG` foram
comparados byte a byte com `bevy_grass-0.20.6` da cache do cargo.

Ligado por **path-dep** do `crates/bevy_ext_grass`
(`{ version = "=0.20.6", path = "../../vendor/bevy_grass" }`), não por
`[patch.crates-io]`. O fork tem workspace próprio (como os outros em
`vendor/`) e está na `exclude` da raiz.

## Porque é um fork

O upstream é ativo e já cobre bastante variedade (36 presets, espécies
misturadas por campo, cabeças de flor/espiga, tufos, manchas). Mas declara
como **non-goals** (`docs/roadmap.md`) o que o Vael quer a seguir: misturar
estilos por campo (splatmaps), cartões de impostor para a distância e
"outra vegetação". O fork é onde vivem as melhorias de **performance,
densidade e variedade** (trigo, flores, outros capins, comprimento) sem
depender de o upstream as aceitar.

## Porque por path e não `[patch.crates-io]`

A extensão `bevy_ext_grass_jackdaw` compila num shim com `[workspace]`
próprio (`extensions/bevy_ext_grass_jackdaw/.jackdaw/shim`, gerado pelo
`jd`), onde um `[patch.crates-io]` da raiz **não se aplica**: o editor
ligaria o `bevy_grass` do registry contra o fork do jogo. Com o path, os
dois resolvem `vendor/bevy_grass` (confirmado com `cargo tree -i bevy_grass`
dentro do shim).

## Sincronização com o upstream

O código-fonte e os testes de propriedades foram reconciliados até
[`b0215ad9`](https://github.com/GEMI/bevy-grass/commit/b0215ad9f808481839150e156a59c00fbac3480e).
A dependência de teste `proptest` está restrita aos alvos nativos.

## O que ficou de fora da tag

| Caminho | Porque |
|---------|--------|
| `.claude/`, `.pi/` | config de agentes do upstream (não é nossa) |
| `docs/images/` | ~9 MB de imagens do README (o README aponta para o GitHub) |
| `tests/golden/` | 17 MB de PNGs por renderer (`nvidia-t1200…`, `llvmpipe…`, `warp`); o harness continua em `examples/golden.rs` e `--bless` gera os desta máquina |

Tudo o resto veio da tag intacto — `assets/` (os `.grass.ron`), `examples/`
(20, incluindo `bench.rs`, `gallery.rs`, `variation.rs`), `docs/` (menos as
imagens), `tools/`, `web/`, `.github/` (workflows do upstream, só de
referência) e os `Cargo.lock`/`rust-toolchain.toml` do upstream. As alterações
em `src/`, `docs/` e nos presets novos estão listadas abaixo.

## Alterações locais

1. **`Cargo.toml`**: só o comentário de cabeçalho a apontar para este
   ficheiro. O nome (`bevy_grass`) e a versão (`0.20.6`) **mantêm-se**: os
   `TypePath` registados (`bevy_grass::…`) são o que o editor, os saves e o
   BRP vêem.

2. **Comprimento** (2026-11-24) — a altura varia como num campo:
   - `GrassBlade::height_bias` (−1…1): como a altura é tirada entre
     `height.x` e `height.y`. 0 espalha por igual (o upstream); para 1 a
     maioria fica curta com alguns talos altos; para −1 a maioria fica alta.
   - `GrassVariation::height_patches` (0…1) e `height_patch_size` (m):
     manchas de relva alta e baixa. Numa mancha fértil cada talo cresce para
     o alto da sua gama, numa pobre para o curto.
   - Onde: `generate.wesl` (`swath_noise`, `lush_of`, `blade_height_fraction`
     no `evaluate`), `fields.rs`/`gpu_layout.rs` (slots que estavam livres:
     `look.z`, `look.w`, `variation.w` — o `Field` não cresceu),
     `style_file.rs` (`.grass.ron`), `mirror.rs` (gémeos CPU).
   - Custo zero sem os usar: com os três a 0 o `h` é o mesmo bit a bit. Com
     manchas ligadas é um ramo uniforme e 4 hashes por talo no passe de
     geração.
   - Testes: `mirror::tests::{swath_noise_is_a_smooth_slope_from_0_to_1,
     a_bias_leans_the_heights_and_a_patch_takes_them_all}`,
     `fields::tests::a_height_bias_and_the_height_patches_reach_every_entry`,
     `style_file::tests::the_format_holds_every_setting_of_the_style` e o GPU
     `gpu_height_bias_and_patches_match_the_cpu_mirror` (oráculo CPU contra a
     GPU, lâmina a lâmina: 99,998%). Docs em `docs/styles.md`.
   - Os presets do upstream ficam iguais (campos a 0); feature nova mostra-se
     em presets novos, não mudando os dele.
   - Chega ao jogo pela feature `fork` do `bevy_ext_grass`.

3. **Cabeças: flores redondas com miolo e espigas** (2026-11-24):
   - `GrassBlade::head_shape`: 0 é a espiga do upstream (um triângulo largo
     à base); acima de 0 é um disco de sete lados, virado para a câmara a
     partir de qualquer ângulo (margarida, papoula). Não há valores
     intermédios de propósito: uma lâmina a meio caminho de um triângulo para
     um disco é um prato inclinado.
   - `GrassBlade::heart_color` e `GrassBlade::heart` (0…1): o miolo —
     quanto do raio do disco é da cor do miolo.
   - `GrassBlade::head_bulge` (0…1): a espiga incha num fuso direito ao
     longo do caule, mais largo ao meio e em bico nas duas pontas (espiga de
     trigo, rabo-de-raposa), e ocupa a `head_length` toda. Não faz nada numa
     cabeça redonda.
   - Nos dois, o caule acaba no pé da cabeça: a última fila do caule fica em
     cima dele. Precisam de `head_length > 0` e de 5 filas ou mais na lâmina
     (o LOD0 tem 7 por omissão); os LOD seguintes desenham a espiga do
     upstream, como antes.
   - Onde: `blade.wesl` (`crown_vertex`, `spine_at`, `spine_direction`;
     os sete vértices são as 3 últimas filas + a ponta, reordenados à volta
     do disco), `look.wesl` (`crown_head`, `crown_heart`, `crown_color`;
     o miolo e o rim pintam-se no fragmento por UV, com `fwidth` a suavizar
     uma margem de um pixel), `grass.wesl` e `grass_prepass.wesl` (2 varyings
     `flat` em `@location(5)`/`(6)`, só com a flag), `common.wesl`/
     `gpu_layout.rs` (`Field::crown`, um `vec4` novo — o `Field` cresceu de
     272 para 288 B —; o raio do miolo vai em `access.y` e a barriga da
     espiga em `access.z`, em milésimos),
     `fields.rs` (`LookFeatures::HEAD` → `GRASS_HEAD`; entra em `geometry()`,
     porque mexe nos vértices e as sombras precisam dele), `style_file.rs`.
   - Custo zero sem usar: o termo só compila quando um estilo pede
     `head_shape > 0` ou `head_bulge > 0`.
   - Testes: `fields::tests::{every_look_term_has_a_definition_a_shader_and_a_setting_that_asks_for_it
     (linha `HEAD` em `TERM_ENABLERS`), a_round_head_and_its_heart_reach_the_entries}`,
     `style_file::tests::the_format_holds_every_setting_of_the_style` e o GPU
     `gpu_a_style_using_every_look_term_compiles_and_draws` (compila todos os
     passes com todos os termos, cabeças incluídas). Docs em `docs/styles.md`.
   - **Sem gémeo CPU**: as cabeças desenham-se no vertex shader; a geração
     (posição, densidade, LOD) não muda, por isso os testes de geração
     continuam a passar sem alteração.

4. **Presets do fork** (2026-11-24) — grupo `GrassStyle::VAEL`, em
   `src/presets/vael.rs`; os do upstream ficam como estão:
   - plantas (`GrassBlade::…`): `RYEGRASS`, `FESCUE`, `BENT_GRASS`,
     `MEADOW_FOXTAIL` (capins), `MEADOW_CLOVER` (folha larga botânica),
     `MEADOW_SAGE` (espiga floral em verticilos), `ROUND_DAISY`,
     `ROUND_BUTTERCUP`, `ROUND_POPPY`, `ROUND_CORNFLOWER` (flores esculpidas
     em 3D com pétalas e miolo) e `WHEAT_EAR` (espiga de trigo com grão/palha);
   - estilos: `FLOWERING_MEADOW`, `WHEAT_FIELD`, `PASTURE`, com os
     `.grass.ron` em `assets/grass_styles/` (gerados com
     `BLESS_STYLES=1 cargo test`; os 36 ficheiros do upstream foram repostos
     como estavam — carregam na mesma, os campos em falta vêm por omissão).

5. **Flores esculpidas 3D, espigas em andares, silhueta foliar e luz de prado** (2026-11-28):
   - `GrassBlade::petals` (`0..15`), `head_cup` (`0..1`), `head_tiers` (`0..4`)
     e `leaf_taper` (`0..1`), empacotados nos 32 bits livres de `FieldGpu::access.w`
     (sem aumentar o tamanho de `Field`, continua 288 B).
   - **Flores 3D sem `discard` (Early-Z intacto)**: no LOD0 (`rows >= 6`),
     tira monótona de 9 vértices recorta silhueta geométrica de 5 pétalas ou
     4 pétalas (papoula) com taça 3D (`head_cup`), normais côncavas e orientação
     botânica voltada ao céu + acompanhamento suave do caule (acabando com o
     efeito "moeda colada à câmara"). No LOD1 (`rows >= 3`), um losango de 4
     vértices preserva pétalas e miolo sem salto no `lod1_start`; no LOD2, a
     ponta mantém a mancha cromática da flor até ao horizonte.
   - **Sombreado de guache/têmpera nas flores (`look.wesl`)**: corrige a orla
     verde nos cantos do disco, acrescenta variação cromática por flor, vincos
     radiais entre pétalas, anel de garganta, miolo texturizado em cúpula e
     acabamento mate aveludado (sem reflexo plástico).
   - **Espigas florais em andares (`head_tiers`)** (alfazema, sálvia, dedaleira)
     e **espigas de grão texturizadas (`head_bulge`)** (trigo, taboa, rabo-de-raposa)
     com escamas diagonais de palha e ponta iluminada.
   - **Silhueta botânica foliar (`leaf_taper`)**: pecíolo estreito na raiz,
     barriga larga ao meio e ponta fina para trevos, fetos e sub-bosque.
   - **Luz e cor do prado**: manchas de cor em 2 oitavas + deslocamento subtil
     quente/frio por moita (`look.wesl`) e dispersão subsuperficial frontal
     sensível à sombra (`grass.wesl` + `bevy_bridge::sun_direction`), iluminando
     pontas de relva e pétalas contra o sol baixo sem acender zonas à sombra.
   - **Tabela de campos alargada (`MAX_ENTRIES = 1024`)**: reaproveita os 2 bits
     não lidos de `lod` em `words.z` (`common.wesl` / `mirror.rs`; o LOD já vem
     do bucket/`vertex_index`), elevando o teto de 256 para 1024 entradas para
     que mundos grandes com dezenas de `GrassPlot` e biomas multi-espécie nunca
     descartem campos.

Nenhuma outra alteração: o resto é o upstream intacto. As melhorias
acrescentam-se aqui à medida que entram, cada uma com o teste que a cobre.

## O que ainda não está feito

- **Densidade e performance**: a curva de rarefacção (`mid_range_start`,
  `mid_range_density`, `lod*_density`) e o custo por pixel continuam medíveis
  no `examples/bench.rs`.
- **Impostor de longa distância**: além do raio do `bevy_grass`, integrar o
  `FarGrass` ao material do terreno continua como passo futuro.

## Como trabalhar no fork

O fork compila dentro do jogo, por isso não o deixes num estado intermédio
enquanto outra sessão pode estar a construir: desenvolve num clone à parte
(`git clone --depth 1 --branch v0.20.6 …`), passa a suíte lá e só depois
copia os ficheiros para aqui. O `CARGO_TARGET_DIR` pode apontar para o
`target/` daqui para não compilar o Bevy duas vezes.

Depois de cada mudança, dentro desta pasta:

```bash
cargo fmt --check && cargo clippy --all-targets --features avian -- -D warnings
cargo test --features avian                       # lib + doctests
cargo test --features avian -- --ignored gpu      # sem janela; apanha erros de WGSL
cargo test --features avian --example bench
cargo run --features avian --example golden       # O GATE DOS PREPASSES
```

**O golden não é opcional.** Os testes GPU usam uma app sem prepass, por isso
**não compilam o shader do prepass**; o golden desenha cada preset e os oito
caminhos de render (prepass de profundidade, normal, motion vectors, TAA,
diferido, HDR, ortográfico) e falha com qualquer `ERROR` no log. Sem o
`tests/golden/` desta máquina ele acaba com exit 1 e ~47 "no golden at …" —
esperado; o que tem de ser **0** é `failed to process shader error`. Deixa as
imagens em `target/golden/` (384×256). Foi o golden, e não os testes, que
apanhou o `@if` duplo no `grass_prepass.wesl`.

e na raiz do `bevy_extensions` / no Vael: `cargo test -p bevy_ext_grass`,
`cargo publish --dry-run --locked --allow-dirty --no-default-features
--features avian -p bevy_ext_grass` e `cargo check -p vael --all-targets`.
Erros de shader **não aparecem no `cargo check`**: só a GPU os apanha (a
primeira versão do `swath_noise` usou uma palavra reservada e uma closure, a
das cabeças atribuiu a um swizzle e empilhou dois `@if` num `import`; nos
três casos a suíte CPU ficou verde).

WGSL, o que já mordeu aqui: não tem closures; `smooth` é reservado; não se
atribui a um swizzle (`v.zw = …`); só um `@if` por nó. Funções que outros
ficheiros importam por `@if` condicionais: defini-las sem `@if`.

**Ver antes de acreditar.** Os testes provam que compila e desenha, não como
se vê. Um primeiro plano (cópia do golden a 1280×720 com a câmara a ~1,6 m)
mostrou o funil debaixo de cada flor — o caule acabava uma secção abaixo do
pé da cabeça — e a "espiga" em prato; nenhum dos dois aparecia nos testes.

**A GPU é do jogo primeiro.** Os testes GPU abrem um device cada e, em
paralelo, não cabem ao lado de uma instância do `vael` (6 GB): falham com
`RequestDeviceError { OutOfMemory }` logo no arranque, antes de qualquer
shader. Antes de os correr: `pgrep -x vael` tem de falhar. Nunca matar o
jogo por causa disto — pôr os testes em espera.

## Publicar o `bevy_ext_grass`

O `bevy_ext_grass` só usa API do fork atrás da sua feature `fork` (ligada por
omissão no jogo e na extensão do Jackdaw). O CI e o `tools/publish.sh`
verificam o pacote **sem** ela — `cargo publish --dry-run --locked
--no-default-features --features avian` —, porque o `.crate` tira o `path` e
compila contra o **registry** (`bevy_grass` 0.20.6), que não tem essa API.
Enquanto cada campo novo do fork ficar atrás da feature, publicar continua a
funcionar; um uso fora dela parte o gate (com razão).

Regra para a feature: o jogo e a extensão têm de a ter **ligada os dois**.
Sem ela numa das partes, os `GrassStyleSpec`/`GrassPlantSpec` têm campos
diferentes e o editor descarta os que não conhece sem avisar.

## Estado da suíte (2026-11-24, RTX 4050 Laptop, toolchain 1.98.1 do fork)

Correr dentro desta pasta (usa o `target/` daqui, ignorado pelo git).

| Comando | Resultado |
|---------|-----------|
| `cargo test --features avian` | 252 passed, 27 ignored (são os GPU) + 39 doctests |
| `cargo test --features avian -- --ignored gpu` | 27 passed (headless, sem janela) |
| `cargo test --features avian --example bench` | 3 passed |
| `cargo run --features avian --example golden` | 0 erros de shader nos 47 caminhos (falha por falta de referências desta GPU) |
| `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo doc --no-deps --all-features` | limpos |

O `--features avian` é a configuração com que o jogo o usa; cobre também os
testes sem features. Os `ERROR bevy_log: Could not set global logger` que
saem nos testes GPU são do harness do upstream (várias apps headless no
mesmo processo), não falhas.

## Como atualizar do upstream

```bash
git clone --depth 1 --branch vX.Y.Z https://github.com/GEMI/bevy-grass /tmp/bg
diff -ru /tmp/bg/src vendor/bevy_grass/src     # o que o upstream mudou
```

O `CHANGELOG.md` diz o que parte em cada versão (o glue de render muda entre
released). Depois de aplicar: subir o pin em `crates/bevy_ext_grass/Cargo.toml`
(se a versão mudar), correr a suíte acima e `cargo test -p bevy_ext_grass` na
raiz.
