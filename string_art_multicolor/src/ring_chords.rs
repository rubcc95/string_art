//! Fracción media de longitud de cuerda por región en anillos elípticos
//! concéntricos y semejantes.
//!
//! Considera las cuerdas que cruzan el anillo `A_k` sin entrar más allá de él
//! (no penetran en el interior de `E_k`).
//!
//! Evaluación sin Monte Carlo ni discretización: serie de Fourier con términos
//! elementales, truncada con cota rigurosa de error (≈1e-16). Solo para
//! `r = 1` es una fórmula cerrada finita.
//!
//! Resumen del método:
//! 1. Una transformación afín lleva las elipses a círculos de radio
//!    `ρ_i = b_i / b_{N-1}`; las fracciones `L_i / L` no cambian.
//! 2. Cada cuerda queda caracterizada por su distancia `h` al centro.
//! 3. La densidad de `h` se expande en serie de Fourier con coeficientes
//!    `c_m` (ver [`chord_spectrum`]), que decaen como `((r-1)/(r+1))^{2m}`.
//! 4. Cada término es una integral elemental ([`moments`]).
use std::f64::consts::PI;

/// c_m = (d_m/d_0)^2, m = 0..=M, con d_m coeficientes de Fourier de |1-βz|.
fn chord_spectrum(r: f64) -> Vec<f64> {
    // r y 1/r dan la misma distribución de Δ (rotación de π/2).
    let r = if r >= 1.0 { r } else { 1.0 / r };
    let beta = (r - 1.0) / (r + 1.0);
    if beta == 0.0 {
        return vec![1.0];
    }
    let b2 = beta * beta;

    // Error relativo <= r^2 β^{2(M+1)} / (2(1-β^2))  (cota rigurosa).
    const EPS: f64 = 1e-16;
    let mut m_max = 0usize;
    let mut bound = r * r * b2 / (2.0 * (1.0 - b2));
    while bound > EPS {
        bound *= b2;
        m_max += 1;
    }

    // Miller (recurrencia hacia atrás) para e_m = d_m / β^m.
    let l = 2 * m_max + 20;
    let mut e = vec![0.0f64; l + 2];
    e[l] = 1.0;
    for m in (1..=l).rev() {
        let mf = m as f64;
        e[m - 1] = ((1.0 + b2) * mf * e[m] - b2 * (mf + 1.5) * e[m + 1]) / (mf - 1.5);
    }

    let mut c = Vec::with_capacity(m_max + 1);
    let mut bm = 1.0;
    for m in 0..=m_max {
        let d = bm * e[m] / e[0];
        c.push(d * d);
        bm *= beta;
    }
    c
}

/// Primitivas elementales en `x` (para el círculo de radio `rho`):
/// (A, S0, S2, pf, φ). Ver `moments_band`.
fn primitives(rho: f64, x: f64) -> (f64, f64, f64, f64, f64) {
    let s = (rho * rho - x * x).max(0.0).sqrt();
    let q = (1.0 - rho * rho).max(0.0).sqrt();
    let asn = (x / rho).min(1.0).asin();
    let a = asn - q * (x * q).atan2(s);
    let s0 = 0.5 * (x * s + rho * rho * asn);
    let s2 = (rho.powi(4) * asn - x * s * (rho * rho - 2.0 * x * x)) / 8.0;
    let pf = 4.0 * s * s * s * (1.0 - x * x).max(0.0).sqrt();
    let phi = 2.0 * x.min(1.0).acos();
    (a, s0, s2, pf, phi)
}

