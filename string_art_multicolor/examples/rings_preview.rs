//! Visualiza los anillos que generan dos algoritmos de profundidad.
//!
//! Uso:
//!   cargo run --release -p string_art_multicolor --example rings_preview -- [FORMA] [ANILLOS] [LADO] [METODO] [DIRECCIONES]
//!
//! FORMA: ellipse | rect | triangle | star | ring | poly1 | poly2 | poly3   (por defecto ellipse)
//! METODO: membrane | halfplane | both   (por defecto both)
//! Escribe `rings_<forma>_<metodo>.png` en el directorio actual.
//!
//! Las funciones aceptan cualquier máscara `&[Vec<bool>]` (M filas de N).
//!
//! * `halfplane`: profundidad de un pixel = el trozo más pequeño de tablero
//!   que puede recortar una recta infinita que pase por él. Falla en formas
//!   cóncavas (la recta atraviesa los huecos).
//! * `membrane`: altura de una membrana sujeta al borde e hinchada con presión
//!   uniforme. Cada pixel vale la media de sus 4 vecinos más un empuje
//!   constante; fuera del tablero vale 0. Se resuelve por sobrerrelajación
//!   (SOR) en orden de tablero de ajedrez.
//!
//! En ambos, los pixeles se ordenan por profundidad y se cortan en `n` grupos
//! con el mismo número de pixeles. Anillo 0 = exterior, `n - 1` = centro.
use std::f32::consts::PI;
use std::time::Instant;

/// Pixeles del tablero, en orden de filas.
fn pixels_of(mask: &[Vec<bool>]) -> Vec<(usize, usize)> {
    let width = mask.first().map_or(0, Vec::len);
    (0..mask.len())
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .filter(|&(x, y)| mask[y][x])
        .collect()
}

/// Profundidad por recta infinita, una por pixel de `pixels`.
fn halfplane_depth(mask: &[Vec<bool>], pixels: &[(usize, usize)], directions: usize) -> Vec<f32> {
    let height = mask.len();
    let width = mask.first().map_or(0, Vec::len);
    let total = pixels.len();
    let mut depth = vec![u32::MAX; total];
    let diagonal = ((width * width + height * height) as f32).sqrt().ceil() as usize + 2;
    let offset = diagonal as f32 / 2.;
    let mut histogram = vec![0u32; diagonal + 1];
    let mut before = vec![0u32; diagonal + 1];
    let mut bins = vec![0usize; total];
    for d in 0..directions {
        let angle = PI * d as f32 / directions as f32;
        let (sin, cos) = angle.sin_cos();
        histogram.iter_mut().for_each(|h| *h = 0);
        for (i, &(x, y)) in pixels.iter().enumerate() {
            let p = (x as f32 + 0.5 - width as f32 / 2.) * cos
                + (y as f32 + 0.5 - height as f32 / 2.) * sin
                + offset;
            let bin = (p.max(0.) as usize).min(diagonal);
            bins[i] = bin;
            histogram[bin] += 1;
        }
        // Pixeles estrictamente antes de cada bin; los del propio bin cuentan
        // a medias para cada lado.
        let mut acc = 0;
        for (b, &h) in histogram.iter().enumerate() {
            before[b] = acc;
            acc += h;
        }
        for (i, &bin) in bins.iter().enumerate() {
            let own = histogram[bin];
            let low = before[bin] + own / 2;
            let high = total as u32 - before[bin] - own + own / 2;
            depth[i] = depth[i].min(low.min(high));
        }
    }
    depth.into_iter().map(|d| d as f32).collect()
}

