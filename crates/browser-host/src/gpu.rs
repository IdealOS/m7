//! The GPU's memory: how much this process holds, and giving back what closed
//! pages leave. On a Pi it's the same memory as everything else, but it isn't in
//! any process's resident memory.

use std::time::Duration;

use dpi::PhysicalSize;

use crate::gl::GpuContext;

/// How long after a page closes its GPU memory can be given back ([`trim`]).
pub const TRIM_AFTER: Duration = Duration::from_secs(5);

/// Has the driver free the buffers it keeps for using again. Mesa's (v3d) keeps
/// each for about 2 seconds, but only looks for old ones as another is let go: once
/// the last page has closed, that never happens. So this makes a small context
/// and lets it go.
pub fn trim() {
    drop(GpuContext::new(PhysicalSize::new(16, 16)));
}

/// This process's GPU memory in bytes, from the DRM `fdinfo` of its open files: each
/// client counted once, however many descriptors it has. `None` where there's no
/// /proc (not Linux).
pub fn held() -> Option<u64> {
    let Ok(dir) = std::fs::read_dir("/proc/self/fd") else { return None };
    let mut clients: Vec<(String, u64)> = Vec::new();
    let gpus =
        dir.flatten().filter(|f| std::fs::read_link(f.path()).is_ok_and(|to| to.starts_with("/dev/dri")));
    for fd in gpus {
        let Ok(info) =
            std::fs::read_to_string(std::path::Path::new("/proc/self/fdinfo").join(fd.file_name()))
        else {
            continue;
        };
        if let Some(client) = drm_client(&info)
            && !clients.iter().any(|(id, _)| *id == client.0)
        {
            clients.push(client);
        }
    }
    Some(clients.iter().map(|(_, bytes)| bytes).sum())
}

/// A DRM client's id and all its buffers in bytes, from one `fdinfo`: the lines
/// `drm-total-<region>: N [KiB|MiB]` (Documentation/gpu/drm-usage-stats.rst).
fn drm_client(info: &str) -> Option<(String, u64)> {
    let mut id = None;
    let mut bytes = 0;
    for line in info.lines() {
        let Some((key, value)) = line.split_once(':') else { continue };
        if key == "drm-client-id" {
            id = Some(value.trim().to_owned());
        } else if key.starts_with("drm-total-") && !key.starts_with("drm-total-cycles-") {
            let mut words = value.split_whitespace();
            let n: u64 = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
            bytes += match words.next() {
                Some("KiB") => n << 10,
                Some("MiB") => n << 20,
                _ => n,
            };
        }
    }
    Some((id?, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gpu_clients_buffers_are_added_up() {
        let info = "pos:\t0\ndrm-driver:\tv3d\ndrm-client-id:\t12\ndrm-total-memory:\t2 MiB\n\
                    drm-shared-memory:\t1 MiB\ndrm-total-cma:\t512 KiB\ndrm-total-cycles-bin:\t99\n";
        assert_eq!(drm_client(info), Some(("12".into(), 2560 << 10)));
        assert_eq!(drm_client("pos:\t0\nflags:\t02\n"), None, "not a GPU's");
    }
}
