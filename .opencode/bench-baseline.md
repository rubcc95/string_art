# Bench baseline: `main` (8da248d) vs WIP (92e9937, rama `perf/coverage-integer-wip`)

Medido antes de empezar el rediseño de traits de `string_art_core`.
`main` es el commit anterior al WIP (`git diff main...HEAD` = solo el commit WIP).
Todos los números son ms salvo que se indique. Menos es mejor.

## Cómo se midió

Máquina: 12 CPUs, Linux, governor `schedutil` (mucho ruido entre ejecuciones).
`main` está en un worktree: `/tmp/claude-1000/main_wt` (rama `main`, con `e2e.rs` y
`string_art/Cargo.toml` copiados de la rama actual). Se puede borrar con
`git worktree remove /tmp/claude-1000/main_wt`.

Dos benches:

1. `string_art/benches/e2e.rs` (NUEVO, creado para esto, no existe en `main`).
   Ejecuta la búsqueda real a través de `Computation` y solo usa API estable entre
   commits (`Computation::new`, `Clip`, `Cached::from_board`, `Mean`, `SquaredError`,
   `SquaredErrorAlpha`, `Monochrome`, `Ellipse<Circular>`). Imprime ms/step y un
   checksum FNV de los segmentos elegidos. Entorno: `E2E_SIZE` (512), `E2E_NAILS` (512),
   `E2E_MIN` (36), `E2E_STEPS` (600), `E2E_REPS` (5, se toma el mínimo),
   `E2E_ONLY` (subcadena de la etiqueta de fila).
2. `string_art/benches/walk.rs` (ya existía; su contenido es distinto en `main` y en el
   WIP, el WIP quitó las filas `nt` y `legacy`-relacionadas con `sum_by`).

Comandos (features sin `image`, como pide la cabecera de `walk.rs`):

```sh
F="clip,cached,squared-error,mean,serial,threads,monochrome,ellipse,nail-circular"
# nativo
cargo bench -p string_art --bench e2e --features $F
E2E_ONLY=serial E2E_REPS=12 target/release/deps/e2e-<hash> --bench
# wasm (threads no aplica: ThreadsExec cae a 1 worker; usar solo filas serial)
cargo bench -p string_art --bench e2e --target wasm32-wasip1 --no-default-features --features $F --no-run
wasmtime run --env E2E_ONLY=serial --env E2E_REPS=8 --env E2E_STEPS=300 <e2e.wasm> --bench
# microbench de walkers
F2="clip,cached,squared-error,mean,ellipse,nail-circular"
cargo bench -p string_art --bench walk --features $F2
wasmtime run --env WALK_SIZES=512 --env WALK_CACHE=512 --env WALK_REPS=5 --env WALK_AA=0 <walk.wasm> --bench
```

IMPORTANTE sobre el ruido: la primera pasada de e2e (una sola ejecución de cada rama,
una detrás de otra) dio al WIP un +65 % en `clip mean` (0.594 vs 0.978). Era ruido: al
repetirlo con 12 reps y alternando ramas, la diferencia real es 0-6 %. Para comparar
hay que ejecutar rondas alternadas (MAIN, WIP, MAIN, WIP...) y tomar mínimos. Las filas
`threads` de e2e son muy ruidosas (0.15-0.22 ms/step entre ejecuciones de la misma
rama) y no sirven para comparar.

Los checksums de e2e son idénticos en `main` y en el WIP en las 10 filas, así que
ambas ramas eligen exactamente los mismos segmentos:

```
clip/cached mean        6b8589014c8e2613
clip/cached sq          3f14aa88292e456d
clip/cached sq-alpha.5  4182b0fab16daa90
```
(512x512, 512 nails, min 36, 600 pasos, decay Flat 0.2, pesos pseudoaleatorios deterministas.)

## e2e, nativo, serial (ms/step, mínimo de 12 reps, 3 rondas alternadas)

