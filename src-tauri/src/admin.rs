use crate::worktrees::run_with_timeout;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::Storage::Vhd::*;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_OK, MessageBoxW, SW_HIDE};
use windows::core::{HRESULT, PCWSTR};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const ATTR_REPARSE_POINT: u32 = 0x400;
const GIB: u64 = 1024 * 1024 * 1024;
const DISM_PENDENTE: i32 = -2146498554;
const DISM_REINICIAR: i32 = 3010;
const ESPERA_MAXIMA_MS: u32 = 30 * 60 * 1000;
const ERRO_CANCELADO: u32 = 1223;
const ORCAMENTO_VHDX: Duration = Duration::from_secs(20 * 60);
const MINIMO_POR_DISCO: Duration = Duration::from_secs(2 * 60);
const ESPERA_DISM: Duration = Duration::from_secs(25 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tarefa {
    PagefileFixo,
    PagefileAuto,
    Dism,
    CompactarVhdx,
    AtivarWiztree,
}

impl Tarefa {
    pub const TODAS: [Tarefa; 5] = [
        Tarefa::PagefileFixo,
        Tarefa::PagefileAuto,
        Tarefa::Dism,
        Tarefa::CompactarVhdx,
        Tarefa::AtivarWiztree,
    ];

    pub fn as_arg(self) -> &'static str {
        match self {
            Tarefa::PagefileFixo => "pagefile-fixo",
            Tarefa::PagefileAuto => "pagefile-auto",
            Tarefa::Dism => "dism",
            Tarefa::CompactarVhdx => "compactar-vhdx",
            Tarefa::AtivarWiztree => "ativar-wiztree",
        }
    }

    pub fn from_arg(s: &str) -> Option<Tarefa> {
        Tarefa::TODAS.into_iter().find(|t| t.as_arg() == s)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TarefaResultado {
    pub ok: bool,
    pub mensagem: String,
    pub precisa_reiniciar: bool,
}

impl TarefaResultado {
    fn novo(ok: bool, mensagem: impl Into<String>, precisa_reiniciar: bool) -> Self {
        TarefaResultado { ok, mensagem: mensagem.into(), precisa_reiniciar }
    }
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn sys32(nome: &str) -> PathBuf {
    crate::paths::sistema32(nome)
}

fn powershell_exe() -> PathBuf {
    sys32("WindowsPowerShell").join("v1.0").join("powershell.exe")
}

fn nome_saida(hex: &str) -> String {
    format!("cleaner-tarefa-{hex}.json")
}

pub fn hex_aleatorio() -> Result<String, String> {
    let mut b = [0u8; 16];
    let st = unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if st.0 != 0 {
        return Err("sem fonte de aleatoriedade".into());
    }
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

fn nome_saida_valido(saida: &Path) -> bool {
    let Some(nome) = saida.file_name().and_then(|n| n.to_str()) else { return false };
    let Some(meio) = nome.strip_prefix("cleaner-tarefa-").and_then(|r| r.strip_suffix(".json")) else {
        return false;
    };
    meio.len() == 32 && meio.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

fn mesma_pasta(saida: &Path, temp: &Path) -> bool {
    let Some(pai) = saida.parent() else { return false };
    match (std::fs::canonicalize(pai), std::fs::canonicalize(temp)) {
        (Ok(a), Ok(b)) => a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase(),
        _ => false,
    }
}

pub fn saida_valida(saida: &Path, temp: &Path) -> bool {
    nome_saida_valido(saida) && mesma_pasta(saida, temp)
}

fn ler_resultado(saida: &Path) -> Result<String, String> {
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(saida)
        .map_err(|e| e.to_string())?;
    let meta = f.metadata().map_err(|e| e.to_string())?;
    if meta.file_attributes() & ATTR_REPARSE_POINT != 0 {
        return Err("resultado suspeito".into());
    }
    let mut s = String::new();
    f.read_to_string(&mut s).map_err(|e| e.to_string())?;
    Ok(s)
}

pub fn run_elevated(t: Tarefa) -> Result<TarefaResultado, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let saida = std::env::temp_dir().join(nome_saida(&hex_aleatorio()?));
    let mut params = format!("--tarefa {} --saida \"{}\"", t.as_arg(), saida.display());
    if t == Tarefa::AtivarWiztree {
        params.push_str(&format!(" --sid {}", crate::controle::sid_atual()?));
    }
    let verbo = wide("runas".as_ref());
    let arquivo = wide(exe.as_os_str());
    let parametros = wide(params.as_ref());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verbo.as_ptr()),
        lpFile: PCWSTR(arquivo.as_ptr()),
        lpParameters: PCWSTR(parametros.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    let codigo;
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut info) {
            if e.code() == HRESULT::from_win32(ERRO_CANCELADO) {
                return Err("UAC cancelado".into());
            }
            return Err(format!("não foi possível pedir permissão: {e}"));
        }
        if info.hProcess.is_invalid() {
            return Err("não foi possível acompanhar a tarefa".into());
        }
        let espera = WaitForSingleObject(info.hProcess, ESPERA_MAXIMA_MS);
        if espera != WAIT_OBJECT_0 {
            let _ = CloseHandle(info.hProcess);
            return Err("tarefa demorou demais".into());
        }
        let mut c = 0u32;
        let _ = GetExitCodeProcess(info.hProcess, &mut c);
        let _ = CloseHandle(info.hProcess);
        codigo = c;
    }
    if codigo == 2 || codigo == 3 {
        let _ = std::fs::remove_file(&saida);
        return Err(if codigo == 3 {
            "a tarefa não rodou: pasta temporária diferente".into()
        } else {
            "a tarefa não conseguiu gravar o resultado".into()
        });
    }
    let texto = ler_resultado(&saida);
    let _ = std::fs::remove_file(&saida);
    let Ok(texto) = texto else {
        return Err(format!("a tarefa não devolveu resultado (código {codigo})"));
    };
    let r: TarefaResultado = serde_json::from_str(&texto).map_err(|e| format!("resultado inválido: {e}"))?;
    if r.ok != (codigo == 0) {
        return Err("resultado inconsistente".into());
    }
    Ok(r)
}

pub fn pagefile_preflight(c_free_bytes: u64) -> Result<(), String> {
    if c_free_bytes < 20 * GIB {
        return Err("libere espaço primeiro".into());
    }
    Ok(())
}

pub fn pagefile_script(fixo: bool) -> String {
    let cabecalho = "[Console]::OutputEncoding=[Text.Encoding]::UTF8;\n$ErrorActionPreference = 'Stop'\n";
    let corpo = if fixo {
        "$cs = Get-CimInstance Win32_ComputerSystem\n\
Set-CimInstance -InputObject $cs -Property @{AutomaticManagedPagefile = $false}\n\
$pf = Get-CimInstance Win32_PageFileSetting | Where-Object { $_.Name -eq 'C:\\pagefile.sys' }\n\
if (-not $pf) {\n\
  New-CimInstance -ClassName Win32_PageFileSetting -Property @{Name = 'C:\\pagefile.sys'} | Out-Null\n\
  $pf = Get-CimInstance Win32_PageFileSetting | Where-Object { $_.Name -eq 'C:\\pagefile.sys' }\n\
}\n\
Set-CimInstance -InputObject $pf -Property @{InitialSize = 16384; MaximumSize = 49152}\n\
if ((Get-CimInstance Win32_ComputerSystem).AutomaticManagedPagefile) { throw 'não aplicou' }\n"
    } else {
        "$cs = Get-CimInstance Win32_ComputerSystem\n\
Set-CimInstance -InputObject $cs -Property @{AutomaticManagedPagefile = $true}\n\
if (-not (Get-CimInstance Win32_ComputerSystem).AutomaticManagedPagefile) { throw 'não aplicou' }\n"
    };
    format!("{cabecalho}{corpo}")
}

pub fn map_dism_exit(code: i32) -> TarefaResultado {
    match code {
        0 => TarefaResultado::novo(true, "limpeza de componentes concluída", false),
        DISM_REINICIAR => TarefaResultado::novo(true, "limpeza concluída; reinicie o Windows para finalizar", true),
        DISM_PENDENTE => TarefaResultado::novo(false, "operações pendentes: reinicie e tente de novo", true),
        c => TarefaResultado::novo(false, format!("DISM falhou com código {c}"), false),
    }
}

fn c_free_bytes() -> Option<u64> {
    let w = wide("C:\\".as_ref());
    let mut livre = 0u64;
    unsafe {
        GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut livre), None, None).ok()?;
    }
    Some(livre)
}

