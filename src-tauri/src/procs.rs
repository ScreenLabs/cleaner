use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
    pub exe: String,
    pub cmdline: String,
    pub created: DateTime<Utc>,
    pub cpu_secs: f64,
    pub private_bytes: u64,
    pub session_id: u32,
}

pub struct Snapshotter {
    sys: System,
}

impl Snapshotter {
    pub fn new() -> Result<Self> {
        Ok(Self { sys: System::new()? })
    }

    pub fn snapshot(&mut self) -> Result<Vec<ProcessInfo>> {
        let kind = ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::OnlyIfNotSet)
            .with_exe(UpdateKind::OnlyIfNotSet);
        self.sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
        Ok(self
            .sys
            .processes()
            .iter()
            .filter_map(|(pid, proc_)| {
                let pid = pid.as_u32();
                let (created, cpu_secs, private_bytes) = query(pid)?;
                if !start_matches(proc_.start_time(), created) {
                    return None;
                }
                let mut session_id = 0u32;
                unsafe { ProcessIdToSessionId(pid, &mut session_id).ok()? };
                Some(ProcessInfo {
                    pid,
                    ppid: proc_.parent().map(|p| p.as_u32()).unwrap_or(0),
                    name: proc_.name().to_string_lossy().into_owned(),
                    exe: proc_.exe().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default(),
                    cmdline: proc_
                        .cmd()
                        .iter()
                        .map(|a| a.to_string_lossy())
                        .collect::<Vec<_>>()
                        .join(" "),
                    created,
                    cpu_secs,
                    private_bytes,
                    session_id,
                })
            })
            .collect())
    }
}

pub fn snapshot() -> Result<Vec<ProcessInfo>> {
    Snapshotter::new()?.snapshot()
}

pub fn start_matches(sysinfo_start_secs: u64, created: DateTime<Utc>) -> bool {
    (sysinfo_start_secs as i64 - created.timestamp()).abs() <= 2
}

fn filetime_u64(f: &FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

fn query(pid: u32) -> Option<(DateTime<Utc>, f64, u64)> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let result = query_handle(handle);
        let _ = CloseHandle(handle);
        result
    }
}

pub(crate) unsafe fn query_handle(handle: HANDLE) -> Option<(DateTime<Utc>, f64, u64)> {
    let (mut creation, mut exit, mut kernel, mut user) =
        (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user).ok()? };
    if filetime_u64(&exit) != 0 {
        return None;
    }
    let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
    counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    unsafe {
        GetProcessMemoryInfo(
            handle,
            &mut counters as *mut PROCESS_MEMORY_COUNTERS_EX as *mut PROCESS_MEMORY_COUNTERS,
            counters.cb,
        )
        .ok()?
    };
    let created_100ns = filetime_u64(&creation).checked_sub(EPOCH_DIFF_100NS)?;
    let created = DateTime::from_timestamp(
        (created_100ns / 10_000_000) as i64,
        ((created_100ns % 10_000_000) * 100) as u32,
    )?;
    let cpu_secs = (filetime_u64(&kernel) + filetime_u64(&user)) as f64 / 10_000_000.0;
    Some((created, cpu_secs, counters.PrivateUsage as u64))
}

const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn snapshot_contains_self() {
        let mut burn = 0u64;
        let t = std::time::Instant::now();
        while t.elapsed().as_millis() < 50 {
            burn = burn.wrapping_add(std::hint::black_box(1));
        }
        assert!(burn > 0);
        let me = std::process::id();
        let s = snapshot().unwrap();
        let mine = s.iter().find(|p| p.pid == me).expect("self missing");
        assert!(mine.private_bytes > 0);
        assert!(mine.created <= Utc::now());
        assert!(Utc::now() - mine.created < chrono::Duration::minutes(10));
        assert!(mine.cpu_secs > 0.0);
        assert!(!mine.exe.is_empty());
    }

    #[test]
    fn snapshot_survives_exiting_process() {
        let mut seen: HashMap<u32, DateTime<Utc>> = HashMap::new();
        let mut children = Vec::new();
        for _ in 0..50 {
            let c = std::process::Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
            let id = c.id();
            children.push(c);
            for p in snapshot().unwrap() {
                if p.pid == id {
                    seen.insert(id, p.created);
                }
            }
        }
        for c in children.iter_mut() {
            let _ = c.wait();
        }
        let last = snapshot().unwrap();
        for p in &last {
            if let Some(created) = seen.get(&p.pid) {
                assert_ne!(*created, p.created, "dead pid {} still listed", p.pid);
            }
        }
    }

    #[test]
    fn start_matches_tolerance() {
        let now = Utc::now();
        assert!(start_matches(now.timestamp() as u64, now));
        assert!(start_matches(now.timestamp() as u64 + 2, now));
        assert!(!start_matches(now.timestamp() as u64 + 10, now));
    }
}
