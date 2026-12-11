# Rediseño de traits: Raster / Source / Kernel / Criterion / Pipeline / Canvas

Objetivo: que cada trait responda a **una sola pregunta** y ninguno tenga métodos
que existan solo para dar servicio a otro. Hoy se pisan: `Walk::ANTIALIASED`,
`Walk::{accumulate,sum,sum_by,apply_decay}`, `Pipeline::{take_weights_changed,
hidden_weights_mut,width}`, los accesores `color_map(_mut)`, etc.

Reglas que el usuario exige (no negociables):
- Nada de constantes de tipo tipo `ANTIALIASED` que ramifiquen implementaciones.
- Nada de `if coverage == FULL` por píxel, y **nunca** usar `Frac::MAX` (U0F32)
  como si fuera 1.0.
- Sin enums públicos de pegamento (se rechazó un `enum Pixels`).
- Sin funciones en traits cuyo único propósito sea servir a otro una implementación de otro trait.
- Rendimiento: igual al original (ver «Benchmarks»).

## Estado del repo al empezar

- HEAD = `0b89f30` (bench con filas `nt`, sin tabla). Rama `main`.
- Árbol de trabajo con un refactor intermedio **sin commitear** que se puede
  reaprovechar parcialmente:
  - `string_art_geometry/src/raster.rs` borrado → movido a
    `string_art_core/src/raster.rs` (mantener la ubicación en core).
  - `string_art_core/src/coverage.rs` (tipo `Coverage` con "hueco") → **borrar**.
  - `Walk::for_each`, `Decay::apply`, criterios plegando sobre `for_each` → se
    reemplazan por este diseño.
  - Tests (`string_art/tests/{walk,criterion}.rs`), bench y CHANGELOG adaptados
    al refactor intermedio → readaptar.
- `string_art/examples/multicolor_image_debug.rs` es del usuario, sin trackear:
  no tocar ni borrar.
- No hacer commits salvo que el usuario lo pida.

## Diseño

### Píxeles

```rust
// string_art_core
pub struct Candidate<'a> { pub key: usize, pub segment: &'a Segment<f32>, pub width: f32 }

/// Lo que un criterio hace con cada píxel. Lo implementa el criterio; lo llama el raster.
pub trait Kernel {
    /// Píxel que el hilo cubre entero.
    fn full(&mut self, index: usize);
    /// Píxel cubierto en parte; `coverage` en (0, 1) (rango natural de U0F32).
    fn partial(&mut self, index: usize, coverage: Frac);
}

/// Geometría: Line (Bresenham) o Strip (anti-aliasing, grosor arbitrario).
pub trait Raster: Copy {
    type Hit: Copy;     // Line: u32 índice. Strip: StripHit {index: u32, dist: u8} packed
    type Shape: Copy;   // constantes por candidato. Line: (). Strip: {a, b, max} i64 (privado)
    fn shape(&self, c: &Candidate) -> Self::Shape;
    fn hits(&self, rect: &Rect<usize>, segment: &Segment<f32>, push: impl FnMut(Self::Hit));
    fn max_hits(&self, segment: &Segment<f32>) -> u32;
    /// Line: k.full(hit). Strip: cobertura entera `clamp(a - b*dist, 0, max)`
    /// en unidades 2^-32: >= 2^32 → full; 0 → nada; resto → partial(bits as u32).
    fn feed(shape: &Self::Shape, hit: Self::Hit, k: &mut impl Kernel);
}

/// Almacenamiento: calcular al vuelo o leer de caché. Solo entrega hits.
pub trait Source<R: Raster> {
    fn each(&self, raster: &R, key: usize, segment: &Segment<f32>, f: impl FnMut(R::Hit));
}
pub struct Hot { rect: Rect<usize> }                        // raster.hits(rect, ..)
pub struct Cache<H> { offsets: Vec<u32>, lengths: Vec<u32>, hits: Vec<H> }  // slice por key

/// Composición (struct, no trait).
pub struct Walk<R, S> { raster: R, source: S }
impl<R: Raster, S: Source<R>> Walk<R, S> {
    #[inline(always)]
    pub fn run(&self, c: &Candidate, k: &mut impl Kernel) {
        let shape = self.raster.shape(c);
        self.source.each(&self.raster, c.key, c.segment, |h| R::feed(&shape, h, k));
    }
}
// Constructores: Walk::hot(raster, rect), Walk::cached(raster, &board, rect, max_bytes)?,
// Walk::estimate(raster, &board) -> usize, Walk::bytes(), CacheTooLarge {needed, limit}.
```