fn run_bytes(mut cmd: Command, timeout: Duration) -> Result<(i32, Vec<u8>), String> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn().map_err(|e| format!("não foi possível iniciar: {e}"))?;
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    let t_out = std::thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(s) = out.as_mut() {
            let _ = s.read_to_end(&mut b);
        }
        b
    });
    let t_err = std::thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(s) = err.as_mut() {
            let _ = s.read_to_end(&mut b);
        }
        b
    });
    let ini = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if ini.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("não respondeu em {} s", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let mut b = t_out.join().unwrap_or_default();
    b.extend(t_err.join().unwrap_or_default());
    Ok((status.code().unwrap_or(-1), b))
}

pub fn decodificar_saida(b: &[u8]) -> String {
    if b.contains(&0) {
        let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&u).trim().to_string();
    }
    String::from_utf8_lossy(b).trim().to_string()
}

fn powershell(script: &str) -> Result<String, String> {
    let mut cmd = Command::new(powershell_exe());
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]);
    run_with_timeout(cmd, Duration::from_secs(120))
}

fn pagefile(fixo: bool) -> TarefaResultado {
    if fixo {
        let livre = c_free_bytes().unwrap_or(0);
        if let Err(m) = pagefile_preflight(livre) {
            return TarefaResultado::novo(false, m, false);
        }
    }
    match powershell(&pagefile_script(fixo)) {
        Ok(_) => TarefaResultado::novo(
            true,
            if fixo { "pagefile fixo em 16–48 GB; reinicie para aplicar" } else { "pagefile automático; reinicie para aplicar" },
            true,
        ),
        Err(e) => TarefaResultado::novo(false, e, false),
    }
}

