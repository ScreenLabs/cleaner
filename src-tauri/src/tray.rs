use crate::commands::{AppState, Nivel};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, Theme, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Window, WindowEvent};

pub const JANELA: &str = "principal";
pub const CARTAO: &str = "cartao";
const TRAY_ID: &str = "cleaner";
const TOOLTIP_A_CADA: Duration = Duration::from_secs(5);
const CARTAO_LARGURA: f64 = 360.0;
const CARTAO_ALTURA: f64 = 430.0;
const CARTAO_MARGEM: f64 = 12.0;
const REABRIR_APOS: Duration = Duration::from_millis(400);
pub const ATRASO_ABRIR: Duration = Duration::from_millis(150);
pub const GRACA_BLUR: Duration = Duration::from_millis(700);
pub const PRAZO_SEM_FOCO: Duration = Duration::from_secs(20);

pub static SAINDO: AtomicBool = AtomicBool::new(false);
static CARTAO_COM_FOCO: AtomicBool = AtomicBool::new(false);
static CARTAO_ABRINDO: AtomicBool = AtomicBool::new(false);
static CARTAO_GERACAO: AtomicU64 = AtomicU64::new(0);
static CARTAO_MOSTRADO_EM: Mutex<Option<Instant>> = Mutex::new(None);
static CARTAO_FECHADO_EM: Mutex<Option<Instant>> = Mutex::new(None);

fn em_outra_thread(nome: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(nome.into()).spawn(f) {
        crate::diag!("não foi possível iniciar {nome}: {e}");
    }
}

fn construir_janela(app: &AppHandle) {
    let criada = WebviewWindowBuilder::new(app, JANELA, WebviewUrl::App("index.html".into()))
        .title("Cleaner")
        .inner_size(960.0, 640.0)
        .min_inner_size(760.0, 520.0)
        .theme(Some(Theme::Light))
        .build();
    match criada {
        Ok(_) => crate::diag!("janela aberta"),
        Err(e) => crate::diag!("não foi possível abrir a janela: {e}"),
    }
}

pub fn abrir_janela(app: &AppHandle) -> bool {
    if let Some(w) = app.get_webview_window(JANELA) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return true;
    }
    let app = app.clone();
    em_outra_thread("cleaner-janela", move || construir_janela(&app));
    false
}

pub fn abrir_aba(app: &AppHandle, aba: String) {
    if let Some(s) = app.try_state::<AppState>() {
        *s.aba_pendente.lock().unwrap_or_else(|p| p.into_inner()) = Some(aba.clone());
    }
    if abrir_janela(app) {
        if let Some(s) = app.try_state::<AppState>() {
            s.aba_pendente.lock().unwrap_or_else(|p| p.into_inner()).take();
        }
        let _ = app.emit("abrir-aba", aba);
    }
}

pub fn posicao_cartao(area: (i32, i32, u32, u32), clique: (f64, f64), tamanho: (u32, u32), margem: i32) -> (i32, i32) {
    let (ax, ay, aw, ah) = (area.0, area.1, area.2 as i32, area.3 as i32);
    let (w, h) = (tamanho.0 as i32, tamanho.1 as i32);
    let min_x = ax + margem;
    let max_x = (ax + aw - w - margem).max(min_x);
    let x = (clique.0 as i32 - w / 2).clamp(min_x, max_x);
    let embaixo = clique.1 as i32 >= ay + ah / 2;
    let y = if embaixo { ay + ah - h - margem } else { ay + margem };
    (x, y.max(ay))
}

fn marcar_fechado() {
    *CARTAO_FECHADO_EM.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
}

fn fechado_ha_pouco() -> bool {
    CARTAO_FECHADO_EM.lock().unwrap_or_else(|p| p.into_inner()).is_some_and(|t| t.elapsed() < REABRIR_APOS)
}

fn mostrado_ha() -> Option<Duration> {
    CARTAO_MOSTRADO_EM.lock().unwrap_or_else(|p| p.into_inner()).map(|t| t.elapsed())
}

pub fn fechar_no_blur(desde_mostrado: Option<Duration>) -> bool {
    desde_mostrado.is_some_and(|d| d >= GRACA_BLUR)
}