/// Altura de la membrana, una por pixel de `pixels`. Devuelve también las
/// pasadas que hicieron falta.
fn membrane_depth(mask: &[Vec<bool>], pixels: &[(usize, usize)]) -> (Vec<f32>, usize) {
    const MAX_SWEEPS: usize = 100_000;
    const TOLERANCE: f32 = 1e-5;

    let height = mask.len();
    let width = mask.first().map_or(0, Vec::len);
    // Alturas en una rejilla plana. Los pixeles de fuera nunca se actualizan:
    // se quedan a 0, que es el borde donde está sujeta la membrana.
    let mut u = vec![0f32; width * height];

    // Pixeles interiores con sus 4 vecinos precalculados (los que caen fuera
    // de la imagen apuntan a un hueco fijo a 0 al final de `u`).
    u.push(0.);
    let outside = width * height;
    let at = |x: isize, y: isize| -> usize {
        if x < 0 || y < 0 || x >= width as isize || y >= height as isize {
            outside
        } else {
            y as usize * width + x as usize
        }
    };
    // Orden de tablero de ajedrez: cada pixel solo tiene vecinos del otro
    // color, así que una mitad se actualiza entera con la otra fija.
    let mut colors: [Vec<(usize, [usize; 4])>; 2] = [Vec::new(), Vec::new()];
    for &(x, y) in pixels {
        let (xi, yi) = (x as isize, y as isize);
        let neighbours = [
            at(xi - 1, yi),
            at(xi + 1, yi),
            at(xi, yi - 1),
            at(xi, yi + 1),
        ];
        colors[(x + y) % 2].push((y * width + x, neighbours));
    }

    // Factor de sobrerrelajación óptimo para una rejilla de lado `side`.
    let side = width.max(height).max(2) as f32;
    let omega = 2. / (1. + (PI / side).sin());

    let mut sweeps = 0;
    while sweeps < MAX_SWEEPS {
        sweeps += 1;
        let mut max_change = 0f32;
        let mut max_height = 0f32;
        for color in &colors {
            for &(i, [l, r, t, b]) in color {
                let target = (u[l] + u[r] + u[t] + u[b] + 1.) * 0.25;
                let change = omega * (target - u[i]);
                u[i] += change;
                max_change = max_change.max(change.abs());
                max_height = max_height.max(u[i]);
            }
        }
        if sweeps > 10 && max_change <= TOLERANCE * max_height {
            break;
        }
    }
    let depth = pixels.iter().map(|&(x, y)| u[y * width + x]).collect();
    (depth, sweeps)
}

/// Corta los pixeles en `n` anillos con el mismo número de pixeles, de menor a
/// mayor profundidad.
fn cut(
    mask: &[Vec<bool>],
    pixels: &[(usize, usize)],
    depth: &[f32],
    n: usize,
) -> Vec<Vec<Option<u8>>> {
    let width = mask.first().map_or(0, Vec::len);
    let total = pixels.len();
    let mut order: Vec<usize> = (0..total).collect();
    order.sort_by(|&a, &b| depth[a].total_cmp(&depth[b]));
    let mut out = vec![vec![None; width]; mask.len()];
    for (rank, &i) in order.iter().enumerate() {
        let (x, y) = pixels[i];
        out[y][x] = Some((rank * n / total) as u8);
    }
    out
}

/// Polígonos irregulares en coordenadas `[-1, 1]²`.
const POLY1: [(f32, f32); 7] = [
    (-0.9, -0.5),
    (-0.2, -0.95),
    (0.7, -0.7),
    (0.95, 0.1),
    (0.4, 0.9),
    (-0.5, 0.7),
    (-0.95, 0.2),
];
/// Cóncavo, en forma de L.
const POLY2: [(f32, f32); 6] = [
    (-0.9, -0.9),
    (-0.2, -0.9),
    (-0.2, 0.2),
    (0.9, 0.2),
    (0.9, 0.9),
    (-0.9, 0.9),
];
/// Alargado y asimétrico.
const POLY3: [(f32, f32); 5] = [
    (-1., -0.3),
    (0.2, -0.8),
    (1., -0.1),
    (0.6, 0.6),
    (-0.7, 0.8),
];

