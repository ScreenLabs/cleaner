use crate::{copias, seguranca};
use chrono::{Duration, Local, NaiveDateTime};
use serde::Serialize;
use std::fs::File;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, MOVE_FILE_FLAGS, MoveFileExW, SetFileAttributesW};
use windows::core::HSTRING;

pub const PASTA: &str = ".cleaner-quarentena";
pub const DIAS: i64 = 7;
const SUFIXO_TAMANHO: &str = ".tamanho";
const FORMATO: &str = "%Y%m%d-%H%M%S";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct QuarentenaEstado {
    pub itens: usize,
    pub bytes: u64,
}

pub fn raiz_de(caminho: &Path) -> Option<PathBuf> {
    if !copias::disco_fixo(caminho) {
        return None;
    }
    let s = caminho.to_string_lossy();
    Some(PathBuf::from(&s[..3]).join(PASTA))
}

pub fn raizes(sid: &str) -> Vec<PathBuf> {
    copias::discos_fixos().into_iter().flat_map(|d| [d.join(PASTA), alternativa(&d.join(PASTA), sid)]).collect()
}

fn do_usuario(raiz: &Path, sid: &str) -> Result<bool, String> {
    if std::fs::symlink_metadata(raiz).is_err() {
        return Ok(false);
    }
    let f = seguranca::abrir(raiz, seguranca::READ_CONTROL | seguranca::LER_ATRIBUTOS).map_err(|e| format!("{}: {e}", raiz.display()))?;
    match conferir_dono(&f, raiz, sid) {
        Ok(()) => Ok(true),
        Err(Falha::Alheia(_)) => Ok(false),
        Err(Falha::Outra(m)) => Err(m),
    }
}

pub fn sddl(sid: &str) -> String {
    format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{sid})")
}

fn pasta_comum(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && m.file_attributes() & seguranca::REPARSE == 0)
}

enum Falha {
    Alheia(String),
    Outra(String),
}

fn conferir_dono(f: &File, raiz: &Path, sid: &str) -> Result<(), Falha> {
    let m = f.metadata().map_err(|e| Falha::Outra(e.to_string()))?;
    if m.file_attributes() & seguranca::REPARSE != 0 || !m.is_dir() {
        return Err(Falha::Alheia(format!("a quarentena {} é suspeita", raiz.display())));
    }
    if !seguranca::dono_entre(&seguranca::sddl_de(f).map_err(Falha::Outra)?, &[sid]) {
        return Err(Falha::Alheia(format!("a quarentena {} pertence a outra conta", raiz.display())));
    }
    Ok(())
}

fn preparar_em(raiz: &Path, sid: &str) -> Result<File, Falha> {
    let criou = seguranca::criar_pasta(raiz, &sddl(sid)).map_err(Falha::Outra)?;
    let f = seguranca::abrir(raiz, seguranca::READ_CONTROL | seguranca::LER_ATRIBUTOS | seguranca::WRITE_DAC)
        .map_err(|e| Falha::Outra(format!("{}: {e}", raiz.display())))?;
    conferir_dono(&f, raiz, sid)?;
    if criou {
        let _ = unsafe { SetFileAttributesW(&HSTRING::from(raiz.as_os_str()), FILE_ATTRIBUTE_HIDDEN) };
    } else {
        seguranca::aplicar(&f, &sddl(sid)).map_err(Falha::Outra)?;
    }
    Ok(f)
}

pub fn alternativa(raiz: &Path, sid: &str) -> PathBuf {
    raiz.with_file_name(format!("{PASTA}-{sid}"))
}

pub fn preparar(raiz: &Path, sid: &str) -> Result<(PathBuf, File), String> {
    if !crate::wiztree::sid_valido(sid) {
        return Err("usuário inválido".into());
    }
    match preparar_em(raiz, sid) {
        Ok(f) => Ok((raiz.to_path_buf(), f)),
        Err(Falha::Outra(m)) => Err(m),
        Err(Falha::Alheia(m)) => {
            let alt = alternativa(raiz, sid);
            match preparar_em(&alt, sid) {
                Ok(f) => Ok((alt, f)),
                Err(Falha::Alheia(m2) | Falha::Outra(m2)) => Err(format!("{m}; {m2}")),
            }
        }
    }
}