fn dism() -> TarefaResultado {
    let mut cmd = Command::new(sys32("dism.exe"));
    cmd.args(["/Online", "/Cleanup-Image", "/StartComponentCleanup"]);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return TarefaResultado::novo(false, format!("não foi possível iniciar o DISM: {e}"), false),
    };
    let ini = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return map_dism_exit(s.code().unwrap_or(-1)),
            Ok(None) if ini.elapsed() >= ESPERA_DISM => {
                return TarefaResultado::novo(false, "a limpeza do Windows continua rodando em segundo plano", false);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(500)),
            Err(e) => return TarefaResultado::novo(false, e.to_string(), false),
        }
    }
}

fn vhdx_in(dir: &Path, recursive: bool, only_name: Option<&str>, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if recursive {
                vhdx_in(&p, true, only_name, out);
            }
            continue;
        }
        let nome = e.file_name().to_string_lossy().to_ascii_lowercase();
        let casa = match only_name {
            Some(n) => nome == n,
            None => nome.ends_with(".vhdx"),
        };
        if casa {
            out.push(p);
        }
    }
}

fn find_vhdx(local: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    vhdx_in(&local.join("Docker").join("wsl"), true, None, &mut out);
    if let Ok(rd) = std::fs::read_dir(local.join("Packages")) {
        for e in rd.flatten() {
            vhdx_in(&e.path().join("LocalState"), false, Some("ext4.vhdx"), &mut out);
        }
    }
    if let Ok(rd) = std::fs::read_dir(local.join("wsl")) {
        for e in rd.flatten() {
            vhdx_in(&e.path(), false, Some("ext4.vhdx"), &mut out);
        }
    }
    out
}

