//! On-demand lightweight system monitor (CPU %, RAM %, network ↓/↑ speed).
//!
//! Designed for zero idle overhead: callers only invoke `sample()` while the
//! monitor view or Controls dashboard is actively visible.

use std::time::Instant;
use windows::Win32::{
    Foundation::FILETIME,
    NetworkManagement::{
        IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2},
        Ndis::IfOperStatusUp,
    },
    System::{
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::GetSystemTimes,
    },
};

const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
const IF_TYPE_TUNNEL: u32 = 131;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SystemMonitorSnapshot {
    pub cpu_percent: f32,
    pub ram_percent: f32,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
    pub net_down_bps: u64,
    pub net_up_bps: u64,
    pub valid: bool,
}

#[derive(Debug, Default)]
pub struct SystemMonitorSampler {
    prev_cpu: Option<(u64, u64, u64)>,
    prev_net: Option<(u64, u64, Instant)>,
}

impl SystemMonitorSampler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Clear delta baselines when pausing sampling so the next sample does not
    /// average over an arbitrary idle gap.
    pub fn reset(&mut self) {
        self.prev_cpu = None;
        self.prev_net = None;
    }

    pub fn sample(&mut self) -> SystemMonitorSnapshot {
        let now = Instant::now();
        let (ram_percent, ram_used_gb, ram_total_gb) = query_memory();

        let cpu_percent = if let Some(cur) = query_cpu_times() {
            let pct = self
                .prev_cpu
                .map(|prev| compute_cpu_percent(prev, cur))
                .unwrap_or(0.0);
            self.prev_cpu = Some(cur);
            pct
        } else {
            0.0
        };

        let (net_down_bps, net_up_bps) = if let Some((rx, tx)) = query_network_bytes() {
            let speeds = self
                .prev_net
                .map(|(prx, ptx, pat)| {
                    let dt = now.saturating_duration_since(pat).as_secs_f64();
                    if dt >= 0.15 {
                        let drx = rx.saturating_sub(prx) as f64 / dt;
                        let dtx = tx.saturating_sub(ptx) as f64 / dt;
                        (drx.round() as u64, dtx.round() as u64)
                    } else {
                        (0, 0)
                    }
                })
                .unwrap_or((0, 0));
            self.prev_net = Some((rx, tx, now));
            speeds
        } else {
            (0, 0)
        };

        SystemMonitorSnapshot {
            cpu_percent,
            ram_percent,
            ram_used_gb,
            ram_total_gb,
            net_down_bps,
            net_up_bps,
            valid: true,
        }
    }
}

pub fn format_speed_compact(bps: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let v = bps as f64;
    if v >= GB {
        format!("{:.1}G", v / GB)
    } else if v >= 10.0 * MB {
        format!("{:.0}M", v / MB)
    } else if v >= MB {
        format!("{:.1}M", v / MB)
    } else if v >= 10.0 * KB {
        format!("{:.0}K", v / KB)
    } else if v >= KB {
        format!("{:.1}K", v / KB)
    } else if bps == 0 {
        "0K".to_string()
    } else {
        format!("{bps}B")
    }
}

pub fn format_bytes_short(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let v = bytes as f64;
    if v >= GB {
        format!("{:.2} GB", v / GB)
    } else if v >= MB {
        format!("{:.1} MB", v / MB)
    } else if v >= KB {
        format!("{:.0} KB", v / KB)
    } else {
        format!("{bytes} B")
    }
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn query_cpu_times() -> Option<(u64, u64, u64)> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).ok()? };
    Some((
        filetime_to_u64(idle),
        filetime_to_u64(kernel),
        filetime_to_u64(user),
    ))
}

fn compute_cpu_percent(prev: (u64, u64, u64), cur: (u64, u64, u64)) -> f32 {
    let idle = cur.0.saturating_sub(prev.0);
    let kernel = cur.1.saturating_sub(prev.1);
    let user = cur.2.saturating_sub(prev.2);
    let total = kernel.saturating_add(user);
    if total == 0 {
        return 0.0;
    }
    let busy = total.saturating_sub(idle);
    ((busy as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32
}

fn query_memory() -> (f32, f32, f32) {
    let mut mem = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut mem) }.is_err() || mem.ullTotalPhys == 0 {
        return (0.0, 0.0, 0.0);
    }
    let total = mem.ullTotalPhys as f64;
    let avail = mem.ullAvailPhys as f64;
    let used = (total - avail).max(0.0);
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let pct = ((used / total) * 100.0).clamp(0.0, 100.0) as f32;
    (pct, (used / GIB) as f32, (total / GIB) as f32)
}

fn query_network_bytes() -> Option<(u64, u64)> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    unsafe {
        if GetIfTable2(&mut table).is_err() || table.is_null() {
            return None;
        }
        let num = (*table).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), num);
        let mut rx_total = 0u64;
        let mut tx_total = 0u64;
        for row in rows {
            if row.OperStatus != IfOperStatusUp {
                continue;
            }
            if row.Type == IF_TYPE_SOFTWARE_LOOPBACK || row.Type == IF_TYPE_TUNNEL {
                continue;
            }
            // Bit 0: HardwareInterface, Bit 1: FilterInterface.
            // Counting non-filter hardware interfaces avoids double-counting
            // NDIS filter stacks and virtual TUN overlays.
            let flags = row.InterfaceAndOperStatusFlags._bitfield;
            let is_hardware = (flags & 0x01) != 0;
            let is_filter = (flags & 0x02) != 0;
            if !is_hardware || is_filter {
                continue;
            }
            rx_total = rx_total.saturating_add(row.InOctets);
            tx_total = tx_total.saturating_add(row.OutOctets);
        }
        FreeMibTable(table.cast());
        Some((rx_total, tx_total))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_percent_computes_busy_ratio() {
        assert!((compute_cpu_percent((100, 200, 100), (150, 300, 200)) - 75.0).abs() < 0.01);
        assert_eq!(compute_cpu_percent((10, 10, 10), (10, 10, 10)), 0.0);
    }

    #[test]
    fn formats_compact_speeds_and_bytes() {
        assert_eq!(format_speed_compact(0), "0K");
        assert_eq!(format_speed_compact(512), "512B");
        assert_eq!(format_speed_compact(2560), "2.5K");
        assert_eq!(format_speed_compact(120 * 1024), "120K");
        assert_eq!(format_speed_compact(3 * 1024 * 1024 + 512 * 1024), "3.5M");
        assert_eq!(format_bytes_short(15 * 1024 * 1024), "15.0 MB");
    }

    #[test]
    fn sampler_reads_live_memory_and_net_without_panic() {
        let mut s = SystemMonitorSampler::new();
        let snap = s.sample();
        assert!(snap.valid);
        assert!(snap.ram_total_gb > 0.0);
    }
}
