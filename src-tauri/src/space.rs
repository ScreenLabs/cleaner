use crate::cleanup::{Modo, auto_targets};
use crate::progresso::{Progresso, marcar};
use crate::rules::Rules;
use crate::worktrees::run_with_timeout;
use serde::Serialize;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use windows::Win32::UI::Shell::{
    SHEmptyRecycleBinW, SHQUERYRBINFO, SHQueryRecycleBinW, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END,
};
use windows::core::PCWSTR;

const REPARSE_POINT: u32 = 0x400;
const DIRECTORY: u32 = 0x10;
const DOCKER_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum ModoCache {
    Tudo,
    MaisVelhoQue(Duration),
    Lixeira,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CacheInfo {
    pub rotulo: String,
    pub caminho: PathBuf,
    pub bytes: u64,
    pub automatico: bool,
    pub modo: ModoCache,
    pub skip: Vec<String>,
}

impl CacheInfo {
    pub fn limpavel_por_aviso(&self) -> bool {
        !self.automatico && self.modo == ModoCache::Tudo
    }
}

pub struct ModoFundo {
    ativo: bool,
}

impl ModoFundo {
    pub fn entrar() -> ModoFundo {
        let ativo = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }.is_ok();
        ModoFundo { ativo }
    }
}

impl Drop for ModoFundo {
    fn drop(&mut self) {
        if self.ativo {
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END) };
        }
    }
}

pub fn spawn_background<T, F>(f: F) -> std::io::Result<std::thread::JoinHandle<(bool, T)>>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    std::thread::Builder::new().spawn(move || {
        let ok = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }.is_ok();
        (ok, f())
    })
}

fn is_reparse(p: &Path) -> bool {
    std::fs::symlink_metadata(p).map(|m| m.file_attributes() & REPARSE_POINT != 0).unwrap_or(true)
}

pub fn dir_size(p: &Path) -> u64 {
    dir_size_com(p, None)
}

pub fn dir_size_com(p: &Path, prog: Option<&Progresso>) -> u64 {
    if is_reparse(p) {
        return 0;
    }
    let mut total = 0u64;
    let mut stack = vec![p.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else { continue };
        for entry in read.flatten() {
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else { continue };
            let a = meta.file_attributes();
            if a & REPARSE_POINT != 0 {
                continue;
            }
            if a & DIRECTORY != 0 {
                stack.push(entry.path());
            } else {
                total += meta.len();
                marcar(prog, |p| p.arquivo(meta.len()));
            }
        }
    }
    total
}

pub fn recycle_bin_bytes() -> u64 {
    let mut info = SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    match unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) } {
        Ok(()) => info.i64Size.max(0) as u64,
        Err(_) => 0,
    }
}

pub fn empty_recycle_bin() -> Result<(), String> {
    unsafe {
        SHEmptyRecycleBinW(None, PCWSTR::null(), SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND)
    }
    .map_err(|e| e.to_string())
}

pub fn known_caches(rules: &Rules) -> Vec<CacheInfo> {
    known_caches_com(rules, None)
}

pub fn known_caches_com(rules: &Rules, prog: Option<&Progresso>) -> Vec<CacheInfo> {
    let mut caches = listar_caches(rules);
    marcar(prog, |p| p.somar_total(caches.len() as u64));
    for c in &mut caches {
        c.bytes = match c.modo {
            ModoCache::Lixeira => recycle_bin_bytes(),
            _ => dir_size_com(&c.caminho, prog),
        };
        marcar(prog, |p| p.item());
    }
    caches
}

pub fn known_cache_entries(rules: &Rules) -> Vec<CacheInfo> {
    listar_caches(rules)
}