pub fn desistir_sem_foco(geracao_aberta: u64, geracao_atual: u64, com_foco: bool, desde_mostrado: Option<Duration>) -> bool {
    geracao_aberta == geracao_atual && !com_foco && desde_mostrado.is_some_and(|d| d >= PRAZO_SEM_FOCO)
}

pub fn fechar_cartao(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(CARTAO) {
        crate::diag!("cartão fechado");
        marcar_fechado();
        if let Err(e) = w.destroy() {
            crate::diag!("não foi possível fechar o cartão: {e}");
        }
    }
}

pub fn evento_cartao(window: &Window, event: &WindowEvent) {
    match event {
        WindowEvent::Focused(true) => {
            CARTAO_COM_FOCO.store(true, Ordering::SeqCst);
            crate::diag!("cartão com foco");
        }
        WindowEvent::Focused(false) => {
            CARTAO_COM_FOCO.store(false, Ordering::SeqCst);
            let desde = mostrado_ha();
            if !fechar_no_blur(desde) {
                crate::diag!("cartão perdeu o foco logo ao abrir ({desde:?}), continua aberto");
                return;
            }
            crate::diag!("cartão perdeu o foco, fechando");
            marcar_fechado();
            if let Err(e) = window.destroy() {
                crate::diag!("não foi possível fechar o cartão: {e}");
            }
        }
        WindowEvent::Destroyed => {
            CARTAO_COM_FOCO.store(false, Ordering::SeqCst);
            *CARTAO_MOSTRADO_EM.lock().unwrap_or_else(|p| p.into_inner()) = None;
            marcar_fechado();
        }
        _ => {}
    }
}

fn posicionar(app: &AppHandle, w: &WebviewWindow, clique: PhysicalPosition<f64>) {
    let monitor = app
        .monitor_from_point(clique.x, clique.y)
        .ok()
        .flatten()
        .or_else(|| app.primary_monitor().ok().flatten())
        .or_else(|| app.available_monitors().ok().and_then(|m| m.into_iter().next()));
    let Some(m) = monitor else { return };
    let escala = m.scale_factor();
    let area = m.work_area();
    let tamanho = w
        .outer_size()
        .map(|s| (s.width, s.height))
        .unwrap_or(((CARTAO_LARGURA * escala) as u32, (CARTAO_ALTURA * escala) as u32));
    let (x, y) = posicao_cartao(
        (area.position.x, area.position.y, area.size.width, area.size.height),
        (clique.x, clique.y),
        tamanho,
        (CARTAO_MARGEM * escala) as i32,
    );
    let _ = w.set_position(PhysicalPosition::new(x, y));
}

fn trazer_pra_frente(app: &AppHandle, w: &WebviewWindow) {
    let _ = w.set_focus();
    let Ok(h) = w.hwnd() else { return };
    let bruto = h.0 as isize;
    let _ = app.run_on_main_thread(move || forcar_frente(bruto));
}

fn forcar_frente(bruto: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow};
    unsafe {
        let alvo = HWND(bruto as *mut core::ffi::c_void);
        let meu = GetCurrentThreadId();
        let dono = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let anexou = dono != 0 && dono != meu && AttachThreadInput(meu, dono, true).as_bool();
        let _ = BringWindowToTop(alvo);
        let ok = SetForegroundWindow(alvo).as_bool();
        if anexou {
            let _ = AttachThreadInput(meu, dono, false);
        }
        if !ok {
            crate::diag!("o Windows não deixou o cartão ficar na frente");
        }
    }
}