/// I_n(ρ; lo, hi) = 2 ∫_lo^hi √(ρ²−x²) T_{2n}(x) / (1−x²) dx,  n = 0..=n_max,
/// con 0 <= lo < hi <= ρ <= 1. Una sola integración sobre la banda:
/// valores iniciales cerrados (primitivas en ambos extremos) + recurrencia
/// exacta. Los senos del término de contorno se obtienen por recurrencia.
fn moments_band(rho: f64, lo: f64, hi: f64, n_max: usize) -> Vec<f64> {
    let n_max = n_max.max(2);
    let (ah, s0h, s2h, pfh, phh) = primitives(rho, hi);
    let (al, s0l, s2l, pfl, phl) = primitives(rho, lo);
    let (a, s0, s2) = (ah - al, s0h - s0l, s2h - s2l);

    let mut i = Vec::with_capacity(n_max + 1);
    i.extend_from_slice(&[2.0 * a, 2.0 * a - 4.0 * s0, 2.0 * a - 16.0 * s2]);

    let kappa = 2.0 * rho * rho - 1.0;
    let (ch, cl) = (phh.cos(), phl.cos());
    // sin(nφ) por recurrencia: sin((n+1)φ) = 2 cosφ sin(nφ) − sin((n−1)φ)
    let (mut sh_prev, mut sh) = (0.0, phh.sin());
    let (mut sl_prev, mut sl) = (0.0, phl.sin());

    let mut n = 1usize;
    while i.len() <= n_max {
        let nf = n as f64;
        let b = pfh * sh - pfl * sl;
        let i_nm2 = i[(n as isize - 2).unsigned_abs()]; // I_{-1} = I_1
        let next = (-4.0 * b - (4.0 * kappa + 2.0) * nf * i[n]
            + (2.0 * (1.0 + kappa) * (nf + 1.0) + (1.0 - kappa)) * i[n + 1]
            + (2.0 * (1.0 + kappa) * (nf - 1.0) - (1.0 - kappa)) * i[n - 1]
            - (nf - 2.0) * i_nm2)
            / (nf + 2.0);
        i.push(next);
        let sh_next = 2.0 * ch * sh - sh_prev;
        let sl_next = 2.0 * cl * sl - sl_prev;
        sh_prev = sh;
        sh = sh_next;
        sl_prev = sl;
        sl = sl_next;
        n += 1;
    }
    i
}

/// E[ √(ρ²−h²)/√(1−h²) · 1[lo <= h < hi] ]  (sin condicionar).
fn expectation_band(rho: f64, lo: f64, hi: f64, c: &[f64]) -> f64 {
    let hi = hi.min(rho);
    if hi <= lo {
        return 0.0;
    }
    let m_max = c.len() - 1;
    let i = moments_band(rho, lo, hi, 2 * m_max);
    let mut tail = 0.0;
    for m in (1..=m_max).rev() {
        tail += c[m] * i[2 * m]; // de menor a mayor magnitud
    }
    (i[0] + 2.0 * tail) / PI
}

