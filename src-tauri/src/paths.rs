use std::path::{Path, PathBuf};
use std::sync::Once;

pub const PASTA: &str = "Cleaner";
pub const PASTA_ANTIGA: &str = "Vigia";
pub const MARCADOR_AUTOSTART: &str = "autostart-iniciado";
const MIGRANDO: &str = "Cleaner.migrando";
const REPARSE: u32 = 0x400;

static MIGRACAO: Once = Once::new();

fn arquivo_comum(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    m.file_type().is_file() && m.file_attributes() & REPARSE == 0
}

fn diretorio_comum(p: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_dir() && m.file_attributes() & REPARSE == 0)
}

pub fn migrar_de(base: &Path) -> std::io::Result<usize> {
    let antiga = base.join(PASTA_ANTIGA);
    let nova = base.join(PASTA);
    if std::fs::symlink_metadata(&nova).is_ok() || !diretorio_comum(&antiga) {
        return Ok(0);
    }
    let tmp = base.join(MIGRANDO);
    if std::fs::symlink_metadata(&tmp).is_ok() {
        std::fs::remove_dir_all(&tmp)?;
    }
    std::fs::create_dir(&tmp)?;
    let mut copiados = 0;
    for entrada in std::fs::read_dir(&antiga)? {
        let entrada = entrada?;
        if entrada.file_name() == MARCADOR_AUTOSTART || !entrada.metadata().is_ok_and(|m| arquivo_comum(&m)) {
            continue;
        }
        std::fs::copy(entrada.path(), tmp.join(entrada.file_name()))?;
        copiados += 1;
    }
    std::fs::rename(&tmp, &nova)?;
    Ok(copiados)
}

pub fn sistema32(nome: &str) -> PathBuf {
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = vec![0u16; 260];
    let n = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    let dir = if n == 0 || n > buf.len() {
        PathBuf::from("C:\\Windows\\System32")
    } else {
        PathBuf::from(String::from_utf16_lossy(&buf[..n]))
    };
    dir.join(nome)
}

pub fn disco_do_sistema() -> PathBuf {
    let s = sistema32("").to_string_lossy().into_owned();
    let b = s.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        PathBuf::from(format!("{}:\\", (b[0] as char).to_ascii_uppercase()))
    } else {
        PathBuf::from("C:\\")
    }
}

pub fn pasta_conhecida(id: &windows::core::GUID) -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.filter(|s| !s.is_empty()).map(PathBuf::from)
    }
}

pub fn data_dir_in(base: &Path) -> PathBuf {
    let dir = base.join(PASTA);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    MIGRACAO.call_once(|| {
        if let Err(e) = migrar_de(&base) {
            eprintln!("cleaner: não foi possível trazer os dados do Vigia: {e}");
        }
    });
    data_dir_in(&base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migra_arquivos_do_vigia_uma_vez() {
        let base = tempfile::tempdir().unwrap();
        let antiga = base.path().join(PASTA_ANTIGA);
        std::fs::create_dir_all(antiga.join("sub")).unwrap();
        std::fs::write(antiga.join("regras.json"), b"{}").unwrap();
        std::fs::write(antiga.join("historico.jsonl"), b"x\n").unwrap();
        std::fs::write(antiga.join("autostart-iniciado"), b"1").unwrap();
        std::fs::write(antiga.join("sub").join("fora.txt"), b"-").unwrap();
        assert_eq!(migrar_de(base.path()).unwrap(), 2);
        let nova = base.path().join(PASTA);
        assert_eq!(std::fs::read(nova.join("regras.json")).unwrap(), b"{}");
        assert!(!nova.join(MARCADOR_AUTOSTART).exists());
        assert!(!nova.join("sub").exists());
        assert!(antiga.join("regras.json").exists());
        assert!(!base.path().join(MIGRANDO).exists());

        std::fs::write(antiga.join("regras.json"), b"novo").unwrap();
        assert_eq!(migrar_de(base.path()).unwrap(), 0);
        assert_eq!(std::fs::read(nova.join("regras.json")).unwrap(), b"{}");
    }

    #[test]
    fn caminhos_do_sistema_vem_da_api() {
        let s = sistema32("schtasks.exe");
        assert!(s.is_file(), "{s:?}");
        assert!(s.to_string_lossy().to_lowercase().ends_with("\\system32\\schtasks.exe"));
        let d = disco_do_sistema().to_string_lossy().into_owned();
        assert_eq!(d.len(), 3);
        assert!(d.ends_with(":\\"));
        assert!(s.to_string_lossy().to_uppercase().starts_with(&d));
    }

    #[test]
    fn sem_vigia_nao_cria_nada() {
        let base = tempfile::tempdir().unwrap();
        assert_eq!(migrar_de(base.path()).unwrap(), 0);
        assert!(!base.path().join(PASTA).exists());
    }

    #[test]
    fn sobra_de_migracao_interrompida_e_refeita() {
        let base = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(base.path().join(MIGRANDO)).unwrap();
        std::fs::write(base.path().join(MIGRANDO).join("lixo"), b"?").unwrap();
        std::fs::create_dir_all(base.path().join(PASTA_ANTIGA)).unwrap();
        std::fs::write(base.path().join(PASTA_ANTIGA).join("disco.jsonl"), b"d").unwrap();
        assert_eq!(migrar_de(base.path()).unwrap(), 1);
        assert!(!base.path().join(PASTA).join("lixo").exists());
    }
}
