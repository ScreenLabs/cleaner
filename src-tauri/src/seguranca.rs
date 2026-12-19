use std::fs::File;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT, SetSecurityInfo,
};
use windows::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
};
use windows::Win32::Storage::FileSystem::{CreateDirectoryW, MOVE_FILE_FLAGS, MoveFileExW};
use windows::core::{HSTRING, PWSTR};

pub const TI: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
pub const DONOS_ADMIN: [&str; 5] = ["BA", "SY", "S-1-5-32-544", "S-1-5-18", TI];
pub const DONOS_SISTEMA: [&str; 4] = ["BA", "SY", "S-1-5-32-544", "S-1-5-18"];
pub const REPARSE: u32 = 0x400;
pub const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
pub const BACKUP_SEMANTICS: u32 = 0x0200_0000;
pub const READ_CONTROL: u32 = 0x2_0000;
pub const WRITE_DAC: u32 = 0x4_0000;
pub const WRITE_OWNER: u32 = 0x8_0000;
pub const LER_ATRIBUTOS: u32 = 0x80;
const COMPARTILHAR_LEITURA_ESCRITA: u32 = 0x1 | 0x2;
const ESCRITA: u32 =
    0x2 | 0x4 | 0x10 | 0x40 | 0x100 | 0x1_0000 | 0x4_0000 | 0x8_0000 | 0x0200_0000 | 0x1000_0000 | 0x4000_0000;

pub fn mascara(direitos: &str) -> u32 {
    if let Some(h) = direitos.strip_prefix("0x").or_else(|| direitos.strip_prefix("0X")) {
        return u32::from_str_radix(h, 16).unwrap_or(u32::MAX);
    }
    if direitos.is_empty() || direitos.len() % 2 != 0 {
        return u32::MAX;
    }
    let mut m = 0u32;
    for par in direitos.as_bytes().chunks(2) {
        m |= match par {
            b"GA" => 0x1000_0000,
            b"GR" => 0x8000_0000,
            b"GW" => 0x4000_0000,
            b"GX" => 0x2000_0000,
            b"FA" => 0x1f_01ff,
            b"FR" => 0x12_0089,
            b"FW" => 0x12_0116,
            b"FX" => 0x12_00a0,
            b"SD" => 0x1_0000,
            b"RC" => 0x2_0000,
            b"WD" => 0x4_0000,
            b"WO" => 0x8_0000,
            b"CC" => 0x1,
            b"DC" => 0x2,
            b"LC" => 0x4,
            b"SW" => 0x8,
            b"RP" => 0x10,
            b"WP" => 0x20,
            b"DT" => 0x40,
            b"LO" => 0x80,
            b"CR" => 0x100,
            _ => u32::MAX,
        };
    }
    m
}

fn conta_admin(conta: &str) -> bool {
    DONOS_ADMIN.iter().any(|a| conta.eq_ignore_ascii_case(a))
}

pub fn dono(sddl: &str) -> Option<&str> {
    let resto = sddl.strip_prefix("O:")?;
    let fim = ["D:", "G:", "S:"].iter().filter_map(|m| resto.find(m)).min().unwrap_or(resto.len());
    Some(&resto[..fim])
}

pub fn dono_entre(sddl: &str, aceitos: &[&str]) -> bool {
    dono(sddl).is_some_and(|d| aceitos.iter().any(|a| d.eq_ignore_ascii_case(a)))
}

fn ace_segura(ace: &str) -> bool {
    let f: Vec<&str> = ace.splitn(7, ';').collect();
    if f.len() < 6 {
        return false;
    }
    match f[0] {
        "A" | "XA" | "OA" | "ZA" => {}
        "D" | "OD" | "XD" => return true,
        _ => return false,
    }
    if f[1].len() % 2 != 0 {
        return false;
    }
    if f[1].as_bytes().chunks(2).any(|c| c == b"IO") {
        return true;
    }
    mascara(f[2]) & ESCRITA == 0 || conta_admin(f[5])
}

pub fn so_admin_escreve(sddl: &str) -> bool {
    let Some(i) = sddl.find("D:") else { return false };
    let d = &sddl[i + 2..];
    let inicio = d.find('(').unwrap_or(d.len());
    if d[..inicio].contains("NO_ACCESS_CONTROL") {
        return false;
    }
    let mut nivel = 0usize;
    let mut atual = String::new();
    for c in d[inicio..].chars() {
        match c {
            '(' => {
                if nivel > 0 {
                    atual.push(c);
                }
                nivel += 1;
            }
            ')' => {
                if nivel == 0 {
                    return false;
                }
                nivel -= 1;
                if nivel == 0 {
                    if !ace_segura(&atual) {
                        return false;
                    }
                    atual.clear();
                } else {
                    atual.push(c);
                }
            }
            _ if nivel == 0 => return c == 'S' || c == 'G',
            _ => atual.push(c),
        }
    }
    nivel == 0
}

