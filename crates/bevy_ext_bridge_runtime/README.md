# bevy_ext_bridge_runtime

Plugin Bevy que entra no jogo e publica o namespace `vael-tools/*` no
`bevy_remote` já usado pela bridge:

- `ping`, `frame_stats` (p95/p99/FPS), `hitches`, `memory` (RSS/HWM/threads),
  `tree`, `perf`, `input.key`, `pause`, `play` e `step`
- reusa o `RemotePlugin`/`RemoteHttpPlugin` existentes; se não existirem,
  cria o servidor na porta configurada.

```rust
app.add_plugins(bevy_ext_bridge_runtime::BridgeToolsPlugin::default());
```

O core não depende do monólito (`bevy_ext_viber_engine`); os adapters de
Lua/cena/eventos entram por features numa fase seguinte.

## Medir um intervalo

`vael-tools/frame_stats` usa `Time<Real>` no fim de cada atualização. Uma
pausa ou mudança de velocidade da simulação mantém o relógio de medição.
O tempo entre atualizações inclui esperas. A duração da GPU exige instrumentação
própria.

- `stream_id` identifica o recurso de medição. Muda se o jogo ou o recurso reiniciar.
- `frame_seq` conta amostras positivas e finitas desde a criação desse recurso.
- `history` está em ms, do frame mais antigo ao mais recente, até 240 entradas.
  A última corresponde a `frame_seq`. Um histórico vazio tem sequência zero.
- `hitch_ms` é o limiar inclusivo de uma travada. A lista `hitches` guarda
  as últimas 32 e pode incluir eventos anteriores à janela.

Para medir entre duas leituras do mesmo recurso, use os últimos
`atual.frame_seq - anterior.frame_seq` valores de `atual.history`. Uma diferença
maior que a lista indica perda de frames. O cliente do Vael faz esta verificação
em `vael-tools debug report captura.jsonl --interval`.

### Exercitar a bridge sem GPU

Na raiz de bevy_extensions, lance uma aplicação Bevy mínima por 30 segundos.
Escolha uma porta livre. A aplicação oferece os métodos genéricos do plugin.
As APIs de cena, logs e Lua pertencem ao jogo.

```sh
cargo run --release -p bevy_ext_bridge_runtime --example headless -- 15716 30
```

Em outro terminal com o CLI instalado, depois de o servidor arrancar, execute

```sh
vael-tools debug --port 15716 prof --samples 24 --hz 4 -o captura.jsonl
vael-tools debug report captura.jsonl --interval
```