`Hot`/`Cache`/`Walk` sustituyen a las crates `string_art_clip` y
`string_art_cached` (la lógica de presupuesto/`try_reserve_exact` de
`string_art_cached/src/lib.rs` se conserva tal cual dentro de `Walk::cached`).
Pueden vivir en core o en una crate `string_art_walk`; decidir según dependencias
(`Cache` necesita `Board`, que está en core → core vale). Quitar las crates
clip/cached del workspace y del facade `string_art` (features `clip`/`cached`
pasan a no existir o a ser alias vacíos; elegir lo más simple y anotarlo en CHANGELOG).

### Criterio

```rust
pub trait Criterion {
    type State;
    type Score: Copy + Ord + Default;
    fn init(&self, weights: &[Frac], decay: Decay) -> Self::State;
    fn score<R: Raster, S: Source<R>>(&self, w: &Walk<R, S>, c: &Candidate,
                                      weights: &[Frac], state: &Self::State) -> Self::Score;
    fn draw<R: Raster, S: Source<R>>(&self, w: &Walk<R, S>, c: &Candidate,
                                     weights: &mut [Frac], state: &mut Self::State, decay: Decay);
}
```

Kernels (cada criterio define structs privados que implementan `Kernel`):

| kernel | `full(i)` | `partial(i, c)` |
|---|---|---|
| Mean score | `t += w[i]`, `n += 1` (entero) | `t += w[i]*c`, `m += c` |
| decay (draw común) | `w[i] = decay.compute(w[i])` | `w[i] = decay.covered(w[i], c)` |
| SquaredError score | `t += T[i]`, `n += 1` | `t += reduction_covered(decay, w[i], c)`, `n += 1` |
| SquaredError draw | decay full + `T[i] = reduction(decay, w[i])` | decay covered + `T[i] = reduction(..)` |

- Mean: resultado = `t / (n + m)` (n entero → `Scalar::from_num(n)`, m en
  Scalar), 0 si vacío. Con Line debe dar **bit a bit** lo de antes (`Σw / n`).
- `Decay::covered(w, c)`: semántica original de `compute_covered` (HEAD):
  `Flat(a)`: `w.saturating_sub(a*c)`; `Percentage(r)`: `w.saturating_sub(w*((MAX-r)*c))`.
  Mantener esa semántica para no cambiar resultados de Strip.
- `reduction(decay, w) = w² − compute(w)²`; `reduction_covered(decay, w, c) =
  w² − covered(w, c)²` (como en HEAD). Viven en `string_art_squared_error`.
- SquaredErrorAlpha: mismo kernel, factor `L^-α` sobre `n` (tabla `factors` en State).
- La tabla `T` se mantiene siempre (también con Strip: su meseta la usa).

### Lienzo (único dueño de los pesos)

```rust
pub struct Layer<A, Col, St> {
    pub color: Col,
    pub width: f32,
    anchor: A,
    weights: Vec<Frac>,            // lo que ve la búsqueda
    reserve: Option<Vec<Frac>>,    // energía de píxeles ocultos; draw también la desgasta
    state: St,                     // estado del criterio, siempre sincronizado
}
pub struct Canvas<A, Col, C: Criterion> { layers: Vec<Layer<A, Col, C::State>>, criterion: C, decay: Decay }

impl Canvas {
    pub fn layer(&self, slot) -> &Layer;          // getters de solo lectura: color, width, anchor, weights, reserve
    pub fn len(&self) -> usize;
    /// Copia reserve[p] → weights[p] para los p con which(p); re-init del state.
    pub fn reveal(&mut self, slot, which: impl Fn(usize) -> bool);
    /// Suelta la reserva (ya no hay nada oculto).
    pub fn discard_reserve(&mut self, slot);
    /// Edición libre de pesos; re-init del state al terminar.
    pub fn edit(&mut self, slot, f: impl FnOnce(&mut [Frac]));
    pub fn set_decay(&mut self, decay);           // re-init de todas las capas
    pub fn decay(&self) -> Decay;
    // pub(crate): score(slot, walk, cand) y draw(slot, walk, cand, new_anchor) —
    // draw = criterion.draw + decay-kernel sobre reserve (si Some) + anchor.
}
```

