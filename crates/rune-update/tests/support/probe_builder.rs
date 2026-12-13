//! Self-stamping helper that copies `rune-update-probe` and patches its 256-byte `ProbeStampSlot`
//! (`MAGIC = b"RNUPRBE1"`) in memory.

#![forbid(unsafe_code)]
#![allow(dead_code)]

use std::io;
use std::path::{Path, PathBuf};

pub const PROBE_STAMP_LEN: usize = 256;
pub const PROBE_MAGIC: &[u8; 8] = b"RNUPRBE1";

/// Parameters stamped into a copied `rune-update-probe` binary.
#[derive(Clone, Debug)]
pub struct ProbeSpec<'a> {
    pub app: &'a str,
    pub version: &'a str,
    pub channel: &'a str,
    pub mode: &'a str,
    pub extra_u64: u64,
}

impl<'a> Default for ProbeSpec<'a> {
    fn default() -> Self {
        Self {
            app: "rune-probe",
            version: "1.0.0",
            channel: "dev",
            mode: "happy",
            extra_u64: 0,
        }
    }
}

/// Copies `source_bin` to `dest_bin`, locates the unique `RNUPRBE1` 256-byte slot, patches
/// `app`, `version`, `channel`, `mode`, and `extra_u64`, and preserves executable permissions.
/// Publication is atomic (sibling temp + rename): an existing dest inode is
/// replaced, not written through, so a symlink or hardlink at dest is replaced
/// rather than followed.
pub fn stamp_probe_binary(
    source_bin: &Path,
    dest_bin: &Path,
    spec: &ProbeSpec<'_>,
) -> io::Result<PathBuf> {
    let mut bytes = std::fs::read(source_bin)?;
    patch_stamp_in_place(&mut bytes, spec)?;
    if let Some(parent) = dest_bin.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Publish atomically via a unique sibling temp + rename: the destination
    // path is never observed open for writing, so spawning it from a parallel
    // test cannot fail with ETXTBSY, and a failed stamp leaves no truncated
    // binary at the destination.
    let tmp_bin = sibling_temp_path(dest_bin);
    let publish = (|| -> io::Result<()> {
        std::fs::write(&tmp_bin, &bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut perms = std::fs::metadata(&tmp_bin)?.permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&tmp_bin, perms)?;
        }
        #[cfg(target_os = "macos")]
        {
            let status = std::process::Command::new("/usr/bin/codesign")
                .args(["--force", "--sign", "-"])
                .arg(&tmp_bin)
                .status()?;
            if !status.success() {
                return Err(io::Error::other(format!(
                    "codesign ad-hoc re-sign failed for {} with status {status}",
                    tmp_bin.display()
                )));
            }
        }
        std::fs::rename(&tmp_bin, dest_bin)
    })();
    if publish.is_err() {
        std::fs::remove_file(&tmp_bin).ok();
    }
    publish?;
    Ok(dest_bin.to_path_buf())
}

fn sibling_temp_path(dest_bin: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut name = dest_bin
        .file_name()
        .map(|n| n.to_owned())
        .unwrap_or_else(|| std::ffi::OsString::from("rune-update-probe"));
    name.push(format!(".tmp-{}-{seq}", std::process::id()));
    dest_bin.with_file_name(name)
}

/// Patches the 256-byte ProbeStampSlot inside image in place.
pub fn patch_stamp_in_place(image: &mut [u8], spec: &ProbeSpec<'_>) -> io::Result<()> {
    let pos = find_magic(image).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "ProbeStampSlot magic RNUPRBE1 not found in probe binary",
        )
    })?;
    if pos + PROBE_STAMP_LEN > image.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ProbeStampSlot extends past end of binary",
        ));
    }
    let slot = &mut image[pos..pos + PROBE_STAMP_LEN];
    slot[8..256].fill(0);
    write_field(&mut slot[8..40], spec.app)?;
    write_field(&mut slot[40..104], spec.version)?;
    write_field(&mut slot[104..136], spec.channel)?;
    write_field(&mut slot[136..232], spec.mode)?;
    slot[232..240].copy_from_slice(&spec.extra_u64.to_le_bytes());
    Ok(())
}

fn find_magic(haystack: &[u8]) -> Option<usize> {
    haystack
        .windows(PROBE_MAGIC.len())
        .position(|w| w == PROBE_MAGIC)
}

fn write_field(dst: &mut [u8], value: &str) -> io::Result<()> {
    let bytes = value.as_bytes();
    if bytes.len() >= dst.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("stamp field too long ({} >= {})", bytes.len(), dst.len()),
        ));
    }
    dst[..bytes.len()].copy_from_slice(bytes);
    dst[bytes.len()] = 0;
    Ok(())
}
