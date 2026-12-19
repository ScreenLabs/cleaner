use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Default)]
pub struct Progresso {
    etapa: AtomicU64,
    feitos: AtomicU64,
    total: AtomicU64,
    arquivos: AtomicU64,
    bytes: AtomicU64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ProgressoDto {
    pub etapa: u64,
    pub feitos: u64,
    pub total: u64,
    pub arquivos: u64,
    pub bytes: u64,
}

impl Progresso {
    pub fn zerar(&self) {
        for a in [&self.etapa, &self.feitos, &self.total, &self.arquivos, &self.bytes] {
            a.store(0, Ordering::Relaxed);
        }
    }

    pub fn etapa(&self, etapa: u64, total: u64) {
        self.feitos.store(0, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        self.etapa.store(etapa, Ordering::Relaxed);
    }

    pub fn somar_total(&self, n: u64) {
        self.total.fetch_add(n, Ordering::Relaxed);
    }

    pub fn item(&self) {
        self.feitos.fetch_add(1, Ordering::Relaxed);
    }

    pub fn arquivo(&self, bytes: u64) {
        self.arquivos.fetch_add(1, Ordering::Relaxed);
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    pub fn ler(&self) -> ProgressoDto {
        ProgressoDto {
            etapa: self.etapa.load(Ordering::Relaxed),
            feitos: self.feitos.load(Ordering::Relaxed),
            total: self.total.load(Ordering::Relaxed),
            arquivos: self.arquivos.load(Ordering::Relaxed),
            bytes: self.bytes.load(Ordering::Relaxed),
        }
    }
}

pub fn marcar(p: Option<&Progresso>, f: impl FnOnce(&Progresso)) {
    if let Some(p) = p {
        f(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etapa_zera_o_contador_da_etapa_mas_acumula_arquivos() {
        let p = Progresso::default();
        p.etapa(1, 3);
        p.item();
        p.arquivo(100);
        p.arquivo(50);
        assert_eq!(p.ler(), ProgressoDto { etapa: 1, feitos: 1, total: 3, arquivos: 2, bytes: 150 });
        p.etapa(2, 0);
        p.somar_total(4);
        p.item();
        assert_eq!(p.ler(), ProgressoDto { etapa: 2, feitos: 1, total: 4, arquivos: 2, bytes: 150 });
    }

    #[test]
    fn zerar_limpa_tudo() {
        let p = Progresso::default();
        p.etapa(3, 9);
        p.arquivo(7);
        p.zerar();
        assert_eq!(p.ler(), ProgressoDto { etapa: 0, feitos: 0, total: 0, arquivos: 0, bytes: 0 });
    }

    #[test]
    fn marcar_sem_progresso_nao_faz_nada() {
        marcar(None, |p| p.item());
        let p = Progresso::default();
        marcar(Some(&p), |p| p.item());
        assert_eq!(p.ler().feitos, 1);
    }
}