### Pipeline (solo decide el orden)

```rust
pub struct LayerInit<A, Col> { pub color: Col, pub width: f32, pub anchor: A,
                               pub weights: Vec<Frac>, pub reserve: Option<Vec<Frac>> }

pub trait IntoPipeline<B: Board> {
    type Pipeline: Pipeline<Anchor = B::Anchor>;
    type Error;
    fn into_pipeline(self, board: &B, rect: Rect<usize>)
        -> Result<(Self::Pipeline, Vec<LayerInit<B::Anchor, <Self::Pipeline as Pipeline>::Color>>), Self::Error>;
}

pub trait Pipeline {
    type Anchor;
    type Color: Clone;
    /// Siguiente capa a dibujar o None. Puede editar el lienzo vía su API.
    fn next<C: Criterion>(&mut self, canvas: &mut Canvas<Self::Anchor, Self::Color, C>) -> Option<usize>;
    fn size_hint(&self) -> (usize, Option<usize>) { (0, None) }
}
```

Desaparecen: `ColorMap`, `color_map(_mut)`, `color_maps(_mut)`, `width(slot)`,
`take_weights_changed`, `hidden_weights_mut`, `Pipeline: Iterator`, `Index`.

Multicolor (`string_art_multicolor/src/multicolor.rs`): hoy guarda `maps` y
`rings.hidden`; al agotar una fase hace `rings.reveal(&mut maps, ring)` +
`changed = true`. Nuevo: no guarda pesos; `into_pipeline` produce `LayerInit`
con `weights` (anillo 0 visible) y `reserve = Some(hidden)`; en `next`, al
abrir el anillo r: `for slot in 0..canvas.len() { canvas.reveal(slot, |p| ring_of[p] == r) }`;
tras abrir el último: `discard_reserve` en todas. Revisar cualquier otro uso de
`maps` dentro de multicolor (estadísticas, tests) y pasarlo a leer de
`canvas.layer(slot)`. Monochrome: una capa, `next` cuenta pasos.

### Computation

`Computation<B, P, X, C, R, S>` (o `<B, P, X, C, W>` con `W = Walk<R,S>`)
posee: board, rect, executor, `Walk<R,S>`, `Canvas`, pipeline, buffers.

```rust
fn next(&mut self) -> Option<Result<Step<..>, StepError>> {
    let slot = self.pipeline.next(&mut self.canvas)?;
    let line = search(slot)?;                 // executor; candidatos = canvas.score
    canvas.draw(slot, &walk, cand, line.anchor);
    Some(Ok(Step { slot, color: canvas.layer(slot).color.clone(), anchor, segment }))
}
```

Constructor: `Computation::new(exec, into_pipeline, into_board, rect, decay,
criterion, make_walk: impl FnOnce(&B) -> Result<Walk<R,S>, E>)`; construye el
board, el walk, el pipeline + LayerInit, el Canvas (`init` del state por capa,
validar `weights.len() == rect.area()` y la reserva igual), y la primera mejor
línea por capa como hoy (`new_with_cancel` conserva el cancel). Mantener
`ComputationError`, `set_decay` (delegar en canvas), getters (`canvas()` en vez
de `pipeline().color_maps()`). `ComputationWork` (executor) recibe
`&Walk<R,S>`, `&Layer`/weights+state, criterio y `Candidate` con `layer.width`.

## Archivos a tocar

- core: `raster.rs` (Kernel, Raster, Line, Strip con `feed`), nuevo `walk.rs`
  (Candidate, Source, Hot, Cache, Walk, CacheTooLarge), `criterion.rs`,
  `decay.rs` (`compute`, `covered`), `num.rs` (sin FULL/weigh/mass), nuevo
  `canvas.rs`, `computation.rs`, `lib.rs`. Borrar `coverage.rs`.
- `string_art_mean`, `string_art_squared_error`.
- `string_art_monochrome`, `string_art_multicolor`.
- Borrar crates `string_art_clip`, `string_art_cached` (Cargo workspace + deps).
- Facade `string_art/src/lib.rs` (re-exports, tabla de features en docs).
- `string_art_app` (usa Computation/pipelines/walkers): adaptar; `cargo check -p string_art_app`.
- Examples en `string_art/examples` y `string_art_multicolor/examples`.
- Tests: `string_art/tests/{walk,criterion}.rs` + tests unitarios de raster
  (masa conservada, meseta, borde, `max_hits` acota). Equivalencia: Hot y Cache
  deben producir la misma secuencia de llamadas al kernel (kernel de prueba que
  registre `(i, Full|Partial(c))`). Tests "naive" de criterion siguen valiendo.