fn construir_cartao(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    WebviewWindowBuilder::new(app, CARTAO, WebviewUrl::App("index.html?v=cartao".into()))
        .title("Cleaner")
        .inner_size(CARTAO_LARGURA, CARTAO_ALTURA)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .decorations(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .shadow(true)
        .visible(false)
        .focused(true)
        .theme(Some(Theme::Light))
        .build()
}

fn abrir_cartao(app: &AppHandle, clique: PhysicalPosition<f64>) {
    std::thread::sleep(ATRASO_ABRIR);
    CARTAO_COM_FOCO.store(false, Ordering::SeqCst);
    let geracao = CARTAO_GERACAO.fetch_add(1, Ordering::SeqCst) + 1;
    let w = match construir_cartao(app) {
        Ok(w) => w,
        Err(e) => {
            crate::diag!("não foi possível abrir o cartão, abrindo a janela: {e}");
            abrir_janela(app);
            return;
        }
    };
    posicionar(app, &w, clique);
    if let Err(e) = w.show() {
        crate::diag!("não foi possível mostrar o cartão, abrindo a janela: {e}");
        let _ = w.destroy();
        abrir_janela(app);
        return;
    }
    *CARTAO_MOSTRADO_EM.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
    crate::diag!("cartão aberto em {},{}", clique.x, clique.y);
    trazer_pra_frente(app, &w);
    std::thread::sleep(GRACA_BLUR);
    if CARTAO_GERACAO.load(Ordering::SeqCst) == geracao && !CARTAO_COM_FOCO.load(Ordering::SeqCst) {
        if let Some(w) = app.get_webview_window(CARTAO) {
            crate::diag!("cartão sem foco depois de abrir, tentando de novo");
            trazer_pra_frente(app, &w);
        }
    }
    std::thread::sleep(PRAZO_SEM_FOCO.saturating_sub(GRACA_BLUR));
    if desistir_sem_foco(geracao, CARTAO_GERACAO.load(Ordering::SeqCst), CARTAO_COM_FOCO.load(Ordering::SeqCst), mostrado_ha()) {
        crate::diag!("cartão ficou {PRAZO_SEM_FOCO:?} sem foco, fechando");
        fechar_cartao(app);
    }
}

pub fn alternar_cartao(app: &AppHandle, clique: PhysicalPosition<f64>) {
    if app.get_webview_window(CARTAO).is_some() {
        fechar_cartao(app);
        return;
    }
    if fechado_ha_pouco() {
        crate::diag!("clique logo depois de fechar o cartão, ignorado");
        return;
    }
    if CARTAO_ABRINDO.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    em_outra_thread("cleaner-cartao", move || {
        abrir_cartao(&app, clique);
        CARTAO_ABRINDO.store(false, Ordering::SeqCst);
    });
}

fn tooltip(resumo: &str) -> String {
    if resumo.is_empty() { "Cleaner".into() } else { resumo.into() }
}

pub fn pintar_ponto(rgba: &mut [u8], largura: u32, altura: u32, cor: [u8; 3]) {
    let lado = largura.min(altura) as f64;
    let raio = lado * 0.26;
    let borda = (lado * 0.06).max(1.0);
    let cx = largura as f64 - raio - borda;
    let cy = altura as f64 - raio - borda;
    for y in 0..altura {
        for x in 0..largura {
            let d = ((x as f64 + 0.5 - cx).powi(2) + (y as f64 + 0.5 - cy).powi(2)).sqrt();
            let pixel = match d {
                d if d <= raio => [cor[0], cor[1], cor[2], 255],
                d if d <= raio + borda => [255, 255, 255, 255],
                _ => continue,
            };
            let i = ((y * largura + x) * 4) as usize;
            if let Some(p) = rgba.get_mut(i..i + 4) {
                p.copy_from_slice(&pixel);
            }
        }
    }
}

fn cor_nivel(n: Nivel) -> Option<[u8; 3]> {
    match n {
        Nivel::Ok => Some([0x1f, 0x9d, 0x55]),
        Nivel::Atencao => Some([0xd9, 0x8a, 0x00]),
        Nivel::Perigo => Some([0xe5, 0x48, 0x4d]),
        Nivel::Sem => None,
    }
}

fn icone_com_nivel(base: &Image<'_>, n: Nivel) -> Image<'static> {
    let mut rgba = base.rgba().to_vec();
    if let Some(cor) = cor_nivel(n) {
        pintar_ponto(&mut rgba, base.width(), base.height(), cor);
    }
    Image::new_owned(rgba, base.width(), base.height())
}

pub fn sair(app: &AppHandle) {
    SAINDO.store(true, Ordering::Relaxed);
    app.exit(0);
}

pub fn criar(app: &AppHandle) -> tauri::Result<()> {
    let abrir = MenuItem::with_id(app, "abrir", "Abrir", true, None::<&str>)?;
    let sair_item = MenuItem::with_id(app, "sair", "Sair", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&abrir, &sair_item])?;
    let resumo = app.state::<AppState>().resumo();
    let mut b = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(tooltip(&resumo))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, ev| match ev.id().as_ref() {
            "abrir" => {
                fechar_cartao(app);
                abrir_janela(app);
            }
            "sair" => sair(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, ev| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, position, .. } = ev {
                alternar_cartao(tray.app_handle(), position);
            }
        });
    let base = app.default_window_icon().map(|i| i.clone().to_owned());
    if let Some(icon) = &base {
        b = b.icon(icon.clone());
    }
    b.build(app)?;
    let handle = app.clone();
    let lancado = std::thread::Builder::new().name("cleaner-tooltip".into()).spawn(move || {
        let mut ultimo = String::new();
        let mut ultimo_nivel = Nivel::Sem;
        loop {
            std::thread::sleep(TOOLTIP_A_CADA);
            let Some(s) = handle.try_state::<AppState>() else { continue };
            let resumo = s.resumo();
            let nivel = s.nivel();
            let Some(t) = handle.tray_by_id(TRAY_ID) else { continue };
            if resumo != ultimo {
                let _ = t.set_tooltip(Some(tooltip(&resumo)));
                ultimo = resumo;
            }
            if nivel != ultimo_nivel {
                if let Some(icon) = &base {
                    let _ = t.set_icon(Some(icone_com_nivel(icon, nivel)));
                }
                ultimo_nivel = nivel;
            }
        }
    });
    if let Err(e) = lancado {
        crate::diag!("não foi possível iniciar o atualizador do tooltip: {e}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: (i32, i32, u32, u32) = (0, 0, 1920, 1032);

    #[test]
    fn cartao_fica_acima_da_barra_perto_do_icone() {
        let (x, y) = posicao_cartao(AREA, (1700.0, 1060.0), (360, 430), 12);
        assert_eq!(x, 1520);
        assert_eq!(y, 1032 - 430 - 12);
    }

    #[test]
    fn cartao_nao_sai_pela_direita() {
        let (x, _) = posicao_cartao(AREA, (1915.0, 1060.0), (360, 430), 12);
        assert_eq!(x, 1920 - 360 - 12);
    }

    #[test]
    fn barra_no_topo_poe_cartao_em_cima() {
        let (_, y) = posicao_cartao((0, 48, 1920, 1032), (1800.0, 20.0), (360, 430), 12);
        assert_eq!(y, 60);
    }

    #[test]
    fn barra_na_esquerda_nao_sai_pela_esquerda() {
        let (x, _) = posicao_cartao((60, 0, 1860, 1080), (30.0, 1000.0), (360, 430), 12);
        assert_eq!(x, 72);
    }

    #[test]
    fn segundo_monitor_usa_a_area_dele() {
        let (x, y) = posicao_cartao((-1920, 0, 1920, 1040), (-100.0, 1060.0), (540, 645), 18);
        assert_eq!(x, -1920 + 1920 - 540 - 18);
        assert_eq!(y, 1040 - 645 - 18);
    }

    #[test]
    fn blur_logo_ao_abrir_nao_fecha() {
        assert!(!fechar_no_blur(None));
        assert!(!fechar_no_blur(Some(Duration::from_millis(200))));
        assert!(fechar_no_blur(Some(GRACA_BLUR)));
        assert!(fechar_no_blur(Some(Duration::from_secs(5))));
    }

    #[test]
    fn sem_foco_so_fecha_o_mesmo_cartao_depois_do_prazo() {
        let depois = Some(PRAZO_SEM_FOCO);
        assert!(desistir_sem_foco(3, 3, false, depois));
        assert!(!desistir_sem_foco(3, 3, true, depois));
        assert!(!desistir_sem_foco(3, 4, false, depois));
        assert!(!desistir_sem_foco(3, 3, false, Some(Duration::from_millis(1500))));
        assert!(!desistir_sem_foco(3, 3, false, None));
    }

    #[test]
    fn ponto_pinta_o_canto_e_preserva_o_resto() {
        let (w, h) = (32u32, 32u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        pintar_ponto(&mut rgba, w, h, [10, 20, 30]);
        let px = |x: u32, y: u32| {
            let i = ((y * w + x) * 4) as usize;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        assert_eq!(px(0, 0), [0, 0, 0, 0]);
        let c = (w as f64 - 32.0 * 0.26 - 2.0) as u32;
        assert_eq!(px(c, c), [10, 20, 30, 255]);
    }
}
