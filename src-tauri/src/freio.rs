use crate::classify::{Kind, classify};
use crate::procs::{ProcessInfo, query_handle};
use chrono::{DateTime, Utc};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, GetPriorityClass, GetProcessAffinityMask, IDLE_PRIORITY_CLASS, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, SetPriorityClass, SetProcessAffinityMask,
};

const COMPILADORES: [&str; 2] = ["rustc.exe", "cargo.exe"];

pub fn alvo(p: &ProcessInfo, never_touch: &[String]) -> bool {
    if p.session_id == 0 || never_touch.iter().any(|n| n.eq_ignore_ascii_case(&p.name)) {
        return false;
    }
    matches!(classify(p), Kind::GradleDaemon | Kind::KotlinDaemon | Kind::GradleWorker)
        || COMPILADORES.iter().any(|n| n.eq_ignore_ascii_case(&p.name))
}

pub fn mascara(sistema: usize, livres: u32) -> Option<usize> {
    let mut m = sistema;
    for _ in 0..livres {
        if m == 0 {
            return None;
        }
        m &= m - 1;
    }
    (m != 0).then_some(m)
}

struct Dono(HANDLE);

impl Drop for Dono {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub fn aplicar(pid: u32, created: DateTime<Utc>, livres: u32) -> Result<bool, String> {
    let h = unsafe { OpenProcess(PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        .map_err(|e| e.to_string())?;
    let h = Dono(h);
    let (criado, _, _) = unsafe { query_handle(h.0) }.ok_or("o processo já terminou")?;
    if (criado - created).num_milliseconds().abs() > 1000 {
        return Err("o processo mudou desde a leitura".into());
    }
    let mut mudou = false;
    let classe = unsafe { GetPriorityClass(h.0) };
    if classe != 0 && classe != IDLE_PRIORITY_CLASS.0 && classe != BELOW_NORMAL_PRIORITY_CLASS.0 {
        unsafe { SetPriorityClass(h.0, BELOW_NORMAL_PRIORITY_CLASS) }.map_err(|e| e.to_string())?;
        mudou = true;
    }
    let (mut atual, mut sistema) = (0usize, 0usize);
    unsafe { GetProcessAffinityMask(h.0, &mut atual, &mut sistema) }.map_err(|e| e.to_string())?;
    if let Some(m) = mascara(sistema, livres) {
        let nova = atual & m;
        if nova != 0 && nova != atual {
            unsafe { SetProcessAffinityMask(h.0, nova) }.map_err(|e| e.to_string())?;
            mudou = true;
        }
    }
    Ok(mudou)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Threading::NORMAL_PRIORITY_CLASS;

    fn p(name: &str, cmd: &str, session: u32) -> ProcessInfo {
        ProcessInfo {
            pid: 1,
            ppid: 0,
            name: name.into(),
            exe: String::new(),
            cmdline: cmd.into(),
            created: Utc::now(),
            cpu_secs: 0.0,
            private_bytes: 0,
            session_id: session,
        }
    }

    #[test]
    fn picks_build_processes_only() {
        assert!(alvo(&p("java.exe", "x org.gradle.launcher.daemon.bootstrap.GradleDaemon 8.14", 1), &[]));
        assert!(alvo(&p("java.exe", "x org.jetbrains.kotlin.daemon.KotlinCompileDaemon", 1), &[]));
        assert!(alvo(&p("java.exe", "x worker.org.gradle.process.internal.worker.GradleWorkerMain", 1), &[]));
        assert!(alvo(&p("RUSTC.exe", "", 1), &[]));
        assert!(alvo(&p("cargo.exe", "", 1), &[]));
        assert!(!alvo(&p("javaw.exe", "-Dminecraft.launcher.brand=x lwjgl", 1), &[]));
        assert!(!alvo(&p("java.exe", "-jar server.jar", 1), &[]));
        assert!(!alvo(&p("node.exe", "", 1), &[]));
        assert!(!alvo(&p("dwm.exe", "", 1), &[]));
    }

    #[test]
    fn skips_session_zero_and_never_touch() {
        assert!(!alvo(&p("rustc.exe", "", 0), &[]));
        assert!(!alvo(&p("rustc.exe", "", 1), &["RustC.exe".into()]));
    }

    #[test]
    fn mask_frees_lowest_cpus() {
        assert_eq!(mascara(0b1111_1111, 4), Some(0b1111_0000));
        assert_eq!(mascara((1 << 20) - 1, 4), Some(((1 << 20) - 1) & !0b1111));
        assert_eq!(mascara(0b1010_1010, 2), Some(0b1010_0000));
        assert_eq!(mascara(0b11, 0), Some(0b11));
    }

    #[test]
    fn mask_never_empties() {
        assert_eq!(mascara(0b1111, 4), None);
        assert_eq!(mascara(0b1111, 9), None);
        assert_eq!(mascara(0, 1), None);
    }

    #[test]
    fn applies_to_a_real_process() {
        let mut filho = std::process::Command::new("cmd").args(["/c", "ping -n 30 127.0.0.1 >nul"]).spawn().unwrap();
        let pid = filho.id();
        let criado = crate::procs::snapshot().unwrap().into_iter().find(|x| x.pid == pid).unwrap().created;
        let r = aplicar(pid, criado, 2);
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.unwrap();
        let h = Dono(h);
        let classe = unsafe { GetPriorityClass(h.0) };
        let (mut atual, mut sistema) = (0usize, 0usize);
        unsafe { GetProcessAffinityMask(h.0, &mut atual, &mut sistema) }.unwrap();
        let _ = filho.kill();
        let _ = filho.wait();
        assert_eq!(r, Ok(true));
        assert_eq!(classe, BELOW_NORMAL_PRIORITY_CLASS.0);
        assert_eq!(atual, mascara(sistema, 2).unwrap());
        assert_ne!(classe, NORMAL_PRIORITY_CLASS.0);
    }

    #[test]
    fn second_apply_changes_nothing() {
        let mut filho = std::process::Command::new("cmd").args(["/c", "ping -n 30 127.0.0.1 >nul"]).spawn().unwrap();
        let pid = filho.id();
        let criado = crate::procs::snapshot().unwrap().into_iter().find(|x| x.pid == pid).unwrap().created;
        let primeiro = aplicar(pid, criado, 2);
        let segundo = aplicar(pid, criado, 2);
        let _ = filho.kill();
        let _ = filho.wait();
        assert_eq!(primeiro, Ok(true));
        assert_eq!(segundo, Ok(false));
    }

    #[test]
    fn refuses_reused_pid() {
        let mut filho = std::process::Command::new("cmd").args(["/c", "ping -n 30 127.0.0.1 >nul"]).spawn().unwrap();
        let pid = filho.id();
        let r = aplicar(pid, Utc::now() - chrono::Duration::hours(1), 2);
        let _ = filho.kill();
        let _ = filho.wait();
        assert!(r.is_err());
    }
}