- Bench `string_art/benches/walk.rs`: mismas filas (ideal, clip, clip sq, clip sq α,
  legacy cached, cached, cached sq, cached sq α, aa: acc/sum/sq por ancho,
  shared). Quitar filas/criterios `nt`. "sum" = kernel de suma ponderada.
  Conservar el doc de alineado de bucles y la aserción tolerante de `shared`
  (hunks del usuario).
- `CHANGELOG.md` (Unreleased): reescribir las entradas de Raster/Walk/width
  para describir el diseño final.

## Benchmarks (criterio de aceptación)

Script (guardarlo en el scratchpad de la sesión; ajustar la ruta `out`):

```bash
#!/usr/bin/env bash
set -euo pipefail
label=$1; out=<SCRATCHPAD>
cd /home/hagans/projects/string_art
export RUSTFLAGS="-C llvm-args=-align-loops=64"
feat="--features clip,cached,squared-error"   # ajustar si cambian las features
WALK_SIZES=512 WALK_REPS=7 cargo bench -q -p string_art --bench walk $feat > "$out/$label-native-512.txt"
WALK_SIZES=512 WALK_NAILS=256 WALK_MIN=18 WALK_REPS=9 cargo bench -q -p string_art --bench walk $feat > "$out/$label-native-256.txt"
export CARGO_TARGET_WASM32_WASIP1_RUNNER="wasmtime run --env WALK_SIZES=512 --env WALK_NAILS=256 --env WALK_MIN=18 --env WALK_REPS=7"
cargo bench -q -p string_art --bench walk --target wasm32-wasip1 --no-default-features $feat,ellipse,nail-circular,mean > "$out/$label-wasm-256.txt"
```

Referencia (código original en HEAD, ms mínimos). Para obtenerla de nuevo de forma
fiable: `git worktree add` de HEAD y correr el script allí antes de empezar.

| fila | nativo 512 clavos | nativo 256 | wasm 256 |
|---|---|---|---|
| ideal | 248.4 | 61.9 | 99.3 |
| clip | 247.5 | 62.0 | 101.4 |
| clip sq | 248.7 | 63.0 | 91.6 |
| cached | 121.1 | 30.7 | 39.2 |
| cached sq | 116.5 | 30.6 | 70.8 |
| clip acc aa w1 | 3330.9 | 841.9 | 1578.6 |
| clip sq aa w1 | 3742.6 | 935.2 | 1434.4 |
| cached acc aa w1 | — | 148.5 | 207.9 |
| cached sum aa w1 | — | 148.2 | 164.0 |
| cached sq aa w1 | — | 237.9 | 290.0 |

Aceptación: nativo dentro de ±3 % fila a fila (comparar contra `ideal` y
`legacy cached`, que no cambian, para descontar deriva). wasm es ruidoso por
colocación (en la referencia `legacy cached` 74.6 vs `cached` 39.2 con el mismo
bucle): reportar, no bloquear salvo regresión >10 % consistente. Los checksums
de Line deben coincidir con `ideal`/`legacy` (el bench ya aborta si no).

Riesgo principal: cadena de closures `each → feed → kernel` en wasm
(`core/walk.rs` documentaba ~20 % por closures genéricos). Usar
`#[inline(always)]` en `run`, `each`, `feed`, `full`, `partial`. **Hacer
primero un prototipo dentro del bench** (Kernel/feed/Hot/Cache + kernels de Mean
y SquaredError) y medirlo antes de migrar las crates; si no iguala, parar e
informar al usuario.

## Verificación final

```bash
cargo test -q --workspace --all-features --exclude string_art_app
cargo check -q -p string_art_app
cargo clippy -q --workspace --all-targets --all-features   # sin avisos nuevos en lo tocado
```

Informar al usuario: tabla antes/después de bench (3 configuraciones), tests,
y cualquier cambio de resultados (Line debe ser bit a bit idéntico; Strip puede
variar en el último bit en meseta por usar la tabla).
