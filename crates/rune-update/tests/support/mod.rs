//! Shared test support helpers for `rune-update` integration and cross-OS torture suites.

#![forbid(unsafe_code)]
#![allow(dead_code)]

pub mod loopback_feed;
pub mod probe_builder;
pub mod proc_inspect;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// Creates a unique temporary sandbox directory under `std::env::temp_dir()`.
pub fn unique_sandbox(prefix: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("rune-update-{prefix}-{}-{seq}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).expect("create sandbox dir");
    dir
}

/// True when an error is ETXTBSY ("text file busy", OS error 26): the target
/// executable was open for writing at exec time. Parallel test threads exec the
/// shared CARGO_BIN_EXE_rune-update-probe inode (and just-stamped fixture
/// copies) concurrently, so a spawn can transiently observe the inode busy.
pub fn is_text_busy(err: &std::io::Error) -> bool {
    // ExecutableFileBusy is the portable kind; the raw-26 check (ETXTBSY on
    // Unix) is a belt-and-braces fallback, restricted to Unix where 26 means it.
    err.kind() == std::io::ErrorKind::ExecutableFileBusy
        || (cfg!(unix) && err.raw_os_error() == Some(26))
}

/// Runs op, retrying only when it fails with ETXTBSY, with bounded backoff
/// (2 ms doubling to a 20 ms cap, ~1 s worst case). Every other error is
/// returned immediately. op must build a fresh command per call so a retry
/// re-attempts the spawn from scratch.
pub fn retry_on_text_busy<T>(mut op: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut delay = std::time::Duration::from_millis(2);
    let mut attempt = 0;
    loop {
        attempt += 1;
        match op() {
            Ok(value) => return Ok(value),
            Err(err) if is_text_busy(&err) && attempt < 50 => {
                std::thread::sleep(delay);
                delay = (delay * 2).min(std::time::Duration::from_millis(20));
            }
            Err(err) => return Err(err),
        }
    }
}