pub fn abrir(caminho: &Path, acesso: u32) -> std::io::Result<File> {
    std::fs::OpenOptions::new()
        .access_mode(acesso)
        .share_mode(COMPARTILHAR_LEITURA_ESCRITA)
        .custom_flags(OPEN_REPARSE_POINT | BACKUP_SEMANTICS)
        .open(caminho)
}

pub fn eh_atalho(f: &File) -> bool {
    f.metadata().map_or(true, |m| m.file_attributes() & REPARSE != 0)
}

pub fn sddl_de(f: &File) -> Result<String, String> {
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let r = GetSecurityInfo(
            HANDLE(f.as_raw_handle()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            None,
            None,
            None,
            None,
            Some(&mut sd),
        );
        if r.is_err() {
            return Err(format!("não foi possível ler as permissões: {}", r.0));
        }
        let mut texto = PWSTR::null();
        let c = ConvertSecurityDescriptorToStringSecurityDescriptorW(
            sd,
            SDDL_REVISION_1,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut texto,
            None,
        );
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        c.map_err(|e| e.to_string())?;
        let s = texto.to_string().map_err(|e| e.to_string());
        let _ = LocalFree(Some(HLOCAL(texto.0.cast())));
        s
    }
}

pub fn sddl_do_caminho(caminho: &Path) -> Result<String, String> {
    let f = abrir(caminho, READ_CONTROL | LER_ATRIBUTOS).map_err(|e| format!("{}: {e}", caminho.display()))?;
    if eh_atalho(&f) {
        return Err(format!("{} é um atalho, recusado", caminho.display()));
    }
    sddl_de(&f)
}

struct Descritor(PSECURITY_DESCRIPTOR);

impl Descritor {
    fn de(sddl: &str) -> Result<Descritor, String> {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(sddl), SDDL_REVISION_1, &mut sd, None)
                .map_err(|e| format!("descritor de segurança: {e}"))?;
        }
        Ok(Descritor(sd))
    }
}

impl Drop for Descritor {
    fn drop(&mut self) {
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.0.0)));
        }
    }
}

pub fn aplicar(f: &File, sddl: &str) -> Result<(), String> {
    let sd = Descritor::de(sddl)?;
    unsafe {
        let mut dono = PSID::default();
        let mut padrao = windows::core::BOOL::default();
        let mut presente = windows::core::BOOL::default();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        GetSecurityDescriptorOwner(sd.0, &mut dono, &mut padrao).map_err(|e| e.to_string())?;
        GetSecurityDescriptorDacl(sd.0, &mut presente, &mut dacl, &mut padrao).map_err(|e| e.to_string())?;
        let mut info = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
        if !dono.is_invalid() {
            info |= OWNER_SECURITY_INFORMATION;
        }
        let w = SetSecurityInfo(
            HANDLE(f.as_raw_handle()),
            SE_FILE_OBJECT,
            info,
            (!dono.is_invalid()).then_some(dono),
            None,
            Some(dacl),
            None,
        );
        if w.is_err() { Err(format!("não foi possível aplicar as permissões: {}", w.0)) } else { Ok(()) }
    }
}

pub fn criar_pasta(caminho: &Path, sddl: &str) -> Result<bool, String> {
    let sd = Descritor::de(sddl)?;
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0.0,
        bInheritHandle: false.into(),
    };
    match unsafe { CreateDirectoryW(&HSTRING::from(caminho.as_os_str()), Some(&sa)) } {
        Ok(()) => Ok(true),
        Err(e) if e.code() == ERROR_ALREADY_EXISTS.to_hresult() => Ok(false),
        Err(e) => Err(format!("não foi possível criar {}: {e}", caminho.display())),
    }
}

pub fn mover_de_lado(caminho: &Path) -> Result<PathBuf, String> {
    let nome = caminho.file_name().ok_or("caminho sem nome")?.to_string_lossy();
    let destino = caminho.with_file_name(format!("{nome}.recusada-{}", crate::admin::hex_aleatorio()?));
    unsafe {
        MoveFileExW(&HSTRING::from(caminho.as_os_str()), &HSTRING::from(destino.as_os_str()), MOVE_FILE_FLAGS(0))
            .map_err(|e| format!("não foi possível afastar {}: {e}", caminho.display()))?;
    }
    Ok(destino)
}

pub fn pasta_confiavel(caminho: &Path, donos: &[&str]) -> Result<File, String> {
    pasta_confiavel_com(caminho, donos, READ_CONTROL | LER_ATRIBUTOS)
}

