# Changelog

## [Unreleased]

### Changed (decay by the width of the thread)
- In the application, with lines one pixel wide, the decay is multiplied by the
  width of each thread in pixels, as by its opacity, so the result holds across
  resolutions and sizes of the work. It used to ignore the width with one
  thread and to be relative to the widest one with several.
- The default decay is 0.5 and the default width of the thread 0.1 mm.

### Removed (gpui application)
- The gpui application. `string_art_app` is now the rune one, which was
  `string_art_app_rune`, and belongs to the workspace.

### Added (preparation of the board)
- `Ellipse::new_with_exec` and `Multicolor::new_with_exec` split the lines
  between nails and the weights of the colors among the threads of an executor,
  and can be cancelled. The result is the same. `weight_maps_with_exec` does it
  for the weights alone.
- `executor::for_each_part`, `Tasks` and `TaskExecutor`: independent tasks on any
  executor.
- While it prepares the board, the application says what it is doing and for how
  long, and lets the user cancel.

### Changed (preparation of the board)
- `Multicolor::new` asks for `Sync` images and weightings.
- `dither::Error` has a new variant, `Cancelled`.

### Added (factors of the rings)
- `Multicolor::set_ring_factors` and `with_ring_factors`: how much of its energy
  each ring shows to each color before it opens. 0, the default, hides it, as
  before; with 1 the lines look at the whole board and the rings only decide the
  order of the colors.
- In the application the rings are an advanced setting and, with more than one,
  every color sets the factor of each ring but the first, which is always open.
  They start at 1: with several rings the result changes. Set them to 0 for the
  previous one.

### Added (anti-aliasing in the application)
- The advanced settings choose how the lines become pixels, with one thread or
  several: one pixel wide, as before, or anti-aliased and as wide as the thread.

### Added (weights of the colors in the application)
- With several threads, the advanced settings choose the space of the dithering
  (sRGB or OkLab, also used to suggest colors), the mix between the dithering
  (0) and the closeness to every color (1), and the softness of the latter. The
  defaults are the values that were fixed before.

### Added (several threads in the application)
- The rune application draws with several threads: the color of the board, the
  palette, with a color picker, and the rings. It can choose the colors by
  itself.
- `string_art::multicolor`: the whole multicolor crate, for the selections and
  the weightings.
- `string_art_session` draws with several threads: `Settings::mode` and
  `Settings::multi`, with the color of the board, the rings and up to 8 threads,
  each with its color, width and opacity. A thinner thread wears the pixels out
  in proportion to the widest one.

### Added (suggested threads)
- `threads_for(coverage)` in `Multicolor` and `Monochrome`: the threads that
  cover that fraction of what the image asks for, given their thickness, their
  opacity and the color of the board.

### Added (board)
- `Multicolor::new` takes the color of the board, `None` to cover it whole as
  before. The parts of the image that look like it ask for no threads, and
  neither do the transparent ones.
- Transparent images: `Monochrome` asks for no thread where the image is
  transparent, and `select_palette` sees the background there. Images made from
  `DynamicImage`, `RgbaImage` and `Rgba32FImage` keep the alpha: they are
  `Image<[u8; 4]>` and `Image<[f32; 4]>`.

### Changed (rings)
- One ring takes the same path as several. The lengths of the segments are
  measured on a sample of them: with several rings a few threads may change of
  color or of ring.
- The depth that splits the board in rings is solved on a grid of a fixed size
  and interpolated. The solver took seconds at 1024² and never settled at 2048²;
  now it takes about the same at any resolution. A few pixels next to the edges
  between rings change of ring.
- `Plan::coverage` is gone.

### Added (monochrome)
- `Monochrome::with_opacity`: a translucent thread, which wears the pixels out
  less. Opaque by default, with the same threads as before.

### Changed (monochrome)
- `Monochrome::from_image`, `weights_from_image` and `try_weights_from_image`
  take a `Marks`: `Dark`, as before, or `Light`, for a light thread on a dark
  board.