fn listar_caches(rules: &Rules) -> Vec<CacheInfo> {
    let mut out: Vec<CacheInfo> = auto_targets(rules)
        .into_iter()
        .map(|t| CacheInfo {
            bytes: 0,
            rotulo: t.rotulo,
            skip: t.skip,
            caminho: t.raiz,
            automatico: true,
            modo: match t.modo {
                Modo::Tudo => ModoCache::Tudo,
                Modo::MaisVelhoQue(d) => ModoCache::MaisVelhoQue(d),
            },
        })
        .collect();
    let mut push = |rotulo: &str, raw: &str, modo: ModoCache, automatico: bool| {
        let caminho = Rules::expand(raw);
        if caminho.to_string_lossy().contains('%') || is_reparse(&caminho) || !caminho.is_dir() {
            return;
        }
        if out.iter().any(|c| c.caminho == caminho) {
            return;
        }
        out.push(CacheInfo {
            rotulo: rotulo.to_string(),
            bytes: 0,
            caminho,
            automatico,
            modo,
            skip: Vec::new(),
        });
    };
    push("Spotify", "%LOCALAPPDATA%\\Spotify\\Data", ModoCache::Tudo, false);
    push("CapCut", "%LOCALAPPDATA%\\CapCut\\User Data\\Cloud files", ModoCache::Tudo, false);
    push("Claude (vm_bundles)", "%APPDATA%\\Claude\\vm_bundles", ModoCache::Tudo, false);
    push("Chrome (Cache)", "%LOCALAPPDATA%\\Google\\Chrome\\User Data\\Default\\Cache", ModoCache::Tudo, false);
    push("Chrome (Code Cache)", "%LOCALAPPDATA%\\Google\\Chrome\\User Data\\Default\\Code Cache", ModoCache::Tudo, false);
    push("Discord (Cache)", "%APPDATA%\\discord\\Cache", ModoCache::Tudo, false);
    push("Discord (Code Cache)", "%APPDATA%\\discord\\Code Cache", ModoCache::Tudo, false);
    push("VS Code (Cache)", "%APPDATA%\\Code\\Cache", ModoCache::Tudo, false);
    push("VS Code (CachedData)", "%APPDATA%\\Code\\CachedData", ModoCache::Tudo, false);
    push("VS Code (extensões baixadas)", "%APPDATA%\\Code\\CachedExtensionVSIXs", ModoCache::Tudo, false);
    push(
        "NVIDIA Downloader",
        "%ProgramData%\\NVIDIA Corporation\\Downloader",
        ModoCache::Tudo,
        false,
    );
    push(
        "Transcripts do Claude",
        "%USERPROFILE%\\.claude\\projects",
        ModoCache::MaisVelhoQue(Duration::from_secs(rules.agent_logs_days.max(1) as u64 * 86400)),
        false,
    );
    out.push(CacheInfo {
        rotulo: "Lixeira".into(),
        caminho: PathBuf::new(),
        bytes: 0,
        automatico: false,
        modo: ModoCache::Lixeira,
        skip: Vec::new(),
    });
    out
}

fn reclaimed(out: &str) -> Option<String> {
    out.lines().map(str::trim).find_map(|l| {
        let low = l.to_lowercase();
        let rest = if low.starts_with("total reclaimed space:") {
            &l["total reclaimed space:".len()..]
        } else if low.starts_with("total:") {
            &l["total:".len()..]
        } else {
            return None;
        };
        let v = rest.trim();
        (!v.is_empty()).then(|| v.to_string())
    })
}

fn docker_error(msg: &str) -> String {
    let m = msg.to_lowercase();
    if m.starts_with("não foi possível iniciar") {
        return "Docker não está instalado".into();
    }
    let down = m.contains("error during connect")
        || m.contains("cannot connect to the docker daemon")
        || m.contains("open //./pipe/docker_engine")
        || (m.contains("the system cannot find the file specified") && m.contains("docker_engine"));
    if down { "Docker não está rodando".into() } else { msg.trim().to_string() }
}