fn mib(b: u64) -> u64 {
    b / (1024 * 1024)
}

pub fn erro_vhd(codigo: u32) -> String {
    let causa = match codigo {
        2 | 3 => "arquivo não encontrado",
        5 => "acesso negado",
        32 | 33 => "arquivo em uso",
        87 => "parâmetro inválido",
        112 => "sem espaço em disco",
        _ => "erro do Windows",
    };
    format!("{causa} (código {codigo})")
}

struct Vhd(HANDLE, bool);

impl Drop for Vhd {
    fn drop(&mut self) {
        unsafe {
            if self.1 {
                let _ = DetachVirtualDisk(self.0, DETACH_VIRTUAL_DISK_FLAG_NONE, 0);
            }
            let _ = CloseHandle(self.0);
        }
    }
}

fn compactar_um(arq: &Path) -> Result<(), String> {
    let tipo = VIRTUAL_STORAGE_TYPE {
        DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_VHDX,
        VendorId: VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
    };
    let caminho = wide(arq.as_os_str());
    let mut h = HANDLE::default();
    let acesso = VIRTUAL_DISK_ACCESS_MASK(
        VIRTUAL_DISK_ACCESS_ATTACH_RO.0 | VIRTUAL_DISK_ACCESS_METAOPS.0 | VIRTUAL_DISK_ACCESS_DETACH.0,
    );
    unsafe {
        let r = OpenVirtualDisk(&tipo, PCWSTR(caminho.as_ptr()), acesso, OPEN_VIRTUAL_DISK_FLAG_NONE, None, &mut h);
        if r.0 != 0 {
            return Err(format!("abrir: {}", erro_vhd(r.0)));
        }
        let mut guarda = Vhd(h, false);
        let r = AttachVirtualDisk(
            h,
            None,
            ATTACH_VIRTUAL_DISK_FLAG(ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY.0 | ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER.0),
            0,
            None,
            None,
        );
        if r.0 != 0 {
            return Err(format!("anexar: {}", erro_vhd(r.0)));
        }
        guarda.1 = true;
        let r = CompactVirtualDisk(h, COMPACT_VIRTUAL_DISK_FLAG_NONE, None, None);
        if r.0 != 0 {
            return Err(format!("compactar: {}", erro_vhd(r.0)));
        }
    }
    Ok(())
}

fn compactar_vhdx() -> TarefaResultado {
    let inicio = Instant::now();
    let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        return TarefaResultado::novo(false, "LOCALAPPDATA indisponível", false);
    };
    let arquivos = find_vhdx(&local);
    if arquivos.is_empty() {
        return TarefaResultado::novo(true, "nenhum disco virtual encontrado", false);
    }
    let mut linhas = Vec::new();
    let mut trim = Command::new(sys32("wsl.exe"));
    trim.args(["-u", "root", "-e", "fstrim", "-a"]);
    match run_bytes(trim, Duration::from_secs(60)) {
        Ok((0, _)) => {}
        Ok((c, b)) => linhas.push(format!("fstrim falhou ({c}): {}", decodificar_saida(&b))),
        Err(e) => linhas.push(format!("fstrim falhou: {e}")),
    }
    for exe in ["Docker Desktop.exe", "com.docker.backend.exe"] {
        let mut kill = Command::new(sys32("taskkill.exe"));
        kill.args(["/IM", exe, "/F"]);
        let _ = run_with_timeout(kill, Duration::from_secs(30));
    }
    let mut wsl = Command::new(sys32("wsl.exe"));
    wsl.arg("--shutdown");
    let _ = run_with_timeout(wsl, Duration::from_secs(60));

    let mut compactados = 0u32;
    let mut falhou = false;
    for arq in arquivos {
        let nome = arq.display().to_string();
        if ORCAMENTO_VHDX.saturating_sub(inicio.elapsed()) < MINIMO_POR_DISCO {
            linhas.push(format!("{nome}: ignorado (tempo esgotado)"));
            continue;
        }
        let antes = std::fs::metadata(&arq).map(|m| m.len()).unwrap_or(0);
        match compactar_um(&arq) {
            Ok(()) => {
                compactados += 1;
                let depois = std::fs::metadata(&arq).map(|m| m.len()).unwrap_or(antes);
                linhas.push(format!("{nome}: {} MiB para {} MiB", mib(antes), mib(depois)));
            }
            Err(e) => {
                falhou = true;
                linhas.push(format!("{nome}: falhou ({e})"));
            }
        }
    }
    if compactados == 0 && !falhou {
        linhas.push("nenhum disco foi compactado".into());
    }
    TarefaResultado::novo(!falhou && compactados > 0, linhas.join("\n"), false)
}