### Changed (multicolor)
- The dithering always spreads the error in linear light, and lets it leave
  `[0, 1]` by one unit. Clamped there, selecting in `OkLab` got stuck on vivid
  colors: a mid gray came out orange. `Diffusion`, `LinearRgb` and the `diffuse`
  parameter of `dither`, `Multicolor::new` and `select_palette` are gone; colors
  are selected in `Srgb` (neutral) or `OkLab` (more vivid). Images that were
  diffused in `Srgb` come out darker and more saturated.
- The threads per color follow the opacity and the thickness: a color needs its
  pixels divided by both. With several rings the totals come out of the
  coverage model instead of being scaled back to the pixels, so they change
  even if all the threads are alike.
- The opacity of a thread scales the decay of its layer
  (`Decay::with_opacity`, `Schedule::opacity`, 1 by default). `Monochrome` picks
  the same threads as before.
- `Thread` is a color, whose alpha is the opacity, and a thickness:
  `Thread::new([1., 0., 0., 0.7], 0.2)`. `Thread::opaque` is gone: a color
  without alpha is opaque. `Multicolor::new` rejects an opacity out of `(0, 1]`
  and a thickness that is not positive.
- `Color::Unit` is a `Channel`, which moved to `string_art_color` and has a
  `MAX`. `quotas` takes `f64` shares.
- `effective_color` is gone: `select_palette` only looks at the color.
- A palette that mixes widths needs the `Strip` raster: `Line`, the default,
  wears the pixels out the same whatever the width.

### Added (multicolor)
- `Color::a()`, straight and opaque by default. `[T; 4]`, `(T, T, T, T)` and
  `image::Rgba<T>` are colors.

### Changed (executors)
- `Executor` decides how to split the work. `Executor<T, W>` is now
  `Executor<W>`, with a single method: `execute(len, work)` evaluates `0..len`
  once and returns the merged result. `workers` and `for_each` are gone, and
  with them the requirement of passing one buffer per worker.
- `Work<T>` is now `Work`, with an `Output`, `run(range)` and `merge(left,
  right)`. Closures no longer implement it: build one with `work_fn(run,
  merge)`. `computation::Slot` is gone.
- The crate `string_art_executor` is now the module `executor` of
  `string_art_core`, next to the other traits. It gains `block` (the range of
  each block) and `assert_contract` (a check for the tests of the backends).
- The parallel backend of `string_art` is `string_art_pool`: the feature
  `threads` and `ThreadsExec` are replaced by `pool`, `Pool` and `PoolExec`. The
  crate `string_art_threads` is gone.

### Performance
- `string_art_pool` splits every search into four batches per worker instead of
  one, so nobody waits for the slowest. At 1024x1024 a step takes about 30-40%
  less time in native builds and 10-30% less in wasm.
- `Rect::for_each_pixel_index_in_segment` advances the index of the pixel
  directly for segments inside the rectangle, instead of multiplying on every
  pixel. The search with `Clip` takes about 25% less time.

### Changed (trait redesign)
- The traits of `string_art_core` no longer know about each other: each one
  only speaks the shared vocabulary (`Frac`, `Coverage`, `Decay`, `SegmentId`,
  the geometry), and `Computation` is the only place that puts them together.
- `Board` is immutable and does not know the executor: `len`, `segment`,
  `start`, `degree` and `neighbors(from, range)` (yielding `Candidate`s). The
  computation splits `0..degree` among the workers and keeps which segments
  are drawn. `IntoBoard`, the `SegmentRef` trait, `board::Segment` (and its
  `is_used` flag), `get_segment_mut`, `all_segments` and `is_inside` are gone;
  `Board::segments` lists the segments in id order.
- `Criterion` folds pixels instead of walking: `init`, `add` (one pixel into an
  `Acc`), `finish` and `update` (the new weight of a pixel after the decay).
  The decay of a drawn line is applied by the computation. `Scores` is now
  `State`.
- `Pipeline`, `IntoPipeline` and `ColorMap` are replaced by data and one
  trait: a `Layer` (color, thread width, weights), the `Layers` of a
  computation, and a `Schedule` that only picks the next layer. A schedule
  changes weights only through the `Canvas` it receives, which records the
  change so the criterion state is always rebuilt (no more
  `take_weights_changed`). `Canvas::hide`/`reveal`/`release` keep the energy
  of hidden pixels wearing out (replacing `hidden_weights_mut`). The anchor of
  every layer is kept by the computation; `Step` reports the `layer` position.
