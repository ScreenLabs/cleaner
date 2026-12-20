pub mod admin;
pub mod atualizacao;
pub mod autostart_antigo;
pub mod classify;
pub mod commands;
pub mod controle;
pub mod copias;
pub mod diag;
pub mod freio;
pub mod cleanup;
pub mod dups;
pub mod history;
pub mod idle;
pub mod kill;
pub mod metrics;
pub mod monitor;
pub mod notify;
pub mod pool;
pub mod progresso;
pub mod quarentena;
pub mod paths;
pub mod procs;
pub mod rules;
pub mod seguranca;
pub mod space;
pub mod tray;
pub mod triggers;
pub mod wiztree;
pub mod worktrees;
pub mod wtjob;

use commands::AppState;
use notify::{AcaoBotao, ToastNotifier};
use tauri::Manager;
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use windows::Win32::System::Threading::{ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, SetPriorityClass};


fn primeira_execucao_autostart(app: &tauri::AppHandle, data_dir: &std::path::Path) {
    if cfg!(debug_assertions) {
        return;
    }
    let marcador = data_dir.join(paths::MARCADOR_AUTOSTART);
    let tinha_vigia = autostart_antigo::remover();
    if marcador.exists() && !tinha_vigia {
        return;
    }
    match app.autolaunch().enable() {
        Ok(()) => {
            if let Err(e) = std::fs::write(&marcador, b"1") {
                crate::diag!("não foi possível gravar o marcador do autostart: {e}");
            }
        }
        Err(e) => crate::diag!("não foi possível ativar o início com o Windows: {e}"),
    }
}

fn receber_botoes(app: tauri::AppHandle, estado: AppState, rx: std::sync::mpsc::Receiver<AcaoBotao>) {
    let lancado = std::thread::Builder::new().name("cleaner-toast".into()).spawn(move || {
        while let Ok(acao) = rx.recv() {
            let app = app.clone();
            let estado = estado.clone();
            let lancado = std::thread::Builder::new().name("cleaner-acao".into()).spawn(move || {
                if let Some(aba) = commands::tratar_botao(&estado, acao) {
                    tray::abrir_aba(&app, aba);
                }
            });
            if let Err(e) = lancado {
                crate::diag!("não foi possível executar a ação da notificação: {e}");
            }
        }
    });
    if let Err(e) = lancado {
        crate::diag!("não foi possível iniciar o receptor de notificações: {e}");
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let simulacao =
        std::env::args().any(|a| a == "--simulacao") || ["CLEANER_SIMULAR", "VIGIA_SIMULAR"].iter().any(|n| std::env::var(n).is_ok_and(|v| v == "1"));
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::abrir_janela(app);
        }))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, None))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            unsafe {
                if let Err(e) = SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS) {
                    crate::diag!("não foi possível ajustar a prioridade: {e}");
                }
            }
            let data_dir = paths::data_dir();
            let (tx, rx) = std::sync::mpsc::channel();
            app.manage(atualizacao::Atualizacao::default());
            atualizacao::iniciar(app.handle(), Box::new(ToastNotifier::new(tx.clone())));
            let estado = monitor::start(data_dir.clone(), Box::new(ToastNotifier::new(tx)), simulacao);
            let state = AppState::new(estado, data_dir.clone(), simulacao);
            app.manage(state.clone());
            controle::iniciar(state.clone());
            receber_botoes(app.handle().clone(), state, rx);
            primeira_execucao_autostart(app.handle(), &data_dir);
            tray::criar(app.handle())?;
            Ok(())
        })
        .on_window_event(|window, event| match event {
            _ if window.label() == tray::CARTAO => tray::evento_cartao(window, event),
            tauri::WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                if let Err(e) = window.destroy() {
                    crate::diag!("não foi possível fechar a janela: {e}");
                }
            }
            tauri::WindowEvent::Destroyed => {
                if let Some(s) = window.try_state::<AppState>() {
                    s.descartar_dups();
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            commands::agora,
            commands::mortos,
            commands::presos,
            commands::matar,
            commands::fechar_app,
            commands::wt_iniciar,
            commands::wt_estado,
            commands::wiz_situacao,
            commands::wiz_estado,
            commands::wiz_iniciar,
            commands::wiz_abrir,
            commands::wiz_site,
            commands::raizes_dups,
            commands::pastas_projetos_padrao,
            commands::wt_remover,
            commands::quarentena_estado,
            commands::quarentena_esvaziar,
            commands::espaco_caches,
            commands::varredura_status,
            commands::limpar_cache,
            commands::docker_prune,
            commands::dups_iniciar,
            commands::dups_status,
            commands::dups_cancelar,
            commands::dups_apagar,
            commands::historico,
            commands::regras,
            commands::salvar_regras,
            commands::tarefa,
            commands::pool_tags,
            commands::aba_pendente,
            commands::abrir_painel,
            commands::fechar_cartao,
            atualizacao::atualizacao_estado,
            atualizacao::atualizacao_procurar,
            atualizacao::atualizacao_instalar,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");
    app.run(|_app, event| {
        if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
            if code.is_none() && !tray::SAINDO.load(std::sync::atomic::Ordering::Relaxed) {
                api.prevent_exit();
            }
        }
    });
}