pub fn pasta_confiavel_com(caminho: &Path, donos: &[&str], acesso: u32) -> Result<File, String> {
    let f = abrir(caminho, acesso).map_err(|e| format!("{}: {e}", caminho.display()))?;
    let m = f.metadata().map_err(|e| e.to_string())?;
    if m.file_attributes() & REPARSE != 0 || !m.is_dir() {
        return Err(format!("{} não é uma pasta comum", caminho.display()));
    }
    let sddl = sddl_de(&f)?;
    if !dono_entre(&sddl, donos) || !so_admin_escreve(&sddl) {
        return Err(format!("{} pode ser alterada sem administrador", caminho.display()));
    }
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn so_admin_escreve_e_lista_de_permitidos() {
        assert!(so_admin_escreve("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;S-1-5-21-9)"));
        assert!(so_admin_escreve(
            "O:BAD:AI(A;ID;FA;;;S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464)(A;OICIIOID;GA;;;CO)(A;ID;0x1200a9;;;BU)(A;OICIIOID;GXGR;;;BU)"
        ));
        assert!(so_admin_escreve("O:BAD:P(D;;FA;;;WD)(A;;FA;;;BA)"));
        assert!(so_admin_escreve("O:BAD:P"));
        assert!(!so_admin_escreve("O:BAD:(A;;0x1301bf;;;AU)"));
        assert!(!so_admin_escreve("O:BAD:(A;OICI;FA;;;S-1-5-21-9)"));
        assert!(!so_admin_escreve("O:BAD:(A;;DC;;;WD)"));
        assert!(!so_admin_escreve("O:BAD:(A;;WD;;;S-1-5-21-77)"));
        assert!(!so_admin_escreve("O:BAD:(A;;0x100;;;BU)"));
        assert!(!so_admin_escreve("O:BAD:(A;;0x10;;;BU)"));
        assert!(!so_admin_escreve("O:BAD:(XA;;FA;;;WD;(Member_of {SID(BA)}))"));
        assert!(!so_admin_escreve("O:BAD:(OA;;FA;;;S-1-5-21-9)"));
        assert!(!so_admin_escreve("O:BAD:(ZA;;GA;;;S-1-5-21-9)"));
        assert!(!so_admin_escreve("O:BAD:(A;CIOI;FA;;;S-1-5-21-9)"));
        assert!(so_admin_escreve("O:BAD:(A;CIIO;FA;;;S-1-5-21-9)"));
        assert!(!so_admin_escreve("O:BAD:(A;;XY;;;S-1-5-21-9)"));
        assert!(!so_admin_escreve("O:BAD:(XU;;FA;;;S-1-5-21-9)"));
        assert!(!so_admin_escreve("O:BAD:(A;;FA;;)"));
        assert!(!so_admin_escreve("O:BAD:NO_ACCESS_CONTROL"));
        assert!(!so_admin_escreve("O:BA"));
        assert!(!so_admin_escreve("O:BAD:(A;;FA;;;BA"));
        assert!(!so_admin_escreve("O:BAD:(A;;FA;;;BA)x(A;;FA;;;WD)"));
    }

    #[test]
    fn dono_so_da_lista() {
        assert!(dono_entre("O:BAD:P", &DONOS_ADMIN));
        assert!(dono_entre(&format!("O:{TI}D:P"), &DONOS_ADMIN));
        assert!(!dono_entre(&format!("O:{TI}D:P"), &DONOS_SISTEMA));
        assert!(dono_entre("O:SYG:SYD:P", &DONOS_SISTEMA));
        assert!(!dono_entre("O:S-1-5-21-9D:P(A;;FA;;;SY)", &DONOS_ADMIN));
        assert!(!dono_entre("D:P(A;;FA;;;SY)", &DONOS_ADMIN));
    }

    #[test]
    fn pasta_criada_ja_nasce_com_as_permissoes() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("nova");
        let sid = crate::controle::sid_atual().unwrap();
        let sddl = format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{sid})");
        assert!(criar_pasta(&p, &sddl).unwrap());
        assert!(!criar_pasta(&p, &sddl).unwrap());
        let lido = sddl_do_caminho(&p).unwrap();
        assert!(lido.contains("D:P"), "{lido}");
        assert!(!lido.contains("ID;"), "{lido}");
        assert!(dono_entre(&lido, &[sid.as_str()]), "{lido}");
        assert!(pasta_confiavel(&p, &DONOS_ADMIN).is_err());
    }

    #[test]
    fn atalho_e_recusado_e_movido_de_lado() {
        let d = tempfile::tempdir().unwrap();
        let alvo = d.path().join("alvo");
        std::fs::create_dir(&alvo).unwrap();
        std::fs::write(alvo.join("fica.txt"), b"x").unwrap();
        let link = d.path().join("link");
        let ok = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&alvo).output().unwrap();
        assert!(ok.status.success());
        assert!(sddl_do_caminho(&link).is_err());
        assert!(pasta_confiavel(&link, &DONOS_ADMIN).is_err());
        let afastada = mover_de_lado(&link).unwrap();
        assert!(std::fs::symlink_metadata(&link).is_err());
        assert!(afastada.file_name().unwrap().to_string_lossy().starts_with("link.recusada-"));
        assert!(alvo.join("fica.txt").exists());
    }
}