pub fn docker_prune() -> Result<String, String> {
    let mut lines = Vec::new();
    for (label, args) in [("Build cache", ["builder", "prune", "-af"]), ("Imagens", ["image", "prune", "-af"])] {
        let mut cmd = Command::new("docker");
        cmd.args(args);
        let out = run_with_timeout(cmd, DOCKER_TIMEOUT).map_err(|e| docker_error(&e))?;
        if let Some(v) = reclaimed(&out) {
            lines.push(format!("{label}: {v}"));
        }
    }
    Ok(lines.join("\n"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;

    pub(crate) fn em_fundo() -> bool {
        let entrou = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }.is_ok();
        if entrou {
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END) };
        }
        !entrou
    }

    #[test]
    fn modo_fundo_enters_and_leaves_background() {
        std::thread::spawn(|| {
            assert!(!em_fundo());
            let g = ModoFundo::entrar();
            assert!(em_fundo());
            drop(g);
            assert!(!em_fundo());
        })
        .join()
        .unwrap();
    }

    #[test]
    fn modo_fundo_leaves_background_on_panic() {
        std::thread::spawn(|| {
            let r = std::panic::catch_unwind(|| {
                let _g = ModoFundo::entrar();
                panic!("falhou no meio");
            });
            assert!(r.is_err());
            assert!(!em_fundo());
        })
        .join()
        .unwrap();
    }

    fn root() -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("Usuário");
        fs::create_dir_all(&r).unwrap();
        (t, r)
    }

    fn put(p: &Path, n: usize) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, vec![0u8; n]).unwrap();
    }

    #[test]
    fn dir_size_counts_bytes() {
        let (_t, r) = root();
        put(&r.join("a.bin"), 100);
        put(&r.join("sub").join("b.bin"), 250);
        put(&r.join("sub").join("deep").join("c.bin"), 50);
        assert_eq!(dir_size(&r), 400);
        assert_eq!(dir_size(&r.join("nao-existe")), 0);
    }

    #[test]
    fn progresso_conta_arquivos_e_bytes() {
        let (_d, r) = root();
        put(&r.join("a").join("x"), 100);
        put(&r.join("b").join("y"), 300);
        let p = Progresso::default();
        p.etapa(1, 0);
        assert_eq!(dir_size_com(&r, Some(&p)), 400);
        let l = p.ler();
        assert_eq!(l.bytes, 400);
        assert_eq!(l.arquivos, 2);
    }

    #[test]
    fn dir_size_does_not_follow_reparse_points() {
        let (_t, r) = root();
        put(&r.join("real").join("a.bin"), 300);
        let link = r.join("link");
        let ok = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(r.join("real"))
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        assert!(ok);
        assert_eq!(dir_size(&r), 300);
    }

    #[test]
    fn docker_messages() {
        assert_eq!(reclaimed("ID  RECLAIMABLE  SIZE
abc  true  1GB
Total:	1.5GB
").as_deref(), Some("1.5GB"));
        assert_eq!(reclaimed("Deleted Images:
untagged: x

Total reclaimed space: 2.3GB
").as_deref(), Some("2.3GB"));
        assert_eq!(reclaimed("Total reclaimed space: 0B").as_deref(), Some("0B"));
        assert_eq!(reclaimed("nada
"), None);
    }

    #[test]
    fn docker_errors() {
        let down = "Docker não está rodando";
        assert_eq!(docker_error("error during connect: in the default daemon configuration"), down);
        assert_eq!(docker_error("Cannot connect to the Docker daemon at unix:///var/run/docker.sock"), down);
        assert_eq!(docker_error("open //./pipe/docker_engine: x"), down);
        assert_eq!(docker_error("The system cannot find the file specified. docker_engine"), down);
        assert_eq!(docker_error("The system cannot find the file specified."), "The system cannot find the file specified.");
        assert_eq!(docker_error("não foi possível iniciar: program not found"), "Docker não está instalado");
        assert_eq!(docker_error("  permission denied\n"), "permission denied");
    }

    #[test]
    fn dir_size_of_junction_root_is_zero() {
        let (_t, r) = root();
        put(&r.join("real").join("a.bin"), 300);
        let ok = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(r.join("link"))
            .arg(r.join("real"))
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        assert!(ok);
        assert_eq!(dir_size(&r.join("link")), 0);
    }

    #[test]
    fn background_thread_reports_priority() {
        let (ok, v) = spawn_background(|| 7).unwrap().join().unwrap();
        assert!(ok);
        assert_eq!(v, 7);
    }
}