/// Punto dentro de polígono (regla par-impar).
fn inside(poly: &[(f32, f32)], x: f32, y: f32) -> bool {
    let mut c = false;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        if (a.1 > y) != (b.1 > y) && x < (b.0 - a.0) * (y - a.1) / (b.1 - a.1) + a.0 {
            c = !c;
        }
    }
    c
}

fn shape(name: &str, side: usize) -> Vec<Vec<bool>> {
    let (w, h) = match name {
        "ellipse" | "rect" | "poly3" => (side, side * 2 / 3),
        _ => (side, side),
    };
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| {
                    let u = (x as f32 + 0.5) / w as f32 * 2. - 1.;
                    let v = (y as f32 + 0.5) / h as f32 * 2. - 1.;
                    match name {
                        "ellipse" => u * u + v * v <= 1.,
                        "rect" => true,
                        // Equilátero: base abajo, vértice arriba.
                        "triangle" => {
                            let t = (v + 1.) / 2.;
                            u.abs() <= t
                        }
                        "star" => {
                            let r = (u * u + v * v).sqrt();
                            let a = v.atan2(u);
                            r <= 0.55 + 0.45 * (5. * a).cos().powi(2).powi(2)
                        }
                        "poly1" => inside(&POLY1, u, v),
                        "poly2" => inside(&POLY2, u, v),
                        "poly3" => inside(&POLY3, u, v),
                        "ring" => {
                            let r = u * u + v * v;
                            (0.25..=1.).contains(&r)
                        }
                        _ => panic!("forma desconocida: {name}"),
                    }
                })
                .collect()
        })
        .collect()
}

/// Color del anillo `k` de `n`: matiz repartido, exterior rojo.
fn color(k: usize, n: usize) -> [u8; 3] {
    let h = 360. * k as f32 / n as f32;
    let (s, v) = (0.85f32, 0.95f32);
    let c = v * s;
    let x = c * (1. - ((h / 60.) % 2. - 1.).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.) as u32 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    [r, g, b].map(|ch| ((ch + m) * 255.) as u8)
}

fn save(map: &[Vec<Option<u8>>], n: usize, path: &str) {
    let (h, w) = (map.len(), map[0].len());
    let mut img = image::RgbImage::from_pixel(w as u32, h as u32, image::Rgb([30, 30, 30]));
    for (y, row) in map.iter().enumerate() {
        for (x, ring) in row.iter().enumerate() {
            if let Some(k) = ring {
                img.put_pixel(x as u32, y as u32, image::Rgb(color(*k as usize, n)));
            }
        }
    }
    img.save(path).unwrap();
    println!("  escrito {path}");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let name = args.first().map_or("ellipse", String::as_str);
    let n: usize = args.get(1).map_or(8, |a| a.parse().expect("ANILLOS"));
    let side: usize = args.get(2).map_or(400, |a| a.parse().expect("LADO"));
    let method = args.get(3).map_or("both", String::as_str);
    let directions: usize = args.get(4).map_or(90, |a| a.parse().expect("DIRECCIONES"));
    assert!((1..=256).contains(&n), "ANILLOS en 1..=256");

    let mask = shape(name, side);
    let pixels = pixels_of(&mask);
    assert!(!pixels.is_empty(), "máscara vacía");

    if matches!(method, "membrane" | "both") {
        let start = Instant::now();
        let (depth, sweeps) = membrane_depth(&mask, &pixels);
        let map = cut(&mask, &pixels, &depth, n);
        println!(
            "{name} membrane: {n} anillos, {sweeps} pasadas, {:?}",
            start.elapsed()
        );
        save(&map, n, &format!("rings_{name}_membrane.png"));
    }
    if matches!(method, "halfplane" | "both") {
        let start = Instant::now();
        let depth = halfplane_depth(&mask, &pixels, directions);
        let map = cut(&mask, &pixels, &depth, n);
        println!(
            "{name} halfplane: {n} anillos, {directions} direcciones, {:?}",
            start.elapsed()
        );
        save(&map, n, &format!("rings_{name}_halfplane.png"));
    }
}
