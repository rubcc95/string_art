//! Prueba manual y benchmark de `ring_chords::mean_length_percentages`.
//!
//! Uso:
//!   cargo run --release -p string_art_multicolor --example ring_chords
//!       -> modo interactivo (pide los valores por teclado)
//!   cargo run --release -p string_art_multicolor --example ring_chords -- N B0 DB R [K]
//!       -> una sola consulta, p. ej. `-- 4 40 20 2 1`.
//!          Si se omite K se muestran todos los anillos posibles.
//!   cargo run --release -p string_art_multicolor --example ring_chords -- bench
//!       -> benchmark de tiempos para distintos r y N
use std::io::{self, BufRead, Write};
use std::time::Instant;

use string_art_multicolor::ring_chords::mean_length_percentages;

fn run_once(n: usize, b0: f64, db: f64, r: f64, k: Option<usize>) {
    let t = Instant::now();
    let rows = mean_length_percentages(n, b0, db, r, k);
    let dt = t.elapsed();
    println!("N={n} b0={b0} db={db} r={r} k={k:?}");
    for (idx, v) in rows.iter().enumerate() {
        let kk = k.unwrap_or(idx);
        println!(" k = {kk}");
        for (i, x) in v.iter().enumerate() {
            let name = if i == 0 {
                "interior E0".to_string()
            } else {
                format!("anillo A{}", i - 1)
            };
            println!("  {name:<12} {x:>12.6} %");
        }
        println!("  suma = {:.15} %", v.iter().sum::<f64>());
    }
    println!("  tiempo = {:.1} µs", dt.as_secs_f64() * 1e6);
}

fn interactive() {
    let stdin = io::stdin();
    println!("Introduce: N b0 db r [k]   (sin k: todos los anillos; línea vacía para salir)");
    loop {
        print!("> ");
        io::stdout().flush().unwrap();
        let mut line = String::new();
        if stdin.lock().read_line(&mut line).unwrap() == 0 {
            break;
        }
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        let p: Vec<&str> = line.split_whitespace().collect();
        if p.len() != 4 && p.len() != 5 {
            println!("Se esperan 4 o 5 valores: N b0 db r [k]");
            continue;
        }
        let k = if p.len() == 5 {
            p[4].parse::<usize>().ok().map(Some)
        } else {
            Some(None)
        };
        let parsed = (
            p[0].parse::<usize>(),
            p[1].parse::<f64>(),
            p[2].parse::<f64>(),
            p[3].parse::<f64>(),
            k,
        );
        match parsed {
            (Ok(n), Ok(b0), Ok(db), Ok(r), Some(k)) => {
                if n < 2 || k.is_some_and(|k| k + 2 > n) || db <= 0.0 || b0 < 0.0 || r <= 0.0 {
                    println!("Valores no válidos (N>=2, 0<=k<=N-2, db>0, b0>=0, r>0)");
                } else {
                    run_once(n, b0, db, r, k);
                }
            }
            _ => println!("No pude interpretar los valores"),
        }
    }
}

fn bench() {
    println!("Benchmark (release). Mediana de varias repeticiones por caso.\n");
    println!(
        "{:>7} {:>5} {:>12} {:>14} {:>14}",
        "r", "N", "tiempo", "|suma-100|", "min región %"
    );
    for &n in &[10usize, 30, 100] {
        for &r in &[1.0, 1.5, 2.0, 3.0, 10.0, 50.0, 100.0, 300.0, 1000.0, 3000.0] {
            let k = Some(n / 2);
            let reps = if r >= 1000.0 { 5 } else { 21 };
            let mut times = Vec::with_capacity(reps);
            let mut last = Vec::new();
            for _ in 0..reps {
                let t = Instant::now();
                last = std::hint::black_box(mean_length_percentages(
                    std::hint::black_box(n),
                    10.0,
                    5.0,
                    std::hint::black_box(r),
                    k,
                ))
                .remove(0);
                times.push(t.elapsed().as_secs_f64());
            }
            times.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let med = times[times.len() / 2];
            let sum: f64 = last.iter().sum();
            let min = last.iter().cloned().fold(f64::INFINITY, f64::min);
            let t = if med < 1e-3 {
                format!("{:.1} µs", med * 1e6)
            } else {
                format!("{:.2} ms", med * 1e3)
            };
            println!(
                "{r:>7} {n:>5} {t:>12} {:>14.2e} {min:>14.6}",
                (sum - 100.0).abs()
            );
        }
        println!();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => interactive(),
        [a] if a == "bench" => bench(),
        [n, b0, db, r] | [n, b0, db, r, _] => {
            let k = args.get(4).map(|k| k.parse::<usize>().ok());
            let parsed = (
                n.parse::<usize>(),
                b0.parse::<f64>(),
                db.parse::<f64>(),
                r.parse::<f64>(),
            );
            match (parsed, k) {
                ((Ok(n), Ok(b0), Ok(db), Ok(r)), None) => run_once(n, b0, db, r, None),
                ((Ok(n), Ok(b0), Ok(db), Ok(r)), Some(Some(k))) => run_once(n, b0, db, r, Some(k)),
                _ => eprintln!("Argumentos no válidos. Uso: N B0 DB R [K]"),
            }
        }
        _ => eprintln!("Uso: (sin args) | bench | N B0 DB R [K]"),
    }
}
