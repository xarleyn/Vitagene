//! Process working-set sampling (steady and peak RSS).
//!
//! * Windows: `GetProcessMemoryInfo` (`WorkingSetSize`, `PeakWorkingSetSize`).
//! * Linux: `/proc/self/status` (`VmRSS`, `VmHWM`).
//! * Other platforms: `None` (reported as null in JSON).

/// One memory sample in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemorySample {
    /// Current steady working set / resident set.
    pub steady_bytes: u64,
    /// Kernel-maintained peak working set / high-water mark.
    pub peak_bytes: u64,
    /// Human-readable method description recorded in the report.
    pub method: &'static str,
    /// True when the platform implementation is available.
    pub available: bool,
}

/// Take one memory sample of the current process.
pub fn sample() -> Option<MemorySample> {
    platform::sample()
}

#[cfg(windows)]
mod platform {
    use super::MemorySample;
    use std::ffi::c_void;

    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
    }

    #[link(name = "psapi")]
    unsafe extern "system" {
        fn GetProcessMemoryInfo(
            process: *mut c_void,
            counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }

    pub fn sample() -> Option<MemorySample> {
        let mut counters = ProcessMemoryCounters {
            cb: 0,
            page_fault_count: 0,
            peak_working_set_size: 0,
            working_set_size: 0,
            quota_peak_paged_pool_usage: 0,
            quota_paged_pool_usage: 0,
            quota_peak_non_paged_pool_usage: 0,
            quota_non_paged_pool_usage: 0,
            pagefile_usage: 0,
            peak_pagefile_usage: 0,
        };
        counters.cb = std::mem::size_of::<ProcessMemoryCounters>() as u32;
        // SAFETY: both calls are the documented Win32 signatures; the pointers
        // are valid for the duration of the call and `counters` is properly
        // sized/initialized with `cb` set.
        let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
        if ok == 0 {
            return None;
        }
        Some(MemorySample {
            steady_bytes: counters.working_set_size as u64,
            peak_bytes: counters.peak_working_set_size as u64,
            method: "Windows GetProcessMemoryInfo: WorkingSetSize (steady), PeakWorkingSetSize (kernel peak)",
            available: true,
        })
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::MemorySample;

    fn parse_kb(status: &str, key: &str) -> Option<u64> {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix(key) {
                let value = rest.split_whitespace().next()?.parse::<u64>().ok()?;
                return Some(value * 1024);
            }
        }
        None
    }

    pub fn sample() -> Option<MemorySample> {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let steady = parse_kb(&status, "VmRSS:")?;
        let peak = parse_kb(&status, "VmHWM:").unwrap_or(steady);
        Some(MemorySample {
            steady_bytes: steady,
            peak_bytes: peak,
            method: "/proc/self/status: VmRSS (steady), VmHWM (peak)",
            available: true,
        })
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use super::MemorySample;

    pub fn sample() -> Option<MemorySample> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_is_consistent_when_available() {
        if let Some(sample) = sample() {
            assert!(sample.available);
            assert!(sample.peak_bytes >= sample.steady_bytes);
            assert!(!sample.method.is_empty());
        }
    }
}
