use anyhow::{Result, anyhow};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PdhAddEnglishCounterW, PdhCloseQuery,
    PdhCollectQueryData, PdhGetFormattedCounterValue, PdhOpenQueryW,
};
use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::core::w;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemMetrics {
    pub ts: DateTime<Utc>,
    pub commit_bytes: u64,
    pub commit_limit_bytes: u64,
    pub phys_total_bytes: u64,
    pub phys_avail_bytes: u64,
    pub pagefile_bytes: u64,
    pub page_reads_per_sec: f64,
    pub c_free_bytes: u64,
    pub c_total_bytes: u64,
    pub nonpaged_pool_bytes: u64,
}

impl SystemMetrics {
    pub fn commit_pct(&self) -> f64 {
        if self.commit_limit_bytes == 0 {
            return 0.0;
        }
        self.commit_bytes as f64 / self.commit_limit_bytes as f64 * 100.0
    }
}

pub struct Sampler {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

impl Sampler {
    pub fn new() -> Result<Sampler> {
        unsafe {
            let mut query = PDH_HQUERY::default();
            let r = PdhOpenQueryW(None, 0, &mut query);
            if r != 0 {
                return Err(anyhow!("PdhOpenQueryW falhou: {r:#x}"));
            }
            let mut counter = PDH_HCOUNTER::default();
            let r = PdhAddEnglishCounterW(query, w!("\\Memory\\Page Reads/sec"), 0, &mut counter);
            if r != 0 {
                PdhCloseQuery(query);
                return Err(anyhow!("PdhAddEnglishCounterW falhou: {r:#x}"));
            }
            PdhCollectQueryData(query);
            Ok(Sampler { query, counter })
        }
    }

    fn page_reads(&self) -> f64 {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return 0.0;
            }
            let mut value = PDH_FMT_COUNTERVALUE::default();
            let r = PdhGetFormattedCounterValue(self.counter, PDH_FMT_DOUBLE, None, &mut value);
            if r != 0 || value.CStatus != 0 {
                return 0.0;
            }
            value.Anonymous.doubleValue.max(0.0)
        }
    }

    pub fn sample(&mut self) -> Result<SystemMetrics> {
        let mut info = PERFORMANCE_INFORMATION::default();
        unsafe {
            GetPerformanceInfo(&mut info, std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32)?;
        }
        let page = info.PageSize as u64;
        let phys_total = info.PhysicalTotal as u64 * page;
        let commit_limit = info.CommitLimit as u64 * page;

        let mut free = 0u64;
        let mut total = 0u64;
        unsafe {
            GetDiskFreeSpaceExW(w!("C:\\"), Some(&mut free), Some(&mut total), None)?;
        }

        Ok(SystemMetrics {
            ts: Utc::now(),
            commit_bytes: info.CommitTotal as u64 * page,
            commit_limit_bytes: commit_limit,
            phys_total_bytes: phys_total,
            phys_avail_bytes: info.PhysicalAvailable as u64 * page,
            pagefile_bytes: commit_limit.saturating_sub(phys_total),
            page_reads_per_sec: self.page_reads(),
            c_free_bytes: free,
            c_total_bytes: total,
            nonpaged_pool_bytes: info.KernelNonpaged as u64 * page,
        })
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}

pub struct MetricsRing {
    cap: usize,
    items: VecDeque<SystemMetrics>,
}

impl MetricsRing {
    pub const SIX_HOURS_AT_5S: usize = 4320;
    pub const DAY_AT_1MIN: usize = 1440;

    pub fn new(cap: usize) -> Self {
        MetricsRing { cap, items: VecDeque::with_capacity(cap.min(8192)) }
    }

    pub fn push(&mut self, m: SystemMetrics) {
        if self.cap == 0 {
            return;
        }
        while self.items.len() >= self.cap {
            self.items.pop_front();
        }
        self.items.push_back(m);
    }

    pub fn iter(&self) -> impl Iterator<Item = &SystemMetrics> {
        self.items.iter()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

pub fn commit_limit_shrink(ring: &MetricsRing, now: DateTime<Utc>, window: Duration) -> u64 {
    let Some(current) = ring.items.back().map(|m| m.commit_limit_bytes) else {
        return 0;
    };
    let since = now - window;
    ring.iter()
        .filter(|m| m.ts >= since)
        .map(|m| m.commit_limit_bytes)
        .max()
        .unwrap_or(current)
        .saturating_sub(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    fn m(ts: DateTime<Utc>, commit: u64, limit: u64) -> SystemMetrics {
        SystemMetrics {
            ts,
            commit_bytes: commit,
            commit_limit_bytes: limit,
            phys_total_bytes: 0,
            phys_avail_bytes: 0,
            pagefile_bytes: 0,
            page_reads_per_sec: 0.0,
            c_free_bytes: 0,
            c_total_bytes: 0,
            nonpaged_pool_bytes: 0,
        }
    }

    #[test]
    fn sample_is_plausible() {
        let mut s = Sampler::new().unwrap();
        s.sample().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let x = s.sample().unwrap();
        assert!(x.commit_limit_bytes > x.commit_bytes && x.commit_bytes > 0);
        assert!(x.phys_total_bytes > 8 * GIB);
        assert!(x.c_total_bytes > x.c_free_bytes && x.c_free_bytes > 0);
        assert!(x.page_reads_per_sec >= 0.0);
    }

    #[test]
    fn commit_pct_math() {
        let x = m(Utc::now(), 54 * GIB, 60 * GIB);
        assert_eq!(x.commit_pct(), 90.0);
    }

    #[test]
    fn ring_caps_size() {
        let mut r = MetricsRing::new(3);
        for i in 0..5u64 {
            r.push(m(Utc::now(), i, 10));
        }
        assert_eq!(r.len(), 3);
        let v: Vec<u64> = r.iter().map(|x| x.commit_bytes).collect();
        assert_eq!(v, vec![2, 3, 4]);
    }

    #[test]
    fn shrink_detects_drop() {
        let now = Utc::now();
        let mut r = MetricsRing::new(10);
        r.push(m(now - Duration::hours(2), 0, 64 * GIB));
        r.push(m(now - Duration::hours(1), 0, 58 * GIB));
        assert_eq!(commit_limit_shrink(&r, now, Duration::hours(24)), 6 * GIB);

        let mut old = MetricsRing::new(10);
        old.push(m(now - Duration::hours(30), 0, 64 * GIB));
        old.push(m(now - Duration::hours(1), 0, 58 * GIB));
        assert_eq!(commit_limit_shrink(&old, now, Duration::hours(24)), 0);
    }
}
