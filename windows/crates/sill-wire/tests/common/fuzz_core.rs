//! The mutation fuzzer's engine, shared by sill-wire's and sill-net's fuzz tests (`#[path]`).
#![allow(dead_code)]

use serde_json::Value;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant};

pub struct Rng(pub u64);
impl Rng {
    pub fn step(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.step() % n as u64) as usize
        }
    }
}

pub fn budget() -> Duration {
    Duration::from_secs_f64(std::env::var("SILL_FUZZ_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(0.2))
}

pub fn seed() -> u64 {
    std::env::var("SILL_FUZZ_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or_else(|| {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1
    })
}

pub fn vectors(name: &str) -> Value {
    let path = format!("{}/../../vectors/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

pub fn hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// Every string in `v` that is hex (binary seeds) or JSON text (JSON seeds), by the type named
/// next to it when there is one.
/// JSON seeds, each with the type named next to it in the vectors.
pub type JsonSeeds = Vec<(Option<String>, Vec<u8>)>;

pub fn collect(v: &Value, ty: Option<&str>, bin: &mut Vec<Vec<u8>>, json: &mut JsonSeeds) {
    match v {
        Value::Object(m) => {
            let t = m.get("type").and_then(Value::as_str).or(ty);
            for x in m.values() {
                collect(x, t, bin, json);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect(x, ty, bin, json)),
        Value::String(s) => {
            if let Some(b) = hex(s).filter(|b| !b.is_empty()) {
                bin.push(b);
            } else if s.starts_with('{') || s.starts_with('[') || s.starts_with('"') {
                json.push((ty.map(str::to_string), s.as_bytes().to_vec()));
            }
        }
        _ => {}
    }
}

const INTERESTING: &[&[u8]] = &[
    b"0",
    b"-1",
    b"1e309",
    b"-0",
    b"1.5",
    b"9223372036854775808",
    b"18446744073709551616",
    b"null",
    b"true",
    b"\"\"",
    b"[]",
    b"{}",
    b"\"\\u0000\"",
    b"\"\\ud800\"",
    b"\"AAAA\"",
    b"\"====\"",
];

pub fn mutate(r: &mut Rng, base: &[u8], pool: &[Vec<u8>]) -> Vec<u8> {
    let mut d = base.to_vec();
    for _ in 0..1 + r.below(4) {
        match r.below(10) {
            0 if !d.is_empty() => {
                let i = r.below(d.len());
                d[i] ^= 1 << r.below(8);
            }
            1 if !d.is_empty() => {
                let i = r.below(d.len());
                d[i] = r.step() as u8;
            }
            2 => {
                let i = r.below(d.len() + 1);
                d.insert(i, r.step() as u8);
            }
            3 if !d.is_empty() => {
                let i = r.below(d.len());
                let n = 1 + r.below((d.len() - i).min(16));
                d.drain(i..i + n);
            }
            4 => d.truncate(r.below(d.len() + 1)),
            5 if !pool.is_empty() => {
                let other = &pool[r.below(pool.len())];
                let i = r.below(d.len() + 1);
                let j = r.below(other.len() + 1);
                d.splice(i..i, other[j..].iter().copied().take(64));
            }
            6 => {
                // An interesting 32-bit value (a length field).
                let v: u32 = [0, 1, 0x7FFF_FFFF, 0xFFFF_FFFF, 0x0010_0000, 0x0200_0000][r.below(6)];
                let i = r.below(d.len() + 1);
                d.splice(i..i, v.to_be_bytes());
            }
            7 => {
                // A JSON value where a value may be.
                let v = INTERESTING[r.below(INTERESTING.len())];
                if let Some(i) = d.iter().position(|&b| b == b':') {
                    let end = d[i + 1..].iter().position(|&b| b == b',' || b == b'}').map_or(d.len(), |e| i + 1 + e);
                    d.splice(i + 1..end, v.iter().copied());
                }
            }
            8 => {
                // Deep nesting.
                let n = 1 + r.below(300);
                let mut x = vec![b'['; n];
                x.extend(vec![b']'; n]);
                d = x;
            }
            _ => {}
        }
    }
    d
}

/// Runs `check` on mutated inputs for the budget; a panic fails with the input that caused it.
pub fn fuzz(name: &str, seeds: &[Vec<u8>], mut check: impl FnMut(&[u8])) {
    assert!(!seeds.is_empty(), "{name}: no seeds");
    let s = seed();
    let mut r = Rng(s);
    let end = Instant::now() + budget();
    let mut n = 0u64;
    for seed in seeds {
        if catch_unwind(AssertUnwindSafe(|| check(seed))).is_err() {
            panic!("{name}: panicked on seed {seed:02x?}");
        }
    }
    while Instant::now() < end {
        let base = &seeds[r.below(seeds.len())];
        let input = mutate(&mut r, base, seeds);
        if catch_unwind(AssertUnwindSafe(|| check(&input))).is_err() {
            panic!("{name}: panicked (SILL_FUZZ_SEED={s}) on {:02x?}", &input[..input.len().min(256)]);
        }
        n += 1;
    }
    println!("fuzz {name}: {n} inputs, seed {s}");
}
