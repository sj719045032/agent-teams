use crate::scheduler::{DEFAULT_MAX_GLOBAL_CONCURRENT, MAX_CONCURRENCY, MIN_CONCURRENCY};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// Detected local hardware capabilities and recommended worker concurrency bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemProfile {
    pub logical_cpus: usize,
    pub total_memory_bytes: u64,
    pub total_memory_gb: u64,
    pub recommended_max_concurrent_workers: usize,
    pub min_concurrency: usize,
    pub max_concurrency: usize,
}

static CACHED_PROFILE: OnceLock<SystemProfile> = OnceLock::new();

impl SystemProfile {
    /// Returns the process-cached hardware profile detected from the local host.
    pub fn current() -> Self {
        *CACHED_PROFILE.get_or_init(Self::detect)
    }

    /// Probes the local host CPU core count and total physical RAM.
    pub fn detect() -> Self {
        let logical_cpus = detect_logical_cpus();
        let total_memory_bytes = detect_total_memory_bytes();
        Self::from_hardware(logical_cpus, total_memory_bytes)
    }

    /// Pure constructor from raw hardware readings (deterministic for unit tests).
    pub fn from_hardware(logical_cpus: usize, total_memory_bytes: u64) -> Self {
        let total_memory_gb = bytes_to_rounded_gib(total_memory_bytes);
        let recommended_max_concurrent_workers =
            compute_recommended_concurrency(logical_cpus, total_memory_bytes);
        Self {
            logical_cpus,
            total_memory_bytes,
            total_memory_gb,
            recommended_max_concurrent_workers,
            min_concurrency: MIN_CONCURRENCY,
            max_concurrency: MAX_CONCURRENCY,
        }
    }
}

/// Converts raw bytes to nearest whole GiB (`0` when unknown).
pub fn bytes_to_rounded_gib(bytes: u64) -> u64 {
    if bytes == 0 {
        return 0;
    }
    const HALF_GIB: u64 = 1u64 << 29;
    const ONE_GIB: u64 = 1u64 << 30;
    bytes.saturating_add(HALF_GIB) / ONE_GIB
}

/// Computes the recommended default `max_concurrent_workers` (4..=12) from physical RAM
/// and logical CPU count.
///
/// Memory is the primary constraint because idle/streaming CLI workers hold ~150–400 MB RSS
/// and concurrent build/test bursts in isolated worktrees spike RAM quickly; logical CPU count
/// caps recommendations on low-core VMs. The ceiling stays at 12 to avoid saturating upstream
/// LLM provider RPM / concurrent-stream rate limits by default.
pub fn compute_recommended_concurrency(logical_cpus: usize, total_memory_bytes: u64) -> usize {
    if total_memory_bytes == 0 {
        if logical_cpus == 0 {
            return DEFAULT_MAX_GLOBAL_CONCURRENT.clamp(MIN_CONCURRENCY, MAX_CONCURRENCY);
        }
        return logical_cpus
            .div_ceil(2)
            .clamp(4, 12)
            .clamp(MIN_CONCURRENCY, MAX_CONCURRENCY);
    }

    let gib = bytes_to_rounded_gib(total_memory_bytes);
    let mem_tier: usize = if gib < 16 {
        4
    } else if gib < 24 {
        6
    } else if gib < 48 {
        8
    } else if gib < 64 {
        10
    } else {
        12
    };

    let cpu_cap: usize = if logical_cpus == 0 {
        mem_tier
    } else {
        logical_cpus.clamp(4, 12)
    };

    mem_tier
        .min(cpu_cap)
        .clamp(MIN_CONCURRENCY, MAX_CONCURRENCY)
}

fn detect_logical_cpus() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(0)
}

#[cfg(target_os = "macos")]
fn detect_total_memory_bytes() -> u64 {
    let mut mem: u64 = 0;
    let mut len = std::mem::size_of::<u64>();
    let name = b"hw.memsize\0";
    let rc = unsafe {
        libc::sysctlbyname(
            name.as_ptr() as *const libc::c_char,
            (&mut mem as *mut u64).cast::<libc::c_void>(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc == 0 && len == std::mem::size_of::<u64>() {
        mem
    } else {
        0
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn detect_total_memory_bytes() -> u64 {
    let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) };
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if pages > 0 && page_size > 0 {
        (pages as u64).saturating_mul(page_size as u64)
    } else {
        0
    }
}

#[cfg(not(unix))]
fn detect_total_memory_bytes() -> u64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1u64 << 30;

    #[test]
    fn test_compute_recommended_concurrency_tiers() {
        // 8GB machines -> 4
        assert_eq!(compute_recommended_concurrency(8, 8 * GIB), 4);
        assert_eq!(compute_recommended_concurrency(4, 12 * GIB), 4);

        // 16GB machines -> 6 (capped by low CPU count)
        assert_eq!(compute_recommended_concurrency(8, 16 * GIB), 6);
        assert_eq!(compute_recommended_concurrency(10, 16 * GIB), 6);
        assert_eq!(compute_recommended_concurrency(4, 16 * GIB), 4);

        // 24GB / 32GB / 36GB machines -> 8 (matches MAX_MEMBERS_PER_TEAM = 8)
        assert_eq!(compute_recommended_concurrency(8, 24 * GIB), 8);
        assert_eq!(compute_recommended_concurrency(10, 32 * GIB), 8);
        assert_eq!(compute_recommended_concurrency(12, 36 * GIB), 8);
        // Low-core VM with lots of RAM is still bounded by CPU cores
        assert_eq!(compute_recommended_concurrency(4, 32 * GIB), 4);

        // 48GB machines -> 10
        assert_eq!(compute_recommended_concurrency(12, 48 * GIB), 10);
        assert_eq!(compute_recommended_concurrency(14, 48 * GIB), 10);

        // 64GB+ machines -> 12
        assert_eq!(compute_recommended_concurrency(14, 64 * GIB), 12);
        assert_eq!(compute_recommended_concurrency(16, 128 * GIB), 12);
        assert_eq!(compute_recommended_concurrency(24, 192 * GIB), 12);
    }

    #[test]
    fn test_compute_recommended_concurrency_fallbacks() {
        assert_eq!(
            compute_recommended_concurrency(0, 0),
            DEFAULT_MAX_GLOBAL_CONCURRENT
        );
        assert_eq!(compute_recommended_concurrency(8, 0), 4);
        assert_eq!(compute_recommended_concurrency(12, 0), 6);
        assert_eq!(compute_recommended_concurrency(16, 0), 8);
        assert_eq!(compute_recommended_concurrency(32, 0), 12);
        assert_eq!(compute_recommended_concurrency(0, 32 * GIB), 8);
    }

    #[test]
    fn test_detect_current_system_profile_sanity() {
        let p = SystemProfile::current();
        assert!(p.logical_cpus >= 1);
        assert!(p.recommended_max_concurrent_workers >= MIN_CONCURRENCY);
        assert!(p.recommended_max_concurrent_workers <= MAX_CONCURRENCY);
        assert_eq!(p.min_concurrency, MIN_CONCURRENCY);
        assert_eq!(p.max_concurrency, MAX_CONCURRENCY);
        #[cfg(target_os = "macos")]
        {
            assert!(p.total_memory_bytes > 0);
            assert!(p.total_memory_gb >= 1);
        }
    }
}