pub fn sid_do_pedido(args: &[String]) -> Option<String> {
    let i = args.iter().position(|a| a == "--sid")?;
    args.get(i + 1).filter(|s| crate::wiztree::sid_valido(s)).cloned()
}

fn ativar_wiztree(sid: Option<&str>) -> TarefaResultado {
    let Some(sid) = sid else {
        return TarefaResultado::novo(false, "usuário não informado", false);
    };
    match crate::wiztree::ativar(sid) {
        Ok(m) => TarefaResultado::novo(true, m, false),
        Err(e) => TarefaResultado::novo(false, e, false),
    }
}

pub fn executar(t: Tarefa, sid: Option<&str>) -> TarefaResultado {
    match t {
        Tarefa::PagefileFixo => pagefile(true),
        Tarefa::PagefileAuto => pagefile(false),
        Tarefa::Dism => dism(),
        Tarefa::CompactarVhdx => compactar_vhdx(),
        Tarefa::AtivarWiztree => ativar_wiztree(sid),
    }
}

pub fn main_tarefa(args: &[String]) -> i32 {
    let valor = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1));
    let Some(nome) = valor("--tarefa") else { return 2 };
    let Some(saida) = valor("--saida").map(PathBuf::from) else { return 2 };
    if !nome_saida_valido(&saida) {
        return 2;
    }
    if !mesma_pasta(&saida, &std::env::temp_dir()) {
        return 3;
    }
    let resultado = match Tarefa::from_arg(nome) {
        Some(t) => executar(t, sid_do_pedido(args).as_deref()),
        None => TarefaResultado::novo(false, "tarefa desconhecida", false),
    };
    let json = serde_json::to_string(&resultado).unwrap_or_default();
    let gravou = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&saida)
        .and_then(|mut f| f.write_all(json.as_bytes()))
        .is_ok();
    if !gravou {
        return 2;
    }
    if resultado.ok { 0 } else { 1 }
}

pub fn deve_abrir_gui(args: &[String], elevado: bool) -> bool {
    !elevado && !args.iter().any(|a| a == "--tarefa")
}

pub fn avisar_elevado() {
    let texto = wide("Abra o Cleaner sem ser como administrador.".as_ref());
    let titulo = wide("Cleaner".as_ref());
    unsafe {
        MessageBoxW(None, PCWSTR(texto.as_ptr()), PCWSTR(titulo.as_ptr()), MB_OK | MB_ICONWARNING);
    }
}