| fila | main r1 | main r2 | main r3 | WIP r1 | WIP r2 | WIP r3 | WIP vs main |
|---|---|---|---|---|---|---|---|
| clip mean | 0.5097 | 0.5115 | 0.5117 | 0.5156 | 0.5332 | 0.5175 | +1 % a +4 % |
| clip sq | 0.5174 | 0.5193 | 0.5225 | 0.5389 | 0.5515 | 0.5414 | +4 % a +6 % |
| clip sq-alpha.5 | 0.5175 | 0.5206 | 0.5232 | 0.5495 | 0.5538 | 0.5493 | +5 % a +6 % |
| cached mean | 0.3610 | 0.3642 | 0.3612 | 0.3620 | 0.3837 | 0.3747 | 0 % a +5 % |
| cached sq | 0.3707 | 0.3719 | 0.3754 | 0.3776 | 0.3775 | 0.3878 | +2 % a +3 % |
| cached sq-alpha.5 | 0.3616 | 0.3620 | 0.3764 | 0.3778 | 0.3704 | 0.3687 | +2 % a +4 % |

Conclusión nativa: el WIP es 0-6 % más lento, sobre todo en `clip` con criterios
`sq`/`sq-alpha`. No hay regresión grande.

## e2e, wasm32-wasip1 (wasmtime), serial, 300 pasos, 8 reps (ms/step)

| fila | main r1 | main r2 | main r3 | WIP r1 | WIP r2 | WIP r3 | WIP vs main |
|---|---|---|---|---|---|---|---|
| clip mean | 0.7873 | 0.7875 | 0.7920 | 0.7861 | 0.8018 | 0.7871 | 0 % a +2 % |
| clip sq | 0.7458 | 0.7472 | 0.7508 | 0.7896 | 0.8064 | 0.7833 | +4 % a +8 % |
| clip sq-alpha.5 | 0.7432 | 0.7457 | 0.7489 | 0.7885 | 0.8029 | 0.7851 | +5 % a +8 % |
| cached mean | 0.4335 | 0.4347 | 0.4485 | 0.4597 | 0.4574 | 0.4686 | +4 % a +6 % |
| cached sq | 0.4069 | 0.4019 | 0.4194 | 0.4168 | 0.4252 | 0.4283 | +2 % a +6 % |
| cached sq-alpha.5 | 0.3880 | 0.3952 | 0.4014 | 0.4345 | 0.4521 | 0.4523 | +8 % a +14 % |

En wasm las rondas son muy estables (±1 %), así que estas diferencias son reales.

## walk.rs, wasm32-wasip1, 512x512, 512 nails, min 36, 449536 segmentos, 5 reps (ms, min)

Cache de 575.6 MiB en ambos. `nt` = squared error sin tabla de reducciones; el bench del
WIP ya no tiene esas filas.

| variante | main (min) | WIP (min) | WIP vs main |
|---|---|---|---|
| ideal | 398.00 | 405.26 | +2 % |
| clip | 409.70 | 415.33 | +1 % |
| clip sq | 367.77 | 397.42 | +8 % |
| clip sq α | 371.43 | 417.16 | +12 % |
| legacy cached | 298.08 | 300.07 | +1 % |
| cached | 156.79 | 187.39 | **+20 %** |
| cached sq | 283.15 | 286.12 | +1 % |
| cached sq α | 127.95 | 276.69 | +116 % (ver nota) |
| clip sq nt | 540.96 | (no existe) | |
| clip sq α nt | 552.43 | (no existe) | |
| cached sq nt | 304.15 | (no existe) | |
| cached sq α nt | 371.58 | (no existe) | |

Nota: `cached sq α` en `main` (128 ms) es MUCHO más rápido que `cached sq` (283 ms) en la
misma rama, lo cual no tiene sentido físico (α solo añade una multiplicación por
candidato). Probablemente en `main` esa fila usa una ruta distinta (p. ej. `sum` sobre
una tabla ya cacheada) y no es comparable directamente con el WIP. No sacar conclusiones
de esa fila sin leer el `walk.rs` de `main` (`git show main:string_art/benches/walk.rs`).
La fila fiable que reproduce el ~20 % que el usuario ve en wasm es `cached` (+20 %), y
`clip sq`/`clip sq α` (+8 %/+12 %).

## walk.rs, nativo, 512x512, 7 reps (ms, min; dos rondas)