pub fn mover(caminho: &Path, raiz: &Path, sid: &str, bytes: u64) -> Result<PathBuf, String> {
    let (raiz, _raiz) = preparar(raiz, sid)?;
    let lote = raiz.join(Local::now().format(FORMATO).to_string());
    match std::fs::create_dir(&lote) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("não foi possível preparar a quarentena: {e}")),
    }
    if !pasta_comum(&lote) {
        return Err(format!("{} é suspeita", lote.display()));
    }
    let nome = caminho.file_name().ok_or("caminho sem nome")?.to_string_lossy().into_owned();
    let mut destino = lote.join(&nome);
    let mut n = 2;
    while std::fs::symlink_metadata(&destino).is_ok() || std::fs::symlink_metadata(tamanho_de(&destino)).is_ok() {
        destino = lote.join(format!("{nome}-{n}"));
        n += 1;
    }
    unsafe {
        MoveFileExW(&HSTRING::from(caminho.as_os_str()), &HSTRING::from(destino.as_os_str()), MOVE_FILE_FLAGS(0))
            .map_err(|e| format!("não foi possível mover para a quarentena: {e}"))?;
    }
    let _ = std::fs::write(tamanho_de(&destino), bytes.to_string());
    Ok(destino)
}

fn tamanho_de(destino: &Path) -> PathBuf {
    let mut s = destino.as_os_str().to_owned();
    s.push(SUFIXO_TAMANHO);
    PathBuf::from(s)
}

fn lotes(raiz: &Path) -> Vec<(PathBuf, Option<NaiveDateTime>)> {
    if !pasta_comum(raiz) {
        return Vec::new();
    }
    let Ok(rd) = std::fs::read_dir(raiz) else { return Vec::new() };
    rd.flatten()
        .map(|e| e.path())
        .filter(|p| pasta_comum(p))
        .map(|p| {
            let quando = p.file_name().and_then(|n| NaiveDateTime::parse_from_str(&n.to_string_lossy(), FORMATO).ok());
            (p, quando)
        })
        .collect()
}

fn medir_lote(lote: &Path) -> QuarentenaEstado {
    let mut e = QuarentenaEstado::default();
    let Ok(rd) = std::fs::read_dir(lote) else { return e };
    for p in rd.flatten().map(|x| x.path()) {
        let nome = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if nome.ends_with(SUFIXO_TAMANHO) {
            e.bytes += std::fs::read_to_string(&p).ok().and_then(|t| t.trim().parse::<u64>().ok()).unwrap_or(0);
        } else {
            e.itens += 1;
        }
    }
    e
}

pub fn estado(raizes: &[PathBuf], sid: &str) -> QuarentenaEstado {
    let mut total = QuarentenaEstado::default();
    for r in raizes {
        if !do_usuario(r, sid).unwrap_or(false) {
            continue;
        }
        for (lote, quando) in lotes(r) {
            if quando.is_some() {
                let e = medir_lote(&lote);
                total.itens += e.itens;
                total.bytes += e.bytes;
            }
        }
    }
    total
}