- `Computation::new(exec, board, walk, criterion, layers, schedule, decay)`
  takes everything already built; `new_with_cancel` only fails with
  `Cancelled`, and the area of the weights is checked by `Layers::new`.
  `ComputationExecutor<B, W, C>` lost the pipeline parameter.
- `Raster` moved to the new `string_art_raster` crate and was split into
  where (`hits`) and how much (`shape` + `resolve`); `for_each` and
  `for_each_hit` are derived from them. `Cached::from_segments(_with)` and
  `Cached::estimate(_with)` take the segments instead of a board.
- Nails moved to the new `string_art_nails` crate: `Builder`, `Handle` and
  `Links` are merged into `NailShape`. A `Link` is a position in
  `0..NailShape::LINKS`, so there is no `index_of` contract to keep, and the
  `Anchor` is not generic (`nail`, `link`). `Ellipse` implements `Board`
  itself.
- `Monochrome` is the schedule only (`Monochrome::new(threads)`), with
  `Monochrome::layers` building its black layer. `Multicolor` is built with
  `Multicolor::from_image` and becomes layers and a `MulticolorSchedule` with
  `for_board(inside, segments)` or `build(layout, stats)`.

### Added
- Anti-aliased threads of any width. A new `Raster` trait (in
  `string_art_core::raster`, re-exported as `string_art::raster`) decides how a
  segment becomes pixels: `Line` is the Bresenham line used so far, and
  `Strip` weighs every pixel by how much of it a thread of a given width covers.
  The coverage preserves the mass of the thread, so it works for threads thinner
  than a pixel (partial coverage) and thicker ones (a plateau with soft
  borders). `Clip` and `Cached` are generic over it (`Clip<R = Line>`,
  `Cached<R = Line>`), built with `Clip::with_raster` and
  `Cached::from_board_with`. `Cached<Strip>` stores geometry, not coverage, so
  the width can change between calls without rebuilding it.
- The `width` of the thread, now an argument of `Walk::for_each` and of
  `Criterion::score` and `Criterion::apply`. `Pipeline::width(slot)` (one pixel
  by default) sets it per color map. `Line` ignores it.
- `FULL`, `weigh`, `mass`, `Decay::apply`, `frac_from_f32` and
  `squared_error::reduction_covered`, the pieces a criterion needs to work with
  coverage. A raster without anti-aliasing yields only `FULL`, so whatever a
  criterion does for a partial coverage folds away and `Clip<Line>` and
  `Cached<Line>` cost what they did (see `benches/walk.rs`). `SquaredError`
  and `SquaredErrorAlpha` read their table of reductions for every pixel
  covered whole and compute the reduction for the others.

- `string_art`: the `parallel_check` example compares `SerialExec` and
  `PoolExec` step by step and doubles as the minimal parallel setup.
- `string_art`: pluggable pixel traversal through the `walk` module. `Clip`
  walks each segment on demand (the default) and `Cached` precomputes the pixel
  list of every board segment with a hard memory budget.
- `string_art`: `Computation::new_cached` and `Computation::new_with` select the
  walker at construction; `Computation::with_board` accepts an already-built
  board. `Computation` gained the walker as a type parameter (`W: PixelWalk`,
  defaulting to `Clip`), so the choice stays statically dispatched.
- `string_art`: `Rect::for_each_pixel_index_in_segment`, the hot-path rasterizer
  with one bounds test per segment instead of one per pixel.
- `string_art`: the `clip` and `cached` cargo features, both enabled by default.
  Disabling one removes its walker; disabling both leaves only `PixelWalk` so a
  consumer can plug its own implementation without paying for the built-ins.
- `string_art_app`: English, Spanish, French, Portuguese, Italian, German,
  Catalan, Galician and Basque UI. The language follows the system by default
  and can be forced with the new `config.json` (`STRING_ART_LANG` overrides it
  on native builds).
- `string_art_app`: locale-aware number formatting and parsing through ICU4X,
  including decimal separators, grouping and plural forms.
