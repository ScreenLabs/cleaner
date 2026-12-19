use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const ARQUIVO: &str = "cleaner.log";
pub const ANTIGO: &str = "cleaner.log.1";
pub const LIMITE: u64 = 1024 * 1024;

static TRAVA: Mutex<()> = Mutex::new(());

#[macro_export]
macro_rules! diag {
    ($($arg:tt)*) => {
        $crate::diag::registrar(&format!($($arg)*))
    };
}

pub fn precisa_girar(tamanho_atual: u64, novo: usize, limite: u64) -> bool {
    tamanho_atual > 0 && tamanho_atual + novo as u64 > limite
}

pub fn gravar_em(dir: &Path, linha: &str, limite: u64) -> std::io::Result<()> {
    let arquivo = dir.join(ARQUIVO);
    let atual = std::fs::metadata(&arquivo).map(|m| m.len()).unwrap_or(0);
    if precisa_girar(atual, linha.len() + 1, limite) {
        let antigo = dir.join(ANTIGO);
        let _ = std::fs::remove_file(&antigo);
        std::fs::rename(&arquivo, &antigo)?;
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&arquivo)?;
    writeln!(f, "{linha}")
}

fn pasta() -> PathBuf {
    crate::paths::data_dir()
}

pub fn registrar(msg: &str) {
    eprintln!("cleaner: {msg}");
    let linha = format!("{} {msg}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"));
    let _trava = TRAVA.lock().unwrap_or_else(|p| p.into_inner());
    let _ = gravar_em(&pasta(), &linha, LIMITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gira_so_quando_passa_do_limite() {
        assert!(!precisa_girar(0, 50, 10));
        assert!(!precisa_girar(5, 5, 10));
        assert!(precisa_girar(6, 5, 10));
    }

    #[test]
    fn guarda_um_arquivo_antigo() {
        let dir = tempfile::tempdir().unwrap();
        gravar_em(dir.path(), "aaaa", 12).unwrap();
        gravar_em(dir.path(), "bbbb", 12).unwrap();
        gravar_em(dir.path(), "cccc", 12).unwrap();
        gravar_em(dir.path(), "dddd", 12).unwrap();
        let atual = std::fs::read_to_string(dir.path().join(ARQUIVO)).unwrap();
        let antigo = std::fs::read_to_string(dir.path().join(ANTIGO)).unwrap();
        assert_eq!(atual.lines().collect::<Vec<_>>(), ["cccc", "dddd"]);
        assert_eq!(antigo.lines().collect::<Vec<_>>(), ["aaaa", "bbbb"]);
    }
}
