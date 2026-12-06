//! `backup-crypto-bench`: how fast offsite backup's crypto runs on this machine (#145).
//!
//! Argon2id at the key file's default settings and a few others (to pick settings that
//! take about a second on a Pi 4), then encryption, decryption, SHA-256 and naming
//! throughput, in memory, on one core. Usage: `backup-crypto-bench [MiB]` (default 64).

use backup_crypto::{KdfParams, KeyFile, ObjectKind, RecoveryCode, VaultKey, decrypt, encrypt, object_name};
use sha2::{Digest, Sha256};
use std::time::Instant;

fn main() {
    let mib: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(64);
    let code = RecoveryCode::generate();
    let vault = VaultKey::generate();

    println!("Argon2id (sealing a key file; opening one costs the same):");
    let options = [
        KdfParams::DEFAULT,
        KdfParams { memory_kib: 32 * 1024, iterations: 3, parallelism: 1 },
        KdfParams { memory_kib: 64 * 1024, iterations: 2, parallelism: 1 },
        KdfParams { memory_kib: 128 * 1024, iterations: 2, parallelism: 1 },
    ];
    for params in options {
        let runs: Vec<f64> = (0..3)
            .map(|_| {
                let start = Instant::now();
                std::hint::black_box(KeyFile::seal(&vault, &code, params, 0));
                start.elapsed().as_secs_f64()
            })
            .collect();
        let best = runs.iter().cloned().fold(f64::MAX, f64::min);
        let default = if params == KdfParams::DEFAULT { "  (default)" } else { "" };
        println!(
            "  {:>4} MiB, {} passes: {:.2} s{default}",
            params.memory_kib / 1024,
            params.iterations,
            best
        );
    }

    let plain: Vec<u8> =
        (0..mib << 20).map(|i| (i as u32).wrapping_mul(2654435761).to_le_bytes()[2]).collect();
    let name = "0".repeat(64);
    println!("{mib} MiB, in memory, one core:");

    let mut sealed = Vec::with_capacity(plain.len() + (plain.len() >> 16) + 64);
    let start = Instant::now();
    encrypt(&vault, ObjectKind::Pack, &name, &plain[..], &mut sealed).unwrap();
    report("encrypt (XChaCha20-Poly1305)", mib, start);

    let mut opened = Vec::with_capacity(plain.len());
    let start = Instant::now();
    decrypt(&vault, ObjectKind::Pack, &name, &sealed[..], &mut opened).unwrap();
    report("decrypt", mib, start);
    assert!(opened == plain);

    let start = Instant::now();
    let digest: [u8; 32] = Sha256::digest(&plain).into();
    report("SHA-256 (the upload's hash)", mib, start);

    let start = Instant::now();
    for i in 0..100_000u32 {
        let mut hash = digest;
        hash[..4].copy_from_slice(&i.to_le_bytes());
        std::hint::black_box(object_name(&vault, ObjectKind::Blob, &hash));
    }
    println!("  object names: {:.1} µs each", start.elapsed().as_secs_f64() * 1e6 / 100_000.0);
}

fn report(what: &str, mib: usize, start: Instant) {
    let seconds = start.elapsed().as_secs_f64();
    println!("  {what}: {:.0} MB/s", (mib << 20) as f64 / seconds / 1e6);
}