pub fn purgar(raizes: &[PathBuf], sid: &str, agora: NaiveDateTime, dias: Option<i64>) -> Result<QuarentenaEstado, String> {
    let mut feito = QuarentenaEstado::default();
    let mut falhas = Vec::new();
    for r in raizes {
        match do_usuario(r, sid) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => {
                falhas.push(e);
                continue;
            }
        }
        for (lote, quando) in lotes(r) {
            let Some(quando) = quando else { continue };
            if dias.is_some_and(|d| agora - quando < Duration::days(d)) {
                continue;
            }
            let e = medir_lote(&lote);
            match std::fs::remove_dir_all(&lote) {
                Ok(_) => {
                    feito.itens += e.itens;
                    feito.bytes += e.bytes;
                }
                Err(err) => falhas.push(format!("{}: {err}", lote.display())),
            }
        }
    }
    if falhas.is_empty() { Ok(feito) } else { Err(falhas.join("; ")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eu() -> String {
        crate::controle::sid_atual().unwrap()
    }

    #[test]
    fn raiz_fica_no_mesmo_disco() {
        assert_eq!(raiz_de(Path::new("C:\\wt\\proj")), Some(PathBuf::from("C:\\.cleaner-quarentena")));
        assert_eq!(raiz_de(Path::new("\\\\srv\\share\\proj")), None);
    }

    #[test]
    fn move_esconde_mede_e_purga_so_o_vencido() {
        let d = tempfile::tempdir().unwrap();
        let raiz = d.path().join(PASTA);
        let proj = d.path().join("proj");
        std::fs::create_dir_all(proj.join(".git").join("objects")).unwrap();
        let pack = proj.join(".git").join("objects").join("pack.idx");
        std::fs::write(&pack, b"x").unwrap();
        let mut p = std::fs::metadata(&pack).unwrap().permissions();
        p.set_readonly(true);
        std::fs::set_permissions(&pack, p).unwrap();
        let destino = mover(&proj, &raiz, &eu(), 1234).unwrap();
        assert!(!proj.exists());
        assert!(destino.join(".git").join("objects").join("pack.idx").exists());
        assert!(std::fs::metadata(&raiz).unwrap().file_attributes() & 0x2 != 0);
        let sddl_raiz = seguranca::sddl_do_caminho(&raiz).unwrap();
        assert!(sddl_raiz.contains("D:P"), "{sddl_raiz}");
        std::fs::create_dir_all(d.path().join("proj")).unwrap();
        let segundo = mover(&d.path().join("proj"), &raiz, &eu(), 6).unwrap();
        assert_ne!(segundo, destino);
        assert_eq!(estado(std::slice::from_ref(&raiz), &eu()), QuarentenaEstado { itens: 2, bytes: 1240 });

        let velho = raiz.join("20000101-000000");
        std::fs::create_dir_all(velho.join("antigo")).unwrap();
        std::fs::write(velho.join("antigo.tamanho"), b"10").unwrap();
        let estranho = raiz.join("nao-e-lote");
        std::fs::create_dir_all(&estranho).unwrap();
        let agora = Local::now().naive_local();
        let r = purgar(std::slice::from_ref(&raiz), &eu(), agora, Some(DIAS)).unwrap();
        assert_eq!(r, QuarentenaEstado { itens: 1, bytes: 10 });
        assert!(!velho.exists());
        assert!(destino.exists());
        assert!(estranho.exists());
        let r = purgar(std::slice::from_ref(&raiz), &eu(), agora + Duration::seconds(5), None).unwrap();
        assert_eq!(r.itens, 2);
        assert!(!destino.exists());
        assert_eq!(estado(std::slice::from_ref(&raiz), &eu()), QuarentenaEstado::default());
    }

    #[test]
    fn quarentena_atalho_ou_alheia_usa_o_nome_com_sid() {
        let d = tempfile::tempdir().unwrap();
        let alvo = d.path().join("alvo");
        std::fs::create_dir(&alvo).unwrap();
        let raiz = d.path().join(PASTA);
        let ok = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&raiz).arg(&alvo).output().unwrap();
        assert!(ok.status.success());
        let proj = d.path().join("proj");
        std::fs::create_dir(&proj).unwrap();
        let destino = mover(&proj, &raiz, &eu(), 5).unwrap();
        let alt = alternativa(&raiz, &eu());
        assert_eq!(alt.file_name().unwrap().to_string_lossy(), format!(".cleaner-quarentena-{}", eu()));
        assert!(destino.starts_with(&alt));
        assert_eq!(std::fs::read_dir(&alvo).unwrap().count(), 0);
        let ambas = [raiz.clone(), alt.clone()];
        assert_eq!(estado(&ambas, &eu()), QuarentenaEstado { itens: 1, bytes: 5 });
        let r = purgar(&ambas, &eu(), Local::now().naive_local() + Duration::seconds(5), None).unwrap();
        assert_eq!(r.itens, 1);
        assert_eq!(std::fs::read_dir(&alvo).unwrap().count(), 0);

        let outra = d.path().join("outra");
        std::fs::create_dir(&outra).unwrap();
        let alheio = "S-1-5-21-1-2-3-4242";
        assert!(!do_usuario(&outra, alheio).unwrap());
        assert_eq!(estado(std::slice::from_ref(&outra), alheio), QuarentenaEstado::default());
        assert!(raizes(&eu()).iter().any(|r| r.to_string_lossy().ends_with(&format!(".cleaner-quarentena-{}", eu()))));
    }
}