- `string_art_app`: `GpuiExec` backend that distributes the sweep over the
  multithreaded pool of `gpui_web` (the dispatcher's `wasm_thread` threads), plus a
  non-blocking `map` on `Parallel` for backends that cannot wait.
- `Parallel::map`: non-blocking way to distribute work. By default it delegates
  to `for_each`, so backends that can block pay nothing.
- `string_art`: `Ellipse::estimated_bytes`, the memory a board needs, computed
  before building it; `Monochrome::try_weights_from_image`, the fallible variant
  of `weights_from_image`; and `ellipse::Error::OutOfMemory`.
- `string_art_app`: global memory budget (`memory`). Boards, prepared images
  and imported images lease their size before allocating and the lease is only
  granted under a limit (640 MB on wasm), so a large build cannot leave the
  rest of the app without memory. Settings that can never fit show a warning
  and disable Start.
- `string_art_app`: `guard`, which keeps a panic in background work from
  leaving anyone waiting for it. With unwind (native) the panic becomes an
  error; with abort (wasm) the panic hook releases the waiters before the
  thread dies, the preparation loop is restarted and the import does not stay
  busy. A panic outside the guarded work shows a persistent warning.
- `string_art`: pluggable selection criterion through the `criterion` module.
  `Computation` gained a `C: Criterion` type parameter, defaulting to `Mean`
  (the original criterion, unchanged). `SquaredError` picks the line that most
  reduces the squared error, and `SquaredErrorAlpha` divides that by `L^α` to
  trade coverage for detail. Both keep a per-pixel `r² − f(r)²` buffer updated
  only on the chosen line, so their search loop costs the same as the mean's.
  New constructors: `Computation::with_criterion` and
  `with_criterion_with_cancel`; the existing ones keep using `Mean`.
- `string_art_app`: "Advanced" section in the settings, collapsed by default,
  with cached mode, the selection criterion (mean or squared error) and the
  length exponent α of the squared error. Changing them rebuilds the prepared
  computation in the background. The line cache is leased once the board is
  built; if it does not fit, the tab reports it.
- `string_art_app`: lock between the width and the height of the work. Locked,
  editing one keeps the proportion of the ellipse; unlocked, it changes the
  proportion and the ellipse follows along the edited dimension, or along the
  other one when it does not fit in the image. Drags of the slider request the
  prepared image on release.
- `string_art_app`: computation resolution in the advanced settings, as a
  width and a height linked to the aspect of the work. It sets the total
  pixels of the prepared image (1024² by default, up to 4096²); changing the
  aspect keeps the total. The prepared image is identified by its crop and its
  resolution, and the memory estimate before Start counts the resolution and
  the live preview canvas.
- `string_art_app`: the live preview is rasterized at a fixed 1024² pixels
  with the aspect of the work, whatever the computation resolution; lines and
  thread width are scaled from computation pixels to the raster.
- `string_art_app`: a nail radius of zero builds point nails (one straight
  segment per pair of nails instead of four tangents), with a board and a line
  cache four times smaller.
- `string_art_app`: the nail radius and the thread width are physical lengths,
  no longer pixels. They are turned into pixels from the size of the work, so
  neither the imported image nor the computation resolution changes how they
  look. With circular nails, changing the size of the work rebuilds the
  computation. Lengths are `uom` quantities.
- `string_art_app`: metric or imperial units, taken from the `-u-ms-` or
  `-u-rg-` extension of the language tag, the measurement setting of the
  system, or the country (time zone on the web), metric otherwise.
- `string_art_app`: each step leaves the computation as a `Line` of indices
  (nail, link, color) next to its segment, no larger than the typed core step,
  and a `LineLegend` says what those indices mean. Both are kept for the
  export of the result.
- `string_art_app`: computations run behind an object-safe `Computation`
  trait, implemented for every core `Computation` with the app's pipeline, so
  each walker and criterion keeps its monomorphized search loop.
- `string_art`: `PixelWalk::sum` (total and pixel count, for the search loop)
  and `PixelWalk::for_each_pixel` (for updating the chosen line).

### Changed
- `Image::from` an 8-bit `DynamicImage`, `RgbImage` or `RgbaImage` gives an
  `Image<[u8; 3]>` instead of floats: a quarter of the memory, same results.
  `Image` alone still means floats, so annotate it as `Image<_>`.
- `Walk` only hands out pixels: its single method, `for_each`, visits the
  index and the coverage of every pixel of a segment. `accumulate`, `sum`,
  `sum_by`, `apply_decay`, `for_each_pixel` and `ANTIALIASED` are gone; what
  they did is a fold over `for_each` in the criterion (`Mean`, `SquaredError`).
- `Raster` moved from `string_art_geometry` to `string_art_core` and only does
  geometry: `max_hits`, `hits`, `for_each` and `for_each_hit`. Its `Shape`,
  `index`, `coverage` and `ANTIALIASED` are gone.
- `Decay::compute_covered` became `Decay::apply`, exact for `FULL` coverage.
- Breaking: `Criterion::score` and `apply` take the `width` of the thread
  after the segment. The scores of `SquaredError` are now a `ReductionScores`, and
  `Cached::estimate` and `Cached::from_board` are the `Line` versions of
  `estimate_with` and `from_board_with`.
- `string_art`: `PixelWalk` no longer requires `Send + Sync`; the parallel
  executors require them on the work they receive.
- `string_art`: the computation no longer recomputes Bresenham pairs through
  `Option`/`NumCast` adapters. The pixel walk is a strategy: `Clip` calls the
  geometry rasterizer directly and `Cached` reads a precomputed index list.
- `string_art`: `Rect::get_pixel_indexes_in_segment` and `Segment::bresenham`
  were removed in favour of `Rect::for_each_pixel_index_in_segment`.
- `string_art_app` now requires Rust 1.88 because of ICU4X. The publishable
  core crates keep the workspace MSRV of 1.85.
- `string_art` is no longer generic over the numeric type: it uses 64-bit
  fixed point (`U0F32` for each pixel's energy, `U32F32` for the accumulator).
- `decay` goes from a generic trait to a `Decay` enum.
- `ColorMap` and `Pipeline` lose the weight type parameters.
- The GUI loses the precision selector (P8/P16/P32/P64), which never ended up
  connected to the computation.
- `Computation` receives the parallelism backend in `new` (`string_art_sync::Parallel`)
  instead of deciding the threads on its own; the core no longer names `rayon`.
- Tie-breaking between segments with the same weight uses the segment index, so
  the result does not depend on the number of threads.
- `CondSend`/`CondSync` are real `Send`/`Sync` also in wasm: the empty traits
  allowed crossing threads with types that are not.
- `string_art`: every large allocation of `Ellipse` and `Cached` uses
  `try_reserve`: running out of memory is an error instead of an abort (which
  on wasm killed the thread and left the caller waiting forever).
- `string_art_app`: `GpuiExec::for_each` lets the caller take part in the
  work. Helpers claim batches from a shared counter, so when no pool thread is
  free the caller runs every batch itself instead of deadlocking. A panicking
  batch poisons the executor (`GpuiExec::is_poisoned`); each computation gets
  its own through `GpuiExec::fresh`.
- `string_art_app`: the prepared image is rescaled with an area average
  (`imageops::thumbnail`) over the luma of a view of the crop. It no longer
  copies the crop nor allocates the f32 RGBA intermediate of `resize`.
- `string_art_app`: the import checks the dimensions and leases the memory
  from the image header, before decoding, and downscales before rotating and
  converting to RGBA.

### Removed
- `string_art_geometry`: the `bresenham` crate. The rasterizer now lives in
  `Rect::for_each_pixel_index_in_segment`.
- The build scaffolding for Android/Termux: the `clippy-driver` wrapper,
  the `.harness` `TMPDIR` and the rest of the `lint.sh` patches.
- The `gpui` feature of `string_art_app`: gpui is no longer optional.
- `string_art_math`: nobody uses it anymore.
- The entire Dioxus GUI: `string_art_gui`, `string_art_gui_common`,
  `string_art_gui_web_worker`, `string_art_gui_web_worker_registrar` and `xtask`.
- The `wasm-dev`, `server-dev` and `android-dev` build profiles.

## [0.1.0-alpha.1] - 2024-09-30

### Added
- Initial release.