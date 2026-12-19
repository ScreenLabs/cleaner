use crate::procs::query_handle;
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::fmt;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE};
use windows::core::{BOOL, PWSTR};

const ERROR_INVALID_PARAMETER: i32 = 87;
const STILL_ACTIVE: u32 = 259;
const CLOSE_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum KillError {
    Mudou,
    NaoExiste,
    Negado,
    Preso,
}

impl fmt::Display for KillError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            KillError::Mudou => "o processo mudou desde a leitura; nada foi encerrado",
            KillError::NaoExiste => "o processo não existe mais",
            KillError::Negado => "o Windows negou o acesso ao processo",
            KillError::Preso => "preso no Windows — só reiniciando libera",
        })
    }
}

impl std::error::Error for KillError {}

#[derive(Debug, Clone, Serialize)]
pub struct CloseResult {
    pub closed: Vec<u32>,
    pub survivors: Vec<u32>,
    pub mudaram: Vec<u32>,
}

struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn image_name(handle: HANDLE) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).ok()?;
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    path.rsplit('\\').next().map(str::to_string)
}

fn open_error(e: &windows::core::Error) -> KillError {
    if e.code().0 & 0xFFFF == ERROR_INVALID_PARAMETER {
        KillError::NaoExiste
    } else {
        KillError::Negado
    }
}

fn exited(handle: &Owned) -> bool {
    unsafe { WaitForSingleObject(handle.0, 0) == WAIT_OBJECT_0 }
}

fn same_creation(a: DateTime<Utc>, b: DateTime<Utc>) -> bool {
    (a - b).num_milliseconds().abs() <= 1000
}

fn preso_handle(handle: &Owned, expected_created: DateTime<Utc>) -> bool {
    if exited(handle) {
        return false;
    }
    let mut code = 0u32;
    if unsafe { GetExitCodeProcess(handle.0, &mut code) }.is_err() || code == STILL_ACTIVE {
        return false;
    }
    match unsafe { query_handle(handle.0) } {
        Some((created, _, _)) => same_creation(created, expected_created),
        None => false,
    }
}

pub fn encerrando(pid: u32, expected_created: DateTime<Utc>) -> bool {
    let Ok(handle) =
        (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) })
    else {
        return false;
    };
    preso_handle(&Owned(handle), expected_created)
}

pub fn kill_verified(pid: u32, expected_name: &str, expected_created: DateTime<Utc>) -> Result<u64, KillError> {
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )
    }
    .map_err(|e| open_error(&e))?;
    let handle = Owned(handle);
    if preso_handle(&handle, expected_created) {
        let nome_ok = image_name(handle.0).is_none_or(|n| n.eq_ignore_ascii_case(expected_name));
        return Err(if nome_ok { KillError::Preso } else { KillError::Mudou });
    }
    let Some((created, _, private_bytes)) = (unsafe { query_handle(handle.0) }) else {
        return Err(if exited(&handle) { KillError::NaoExiste } else { KillError::Negado });
    };
    let name = image_name(handle.0).ok_or(KillError::Negado)?;
    if !name.eq_ignore_ascii_case(expected_name) || !same_creation(created, expected_created) {
        return Err(KillError::Mudou);
    }
    unsafe { TerminateProcess(handle.0, 1) }.map_err(|_| KillError::Negado)?;
    if unsafe { WaitForSingleObject(handle.0, 5000) } != WAIT_OBJECT_0 {
        return Err(KillError::Negado);
    }
    Ok(private_bytes)
}

struct Search {
    pids: Vec<u32>,
    windows: Vec<(isize, u32)>,
}

unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let search = unsafe { &mut *(lparam.0 as *mut Search) };
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if search.pids.contains(&pid) {
        search.windows.push((hwnd.0 as isize, pid));
    }
    BOOL(1)
}

fn alive(handle: &Owned) -> bool {
    !exited(handle)
}