pub fn processo_elevado() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut el = TOKEN_ELEVATION::default();
        let mut ret = 0u32;
        let r = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut el as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret,
        );
        let _ = CloseHandle(token);
        r.is_ok() && el.TokenIsElevated != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sid_do_pedido_so_aceita_sid_valido() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(sid_do_pedido(&a(&["--tarefa", "ativar-wiztree", "--sid", "S-1-5-21-1-2-1001"])), Some("S-1-5-21-1-2-1001".into()));
        assert_eq!(sid_do_pedido(&a(&["--sid", "S-1-5-21)(A;;FA;;;WD"])), None);
        assert_eq!(sid_do_pedido(&a(&["--sid"])), None);
        assert_eq!(sid_do_pedido(&a(&["--tarefa", "ativar-wiztree"])), None);
        assert!(!executar(Tarefa::AtivarWiztree, None).ok);
    }

    #[test]
    fn tarefa_arg_roundtrip() {
        for t in Tarefa::TODAS {
            assert_eq!(Tarefa::from_arg(t.as_arg()), Some(t));
        }
        assert_eq!(Tarefa::from_arg("x"), None);
        assert_eq!(Tarefa::PagefileFixo.as_arg(), "pagefile-fixo");
        assert_eq!(Tarefa::CompactarVhdx.as_arg(), "compactar-vhdx");
    }

    #[test]
    fn pagefile_fixo_refuses_low_disk() {
        const GIB: u64 = 1024 * 1024 * 1024;
        assert_eq!(pagefile_preflight(19 * GIB), Err("libere espaço primeiro".to_string()));
        assert!(pagefile_preflight(25 * GIB).is_ok());
    }

    #[test]
    fn dism_pending_exit_maps_message() {
        let r = map_dism_exit(-2146498554);
        assert!(!r.ok);
        assert!(r.mensagem.contains("reinicie"));
        assert!(map_dism_exit(0).ok);
    }

    #[test]
    fn gui_guard() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(deve_abrir_gui(&a(&["cleaner.exe"]), false));
        assert!(!deve_abrir_gui(&a(&["cleaner.exe"]), true));
        assert!(!deve_abrir_gui(&a(&["cleaner.exe", "--tarefa", "dism"]), false));
        assert!(!deve_abrir_gui(&a(&["cleaner.exe", "--tarefa"]), false));
    }

    #[test]
    fn dism_reboot_exit_is_ok() {
        let r = map_dism_exit(3010);
        assert!(r.ok && r.precisa_reiniciar && r.mensagem.contains("reinicie"));
    }

    #[test]
    fn saida_validation() {
        let d = tempfile::tempdir().unwrap();
        let hex = "0123456789abcdef0123456789abcdef";
        let bom = d.path().join(format!("cleaner-tarefa-{hex}.json"));
        assert!(saida_valida(&bom, d.path()));
        assert!(!saida_valida(&d.path().join("cleaner-tarefa-xyz.json"), d.path()));
        assert!(!saida_valida(&d.path().join(format!("cleaner-tarefa-{}.json", hex.to_uppercase())), d.path()));
        let outro = tempfile::tempdir().unwrap();
        assert!(!saida_valida(&outro.path().join(format!("cleaner-tarefa-{hex}.json")), d.path()));
        assert!(!saida_valida(&d.path().join(format!("cleaner-tarefa-{hex}.txt")), d.path()));
    }

    #[test]
    fn pagefile_scripts() {
        let f = pagefile_script(true);
        assert!(f.contains("AutomaticManagedPagefile = $false"));
        assert!(f.contains("InitialSize = 16384"));
        assert!(f.contains("MaximumSize = 49152"));
        assert!(pagefile_script(false).contains("AutomaticManagedPagefile = $true"));
    }

    #[test]
    fn vhd_error_mapping() {
        assert!(erro_vhd(5).contains("acesso negado") && erro_vhd(5).contains("5"));
        assert!(erro_vhd(32).contains("em uso"));
        assert!(erro_vhd(9999).contains("9999"));
    }

    #[test]
    fn decodes_utf16_and_utf8() {
        let u16b: Vec<u8> = "erro ç".encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        assert_eq!(decodificar_saida(&u16b), "erro ç");
        assert_eq!(decodificar_saida("ok ç\n".as_bytes()), "ok ç");
    }
}