| variante | main r1 | main r2 | WIP r1 | WIP r2 | WIP vs main |
|---|---|---|---|---|---|
| ideal | 248.82 | 246.50 | 246.86 | 247.22 | 0 % |
| clip | 248.33 | 246.18 | 248.12 | 248.04 | 0 % |
| clip sq | 250.69 | 250.95 | 259.58 | 258.69 | +3 % a +4 % |
| clip sq α | 251.23 | 250.74 | 261.25 | 260.61 | +4 % |
| legacy cached | 122.65 | 120.04 | 120.89 | 120.55 | 0 % |
| cached | 128.76 | 125.86 | 122.64 | 122.95 | -3 % a -5 % |
| cached sq | 118.97 | 119.46 | 120.11 | 120.09 | +1 % |
| cached sq α | 125.18 | 125.02 | 123.74 | 123.27 | -1 % |
| clip sq nt / α nt | 392.14 / 391.39 | 387.54 / 388.67 | (no existe) | | |
| cached sq nt / α nt | 241.57 / 236.06 | 239.32 / 234.51 | (no existe) | | |

## Resumen para decidir

* Nativo: el WIP está a ±0-6 % de `main`. Solo `clip sq`/`sq α` pierden un 3-6 %.
* Wasm: el WIP pierde más. `cached` +20 % (walk.rs), `clip sq`/`sq α` +8-12 %,
  y en e2e `cached sq-alpha` +8-14 %, `clip sq` +4-8 %.
* Causa probable (no verificada con perf/objdump en wasm): en `main` el `Walk` tenía
  métodos concretos (`accumulate`, `sum`, `sum_by`, `apply_decay`) y la cabecera del
  `walk.rs` de `main` documentaba que un `for_each` genérico con closure en el trait
  cuesta ~20 % en wasm porque el closure no se inlinea a través de la capa extra. El
  WIP volvió a un `for_each(visit: impl FnMut)` genérico + `Coverage` por píxel.
  El perfil nativo de e2e muestra ~90 % del tiempo en `ComputationWork::run`
  (`perf record` con `/usr/bin/perf` funciona).
* IMPLICACIÓN PARA EL REDISEÑO: la propuesta de `Criterion` con `add(state, acc, pixel,
  weight, coverage)` + `finish` + `update` se llama desde un closure pasado a
  `Walk::for_each`, es decir, el mismo patrón que penaliza en wasm. Antes de
  generalizarlo hay que medir ese patrón en wasm (bench e2e + walk) y, si no iguala a
  `main`, mantener los métodos concretos en el hot loop (p. ej. `Raster`/`Walk` con una
  constante `ANTIALIASED` y un bucle concreto por criterio, o pasar el criterio como
  tipo genérico `visit` ya monomorfizado sin pasar por el trait de `Walk`).
  El objetivo declarado por el usuario: igualar o mejorar `main`, también en wasm.

## Estado del árbol de trabajo (para el siguiente agente)

* Modificados/no commiteados por esta sesión: `string_art/Cargo.toml` (entrada
  `[[bench]] name = "e2e"` con `required-features`) y `string_art/benches/e2e.rs` (nuevo).
  No se ha tocado ningún otro código. `.opencode/` está sin trackear (de antes).
* Worktree de `main`: `/tmp/claude-1000/main_wt`. Binarios ya compilados ahí y en
  `target/`; los hashes de los ejecutables coinciden en ambos árboles
  (`e2e-33613e6038fc95d2` nativo, `e2e-1831e5201c67c1b9.wasm`, `walk-bba79d01f7cbb1e9`,
  `walk-481bd5ef0fac5f58.wasm`).
* El workspace compila entero (`cargo check --workspace --all-targets` OK) en el WIP.
* Decisión del usuario sobre el rediseño: `nails` debe ser un crate independiente
  (lo usarán otras implementaciones de board, no solo `ellipse`). El resto de la
  propuesta (Board por rangos y `used` en Computation, Raster fuera de core,
  Layer/Schedule/Canvas en vez de Pipeline) sigue en pie, sujeta a que el hot loop no
  empeore respecto a `main` (ver arriba). Implementar con benches antes y después.
* Archivos de salida crudos de esta sesión: `/tmp/claude-1000/walk_wasm_M.txt`,
  `walk_wasm_W.txt`, `walk_nat_{M,W}_{1,2}.txt`, `rounds.txt`, `wasm_rounds.txt`
  (M = main, W = WIP).
