use crate::notify::{AcaoBotao, Notificacao, Notifier};
use serde::Serialize;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

pub const PRIMEIRA_CHECAGEM: Duration = Duration::from_secs(30);
pub const INTERVALO: Duration = Duration::from_secs(6 * 3600);
const FALHA_PROCURA: &str = "Não foi possível procurar atualização";

#[derive(Default)]
pub struct Atualizacao {
    pendente: Mutex<Option<Update>>,
    instalando: AtomicBool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EstadoAtualizacao {
    pub atual: String,
    pub disponivel: Option<String>,
    pub instalando: bool,
}

impl Atualizacao {
    fn pendente(&self) -> std::sync::MutexGuard<'_, Option<Update>> {
        self.pendente.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn estado(&self, atual: &str) -> EstadoAtualizacao {
        EstadoAtualizacao {
            atual: atual.to_string(),
            disponivel: self.pendente().as_ref().map(|u| u.version.clone()),
            instalando: self.instalando.load(Ordering::SeqCst),
        }
    }

    fn guardar(&self, update: Update) -> bool {
        let mut p = self.pendente();
        let nova = p.as_ref().is_none_or(|u| u.version != update.version);
        *p = Some(update);
        nova
    }
}

pub fn aviso(versao: &str) -> Notificacao {
    Notificacao {
        titulo: format!("Cleaner {versao} disponível"),
        texto: "Abra Ajustes para atualizar quando quiser.".into(),
        botoes: vec![("Ver".into(), AcaoBotao::AbrirAba { aba: "ajustes".into() })],
    }
}

pub fn estado(app: &AppHandle) -> EstadoAtualizacao {
    app.state::<Atualizacao>().estado(&app.package_info().version.to_string())
}

pub async fn procurar(app: &AppHandle, notifier: Option<&(dyn Notifier + Sync)>) -> Result<Option<String>, String> {
    let updater = app.updater().map_err(|_| FALHA_PROCURA.to_string())?;
    match updater.check().await {
        Ok(Some(update)) => {
            let versao = update.version.clone();
            if app.state::<Atualizacao>().guardar(update)
                && let Some(n) = notifier
            {
                n.enviar(aviso(&versao));
            }
            let _ = app.emit("atualizacao", estado(app));
            Ok(Some(versao))
        }
        Ok(None) => Ok(None),
        Err(e) => {
            crate::diag!("procura de atualização falhou: {e}");
            Err(FALHA_PROCURA.into())
        }
    }
}

pub async fn instalar(app: &AppHandle) -> Result<(), String> {
    let estado = app.state::<Atualizacao>();
    let Some(update) = estado.pendente().clone() else {
        return Err("Nenhuma atualização pendente".into());
    };
    if estado.instalando.swap(true, Ordering::SeqCst) {
        return Err("A atualização já está sendo instalada".into());
    }
    let _ = app.emit("atualizacao", self::estado(app));
    let r = update.download_and_install(|_, _| {}, || {}).await;
    if let Err(e) = r {
        estado.instalando.store(false, Ordering::SeqCst);
        let _ = app.emit("atualizacao", self::estado(app));
        crate::diag!("instalação da atualização falhou: {e}");
        return Err("Não foi possível instalar a atualização".into());
    }
    crate::tray::SAINDO.store(true, Ordering::Relaxed);
    app.restart();
}

pub fn iniciar(app: &AppHandle, notifier: Box<dyn Notifier + Sync>) {
    if cfg!(debug_assertions) {
        return;
    }
    let app = app.clone();
    let lancado = std::thread::Builder::new().name("cleaner-atualizacao".into()).spawn(move || {
        std::thread::sleep(PRIMEIRA_CHECAGEM);
        loop {
            let _ = tauri::async_runtime::block_on(procurar(&app, Some(notifier.as_ref())));
            std::thread::sleep(INTERVALO);
        }
    });
    if let Err(e) = lancado {
        crate::diag!("não foi possível iniciar a procura de atualização: {e}");
    }
}

#[tauri::command]
pub async fn atualizacao_estado(app: AppHandle) -> Result<EstadoAtualizacao, String> {
    Ok(estado(&app))
}

#[tauri::command]
pub async fn atualizacao_procurar(app: AppHandle) -> Result<Option<String>, String> {
    procurar(&app, None).await
}

#[tauri::command]
pub async fn atualizacao_instalar(app: AppHandle) -> Result<(), String> {
    instalar(&app).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checa_30_s_depois_e_a_cada_6_h() {
        assert_eq!(PRIMEIRA_CHECAGEM, Duration::from_secs(30));
        assert_eq!(INTERVALO, Duration::from_secs(21_600));
    }

    #[test]
    fn aviso_leva_para_ajustes_sem_instalar() {
        let n = aviso("0.2.0");
        assert_eq!(n.titulo, "Cleaner 0.2.0 disponível");
        assert_eq!(n.botoes, vec![("Ver".to_string(), AcaoBotao::AbrirAba { aba: "ajustes".into() })]);
    }

    #[test]
    fn estado_sem_pendente() {
        let a = Atualizacao::default();
        assert_eq!(a.estado("0.1.0"), EstadoAtualizacao { atual: "0.1.0".into(), disponivel: None, instalando: false });
    }
}
