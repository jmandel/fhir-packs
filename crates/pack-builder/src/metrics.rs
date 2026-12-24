//! Process CPU and peak RSS metrics (100% pure Rust via getrusage + /proc/self/status).

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct ResourceUsage {
    pub elapsed_ms: f64,
    pub user_cpu_ms: f64,
    pub sys_cpu_ms: f64,
    pub total_cpu_ms: f64,
    pub peak_rss_kib: u64,
    pub peak_rss_mib: f64,
    pub current_rss_kib: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct CpuSnapshot {
    pub user_us: u64,
    pub sys_us: u64,
}

pub fn cpu_snapshot() -> CpuSnapshot {
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 {
            let user_us = (usage.ru_utime.tv_sec as u64)
                .saturating_mul(1_000_000)
                .saturating_add(usage.ru_utime.tv_usec as u64);
            let sys_us = (usage.ru_stime.tv_sec as u64)
                .saturating_mul(1_000_000)
                .saturating_add(usage.ru_stime.tv_usec as u64);
            CpuSnapshot { user_us, sys_us }
        } else {
            CpuSnapshot {
                user_us: 0,
                sys_us: 0,
            }
        }
    }
}

pub fn peak_and_current_rss_kib() -> (u64, u64) {
    let mut vm_hwm = 0u64;
    let mut vm_rss = 0u64;
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmHWM:") {
                vm_hwm = parse_kib(rest);
            } else if let Some(rest) = line.strip_prefix("VmRSS:") {
                vm_rss = parse_kib(rest);
            }
        }
    }

    if vm_hwm > 0 {
        // `/proc/self/status` VmHWM tracks the true per-exec mm_struct peak RSS on Linux,
        // avoiding fork-inherited parent RSS in `getrusage(RUSAGE_SELF).ru_maxrss`.
        return (vm_hwm, vm_rss);
    }

    let mut ru_maxrss_kib = 0u64;
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 && usage.ru_maxrss > 0 {
            ru_maxrss_kib = usage.ru_maxrss as u64;
        }
    }
    (ru_maxrss_kib, vm_rss)
}

fn parse_kib(s: &str) -> u64 {
    s.split_whitespace()
        .next()
        .and_then(|tok| tok.parse::<u64>().ok())
        .unwrap_or(0)
}

pub fn summarize_usage(elapsed_ms: f64, start_cpu: CpuSnapshot) -> ResourceUsage {
    let end_cpu = cpu_snapshot();
    let user_ms = (end_cpu.user_us.saturating_sub(start_cpu.user_us)) as f64 / 1000.0;
    let sys_ms = (end_cpu.sys_us.saturating_sub(start_cpu.sys_us)) as f64 / 1000.0;
    let (peak_rss_kib, current_rss_kib) = peak_and_current_rss_kib();
    ResourceUsage {
        elapsed_ms: (elapsed_ms * 100.0).round() / 100.0,
        user_cpu_ms: (user_ms * 100.0).round() / 100.0,
        sys_cpu_ms: (sys_ms * 100.0).round() / 100.0,
        total_cpu_ms: ((user_ms + sys_ms) * 100.0).round() / 100.0,
        peak_rss_kib,
        peak_rss_mib: ((peak_rss_kib as f64 / 1024.0) * 100.0).round() / 100.0,
        current_rss_kib,
    }
}
