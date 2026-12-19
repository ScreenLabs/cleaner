use crate::admin::Tarefa;
use serde::{Deserialize, Serialize};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use tauri_winrt_notification::Toast;

const APP_ID: &str = "com.redescreen.cleaner";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AcaoBotao {
    FecharApp { label: String },
    LimparCaches { caminhos: Vec<PathBuf> },
    AbrirAba { aba: String },
    Tarefa(Tarefa),
    Ignorar,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Notificacao {
    pub titulo: String,
    pub texto: String,
    pub botoes: Vec<(String, AcaoBotao)>,
}

pub trait Notifier: Send {
    fn enviar(&self, n: Notificacao);
}

pub struct ToastNotifier {
    tx: Sender<AcaoBotao>,
    falha_avisada: AtomicBool,
}

impl ToastNotifier {
    pub fn new(tx: Sender<AcaoBotao>) -> Self {
        registrar_app_id();
        ToastNotifier { tx, falha_avisada: AtomicBool::new(false) }
    }
}

fn registrar_app_id() {
    let r = Command::new(crate::paths::sistema32("reg.exe"))
        .args([
            "add",
            "HKCU\\Software\\Classes\\AppUserModelId\\com.redescreen.cleaner",
            "/v",
            "DisplayName",
            "/d",
            "Cleaner",
            "/f",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    match r {
        Ok(o) if o.status.success() => {}
        Ok(o) => crate::diag!("reg add do app id falhou: {}", o.status),
        Err(e) => crate::diag!("reg add do app id falhou: {e}"),
    }
}

impl Notifier for ToastNotifier {
    fn enviar(&self, n: Notificacao) {
        let mut toast = Toast::new(APP_ID).title(&n.titulo).text1(&n.texto);
        for (i, (label, _)) in n.botoes.iter().enumerate() {
            toast = toast.add_button(label, &i.to_string());
        }
        let acoes: Vec<AcaoBotao> = n.botoes.into_iter().map(|(_, a)| a).collect();
        let tx = self.tx.clone();
        let toast = toast.on_activated(move |arg| {
            if let Some(a) = arg.and_then(|s| s.parse::<usize>().ok()).and_then(|i| acoes.get(i)) {
                let _ = tx.send(a.clone());
            }
            Ok(())
        });
        if let Err(e) = toast.show() {
            if !self.falha_avisada.swap(true, Ordering::Relaxed) {
                crate::diag!("não foi possível mostrar a notificação: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acao_botao_serde_roundtrip() {
        let all = vec![
            AcaoBotao::FecharApp { label: "Minecraft".into() },
            AcaoBotao::LimparCaches { caminhos: vec![PathBuf::from("C:\\x\\Cache")] },
            AcaoBotao::AbrirAba { aba: "espaco".into() },
            AcaoBotao::Tarefa(Tarefa::PagefileFixo),
            AcaoBotao::Ignorar,
        ];
        for a in all {
            let j = serde_json::to_string(&a).unwrap();
            assert_eq!(serde_json::from_str::<AcaoBotao>(&j).unwrap(), a);
        }
    }
}