pub fn close_app(targets: &[(u32, DateTime<Utc>)]) -> CloseResult {
    let mut result = CloseResult { closed: Vec::new(), survivors: Vec::new(), mudaram: Vec::new() };
    let mut handles: Vec<(u32, Owned)> = Vec::new();
    for &(pid, created) in targets {
        let opened =
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) };
        let handle = match opened {
            Ok(h) => Owned(h),
            Err(e) => {
                match open_error(&e) {
                    KillError::NaoExiste => result.closed.push(pid),
                    _ => result.survivors.push(pid),
                }
                continue;
            }
        };
        match unsafe { query_handle(handle.0) } {
            Some((actual, _, _)) if same_creation(actual, created) => handles.push((pid, handle)),
            Some(_) => result.mudaram.push(pid),
            None if exited(&handle) => result.closed.push(pid),
            None => result.survivors.push(pid),
        }
    }
    let mut search = Search { pids: handles.iter().map(|(p, _)| *p).collect(), windows: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut search as *mut Search as isize));
    }
    let mut posted: Vec<u32> = Vec::new();
    let mut failed: Vec<u32> = Vec::new();
    for (hwnd, pid) in &search.windows {
        let ok = unsafe {
            PostMessageW(Some(HWND(*hwnd as *mut _)), WM_CLOSE, Default::default(), Default::default())
        }
        .is_ok();
        if ok { posted.push(*pid) } else { failed.push(*pid) }
    }
    let post_failed = |pid: &u32| failed.contains(pid) && !posted.contains(pid);
    let deadline = Instant::now() + CLOSE_WAIT;
    loop {
        let any = handles.iter().any(|(pid, h)| !post_failed(pid) && alive(h));
        if !any || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    for (pid, h) in &handles {
        if post_failed(pid) || alive(h) {
            result.survivors.push(*pid);
        } else {
            result.closed.push(*pid);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procs::snapshot;
    use chrono::Duration as Cd;
    use std::process::{Command, Stdio};

    fn is_alive(pid: u32) -> bool {
        snapshot().unwrap().iter().any(|p| p.pid == pid)
    }

    #[test]
    fn kill_refuses_recycled_pid() {
        let mut child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let created = snapshot().unwrap().into_iter().find(|p| p.pid == pid).expect("child missing").created;

        let wrong_time = kill_verified(pid, "PING.EXE", created + Cd::seconds(10));
        assert_eq!(wrong_time, Err(KillError::Mudou));
        let wrong_name = kill_verified(pid, "other.exe", created);
        assert_eq!(wrong_name, Err(KillError::Mudou));
        assert!(is_alive(pid));

        let freed = kill_verified(pid, "ping.exe", created).expect("kill failed");
        assert!(freed > 0);
        assert!(!is_alive(pid));
        let _ = child.wait();
        let after = kill_verified(pid, "PING.EXE", created);
        assert!(matches!(after, Err(KillError::NaoExiste) | Err(KillError::Mudou)));
    }

    #[test]
    fn preso_message_is_distinct() {
        assert_eq!(KillError::Preso.to_string(), "preso no Windows — só reiniciando libera");
        assert_ne!(KillError::Preso.to_string(), KillError::Negado.to_string());
    }

    #[test]
    fn encerrando_false_for_live_process() {
        let mut child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let created = snapshot().unwrap().into_iter().find(|p| p.pid == pid).expect("child missing").created;
        assert!(!encerrando(pid, created));
        assert!(!encerrando(pid, created + Cd::seconds(10)));
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn encerrando_false_for_cleanly_exited_process() {
        let mut child = Command::new("ping").args(["-n", "30", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap();
        let pid = child.id();
        let created = snapshot().unwrap().into_iter().find(|p| p.pid == pid).expect("child missing").created;
        let _ = child.kill();
        let _ = child.wait();
        assert!(!encerrando(pid, created));
    }

    #[test]
    #[ignore]
    fn encerrando_true_for_real_stuck_pid() {
        let pid: u32 = std::env::var("CLEANER_PRESO_PID").expect("CLEANER_PRESO_PID").parse().unwrap();
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) }
            .expect("open");
        let handle = Owned(handle);
        let created = unsafe { query_handle(handle.0) }.expect("query").0;
        assert!(encerrando(pid, created));
        assert!(!encerrando(pid, created + Cd::seconds(10)));
    }

    #[test]
    fn close_app_reports_windowless_survivor() {
        let mut child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let started = Instant::now();
        let created = snapshot().unwrap().into_iter().find(|p| p.pid == pid).expect("child missing").created;
        let r = close_app(&[(pid, created)]);
        assert!(started.elapsed() >= Duration::from_secs(4));
        assert_eq!(r.survivors, vec![pid]);
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn close_app_skips_mismatched_creation() {
        let mut child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let created = snapshot().unwrap().into_iter().find(|p| p.pid == pid).expect("child missing").created;
        let r = close_app(&[(pid, created + Cd::seconds(10))]);
        assert_eq!(r.mudaram, vec![pid]);
        assert!(r.survivors.is_empty() && r.closed.is_empty());
        assert!(is_alive(pid));
        let _ = child.kill();
        let _ = child.wait();
    }
}