/// Porcentaje medio de longitud por región para las cuerdas que **cruzan el
/// anillo `A_k` sin entrar más allá de él**, es decir, que alcanzan el anillo
/// (entre `E_k` y `E_{k+1}`) pero no penetran en el interior de `E_k`.
///
/// Se promedian las fracciones individuales `L_i / L` de cada cuerda (no el
/// cociente de longitudes medias). Los extremos de la cuerda se eligen sobre
/// la elipse exterior, de forma independiente y con densidad proporcional a
/// la longitud de arco.
///
/// # Argumentos
///
/// * `n` — Número de elipses `N` de la familia (E_0 ... E_{N-1}). Debe ser
///   `>= 2`. La elipse exterior `E_{N-1}` es donde están los extremos de las
///   cuerdas.
/// * `b0` — Semieje menor de la elipse más pequeña `E_0` (mismas unidades que
///   `db`). Puede ser 0 (entonces `E_0` degenera en un punto).
/// * `db` — Incremento constante `Δb` entre semiejes menores consecutivos:
///   `b_i = b0 + i·db`. Debe ser `> 0`.
/// * `r` — Proporción semieje mayor / semieje menor, `a_i = r·b_i`. Es la
///   misma para todas las elipses. `r = 1` son círculos. Si se pasa `r < 1`
///   se trata como `1/r` (el resultado es idéntico por simetría).
/// * `k` — Índice **opcional** del anillo `A_k` (entre `E_k` y `E_{k+1}`), en
///   `0..=n-2`. Con `Some(k)` solo se calcula ese anillo; con `None` se
///   calculan todos los valores posibles de `k`.
///
/// # Devuelve
///
/// Una fila por cada `k` calculado (una fila con `Some(k)`; `n-1` filas, para
/// `k = 0..=n-2`, con `None`). Cada fila tiene longitud `n` y suma 100:
/// `[interior de E_0, anillo A_0, anillo A_1, ..., anillo A_{n-2}]`.
/// Las regiones interiores a `A_k` valen exactamente 0.
pub fn mean_length_percentages(
    n: usize,
    b0: f64,
    db: f64,
    r: f64,
    k: Option<usize>,
) -> Vec<Vec<f64>> {
    assert!(n >= 2, "se necesitan al menos 2 elipses");
    assert!(b0 >= 0.0 && db > 0.0 && r > 0.0);
    if let Some(k) = k {
        assert!(k + 2 <= n, "k debe estar en 0..=N-2");
    }

    let outer = b0 + (n - 1) as f64 * db;
    let rho: Vec<f64> = (0..n).map(|j| (b0 + j as f64 * db) / outer).collect();
    let c = chord_spectrum(r); // una sola vez para todos los k

    let ks: Vec<usize> = match k {
        Some(k) => vec![k],
        None => (0..n - 1).collect(),
    };

    ks.into_iter()
        .map(|k| {
            let (lo, hi) = (rho[k], rho[k + 1]);
            let p = expectation_band(1.0, lo, hi, &c); // P(lo <= h < hi)

            // Φ_j = 0 para j <= k (la cuerda nunca entra), Φ_{N-1} = 1.
            let mut phi = vec![0.0f64; n];
            for j in k + 1..n - 1 {
                phi[j] = expectation_band(rho[j], lo, hi, &c) / p;
            }
            phi[n - 1] = 1.0;

            let mut out = Vec::with_capacity(n);
            out.push(100.0 * phi[0]);
            for j in 0..n - 1 {
                out.push(100.0 * (phi[j + 1] - phi[j]));
            }
            out
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(n: usize, b0: f64, db: f64, r: f64, k: usize) -> Vec<f64> {
        mean_length_percentages(n, b0, db, r, Some(k)).remove(0)
    }

    #[test]
    fn sums_to_100() {
        let v = one(30, 10.0, 5.0, 3.0, 12);
        assert!((v.iter().sum::<f64>() - 100.0).abs() < 1e-12);
    }

    #[test]
    fn inner_regions_are_zero() {
        let v = one(5, 10.0, 30.0, 3.5, 2);
        assert!(v[..3].iter().all(|&x| x == 0.0), "{v:?}");
    }

    #[test]
    fn example_r2() {
        let v = one(4, 40.0, 20.0, 2.0, 1);
        let expect = [0.0, 0.0, 48.863219, 51.136781];
        for (a, b) in v.iter().zip(expect) {
            assert!((a - b).abs() < 1e-5, "{v:?}");
        }
    }

    #[test]
    fn example_r35() {
        let v = one(5, 10.0, 30.0, 3.5, 2);
        assert!((v[3] - 48.412829).abs() < 1e-5, "{v:?}");
    }

    #[test]
    fn none_returns_all_k() {
        let all = mean_length_percentages(6, 10.0, 5.0, 2.5, None);
        assert_eq!(all.len(), 5);
        for (k, row) in all.iter().enumerate() {
            let single = one(6, 10.0, 5.0, 2.5, k);
            assert_eq!(row, &single);
            assert!((row.iter().sum::<f64>() - 100.0).abs() < 1e-12);
        }
    }

    #[test]
    fn matches_difference_of_two_evaluations() {
        // Verificación cruzada: banda directa == E(0,hi) - E(0,lo).
        let c = chord_spectrum(3.0);
        let (rho, lo, hi) = (0.9, 0.4, 0.7);
        let direct = expectation_band(rho, lo, hi, &c);
        let diff = expectation_band(rho, 0.0, hi, &c) - expectation_band(rho, 0.0, lo, &c);
        assert!((direct - diff).abs() < 1e-14, "{direct} vs {diff}");
    }

    #[test]
    fn circle_closed_form() {
        // r = 1: E(ρ; lo, hi) = (2/π)(A(hi) − A(lo)),
        // A(x) = asin(x/ρ) − √(1−ρ²)·atan(x√(1−ρ²)/√(ρ²−x²)).
        // Denominador (ρ = 1): (2/π)(asin hi − asin lo).
        let (n, b0, db, k) = (5, 10.0, 30.0, 1);
        let v = one(n, b0, db, 1.0, k);
        let outer = b0 + (n - 1) as f64 * db;
        let rho = |j: usize| (b0 + j as f64 * db) / outer;
        let (lo, hi) = (rho(k), rho(k + 1));
        let a = |rh: f64, x: f64| {
            let q = (1.0 - rh * rh).sqrt();
            (x / rh).asin() - q * (x * q / (rh * rh - x * x).sqrt()).atan()
        };
        let phi = (a(hi, hi) - a(hi, lo)) / (hi.asin() - lo.asin());
        assert!((v[k + 1] / 100.0 - phi).abs() < 1e-13, "{v:?} vs {phi}");
    }
}
