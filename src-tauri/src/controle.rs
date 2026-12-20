use crate::classify;
use crate::commands::{self, AppState};
use crate::history::{self, HistoryEntry};
use crate::idle::DeadProcess;
use crate::metrics::SystemMetrics;
use crate::monitor::SIM_PREFIXO;
use crate::rules::Rules;
use crate::space;
use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAGS_AND_ATTRIBUTES, FlushFileBuffers, PIPE_ACCESS_DUPLEX, ReadFile,
    SECURITY_IDENTIFICATION, WriteFile,
};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId, PeekNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::core::{HSTRING, PWSTR};

pub const ORIGEM_CLAUDE: &str = " (pedido pela linha de comando)";
const LIMITE_PEDIDO: usize = 64 * 1024;
const BUFFER_PIPE: u32 = 64 * 1024;
const HISTORICO_PADRAO: usize = 20;
const HISTORICO_MAX: usize = 500;
const HISTORICO_HOJE: usize = 2000;
const FOLGA_MEMORIA_PCT: f64 = 10.0;
const GIB: f64 = (1u64 << 30) as f64;
const TENTATIVAS_OCUPADO: u32 = 40;
const TENTATIVAS_AUSENTE: u32 = 3;
const ESPERA_TENTATIVA: Duration = Duration::from_millis(50);
const ERRO_NAO_ACHADO: i32 = 2;
const ERRO_OCUPADO: i32 = 231;
const MAX_PEDIDOS: usize = 4;
const MAX_CONEXOES: usize = 8;
const LEITURA_MAX: Duration = Duration::from_secs(5);
const ESPERA_LEITURA: Duration = Duration::from_millis(10);
const PRAZO_CONSULTA: Duration = Duration::from_secs(30);
const PRAZO_MEDICAO: Duration = Duration::from_secs(120);
const PRAZO_ACAO: Duration = Duration::from_secs(600);

pub const USO: &str = "uso: cleaner.exe --cli <comando>\n\
comandos: status | parados | matar --todos | matar <pid>... | fechar <rótulo> [--forcar] | \
caches | limpar <caminho> | limpar --lixeira | historico [N]";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "comando", rename_all = "kebab-case")]
pub enum Pedido {
    Status,
    Parados,
    Matar { todos: bool, pids: Vec<u32> },
    Fechar { rotulo: String, forcar: bool },
    Caches,
    Limpar { caminho: Option<PathBuf> },
    Wt,
    WtRemover { caminhos: Vec<PathBuf> },
    Historico { n: usize },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resposta {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub dados: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub erro: Option<String>,
}

impl Resposta {
    fn de(r: Result<Value, String>) -> Resposta {
        match r {
            Ok(dados) => Resposta { ok: true, dados: Some(dados), erro: None },
            Err(erro) => Resposta { ok: false, dados: None, erro: Some(erro) },
        }
    }

    fn texto(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| r#"{"ok":false,"erro":"resposta inválida"}"#.into())
    }
}

fn sem_argumentos(comando: &str, resto: &[String], p: Pedido) -> Result<Pedido, String> {
    if resto.is_empty() { Ok(p) } else { Err(format!("{comando} não aceita argumentos")) }
}

pub fn interpretar(args: &[String]) -> Result<Pedido, String> {
    let Some((comando, resto)) = args.split_first() else { return Err(USO.into()) };
    match comando.as_str() {
        "status" => sem_argumentos("status", resto, Pedido::Status),
        "parados" => sem_argumentos("parados", resto, Pedido::Parados),
        "caches" => sem_argumentos("caches", resto, Pedido::Caches),
        "wt" => sem_argumentos("wt", resto, Pedido::Wt),
        "matar" => match resto {
            [] => Err("matar precisa de --todos ou de pelo menos um pid".into()),
            [t] if t == "--todos" => Ok(Pedido::Matar { todos: true, pids: Vec::new() }),
            _ if resto.iter().any(|a| a == "--todos") => Err("use --todos sozinho, sem pids".into()),
            _ => resto
                .iter()
                .map(|a| a.parse::<u32>().map_err(|_| format!("pid inválido: {a}")))
                .collect::<Result<Vec<u32>, String>>()
                .map(|pids| Pedido::Matar { todos: false, pids }),
        },
        "fechar" => {
            let forcar = resto.iter().any(|a| a == "--forcar");
            if let Some(f) = resto.iter().find(|a| a.starts_with("--") && *a != "--forcar") {
                return Err(format!("opção desconhecida: {f}"));
            }
            let rotulo = resto.iter().filter(|a| *a != "--forcar").cloned().collect::<Vec<_>>().join(" ");
            if rotulo.trim().is_empty() {
                return Err("fechar precisa do rótulo do app, ex.: fechar Chrome".into());
            }
            Ok(Pedido::Fechar { rotulo: rotulo.trim().to_string(), forcar })
        }
        "limpar" => match resto {
            [l] if l == "--lixeira" => Ok(Pedido::Limpar { caminho: None }),
            [c] if !c.starts_with("--") && !c.trim().is_empty() => Ok(Pedido::Limpar { caminho: Some(PathBuf::from(c)) }),
            _ => Err("limpar precisa de um caminho de cache ou de --lixeira".into()),
        },
        "wt-remover" => {
            if resto.is_empty() || resto.iter().any(|c| c.starts_with("--") || c.trim().is_empty()) {
                return Err("wt-remover precisa de pelo menos um caminho".into());
            }
            Ok(Pedido::WtRemover { caminhos: resto.iter().map(PathBuf::from).collect() })
        }
        "historico" => match resto {
            [] => Ok(Pedido::Historico { n: HISTORICO_PADRAO }),
            [n] => match n.parse::<usize>() {
                Ok(n) if (1..=HISTORICO_MAX).contains(&n) => Ok(Pedido::Historico { n }),
                _ => Err(format!("historico aceita um número de 1 a {HISTORICO_MAX}")),
            },
            _ => Err("historico aceita só um número".into()),
        },
        outro => Err(format!("comando desconhecido: {outro}\n{USO}")),
    }
}

pub fn resolver_pids(mortos: &[DeadProcess], pids: &[u32]) -> Vec<Result<(u32, String, DateTime<Utc>), String>> {
    pids.iter()
        .map(|pid| {
            mortos
                .iter()
                .find(|m| m.pid == *pid)
                .map(|m| (m.pid, m.name.clone(), m.created))
                .ok_or_else(|| format!("{pid}: não está na lista de parados"))
        })
        .collect()
}

pub fn nivel_texto(m: Option<&SystemMetrics>, r: &Rules) -> &'static str {
    let Some(m) = m else { return "sem-dados" };
    let pct = m.commit_pct();
    if pct >= r.commit_trigger_pct {
        "limite"
    } else if (m.c_free_bytes as f64 / GIB) < r.disk_trigger_gb {
        "disco-cheio"
    } else if pct >= r.commit_trigger_pct - FOLGA_MEMORIA_PCT {
        "apertada"
    } else {
        "ok"
    }
}

pub fn feito_hoje(itens: &[HistoryEntry], agora: DateTime<Local>) -> Value {
    let hoje = agora.date_naive();
    let doje: Vec<&HistoryEntry> = itens.iter().filter(|h| h.ts.with_timezone(&Local).date_naive() == hoje).collect();
    json!({
        "acoes": doje.len(),
        "liberado_bytes": doje.iter().map(|h| h.liberado_bytes).sum::<u64>(),
        "automaticas": doje.iter().filter(|h| h.automatico).count(),
    })
}

fn status(s: &AppState) -> Value {
    let (m, regras, resumo, presos, presos_bytes, parados, freados) = {
        let e = s.ler();
        (
            e.atual.clone(),
            e.regras.clone(),
            e.resumo.clone(),
            e.presos.len(),
            e.presos.iter().map(|p| p.private_bytes).sum::<u64>(),
            e.mortos.len(),
            e.freados,
        )
    };
    let memoria = m.as_ref().map(|m| {
        json!({
            "em_uso_bytes": m.commit_bytes,
            "limite_bytes": m.commit_limit_bytes,
            "pct": (m.commit_pct() * 10.0).round() / 10.0,
        })
    });
    let disco = m.as_ref().map(|m| {
        json!({
            "livre_bytes": m.c_free_bytes,
            "total_bytes": m.c_total_bytes,
            "pct_usado": if m.c_total_bytes > 0 { ((1.0 - m.c_free_bytes as f64 / m.c_total_bytes as f64) * 1000.0).round() / 10.0 } else { 0.0 },
        })
    });
    json!({
        "nivel": nivel_texto(m.as_ref(), &regras),
        "resumo": resumo,
        "simulacao": s.simulacao,
        "memoria": memoria,
        "disco_c": disco,
        "parados": parados,
        "presos": { "quantidade": presos, "bytes": presos_bytes },
        "compilacoes_seguradas": freados,
        "hoje": feito_hoje(&history::read(&s.data_dir, HISTORICO_HOJE), Local::now()),
        "limites": { "memoria_pct": regras.commit_trigger_pct, "disco_livre_gb": regras.disk_trigger_gb },
    })
}

fn parados(s: &AppState) -> Value {
    let mortos = s.ler().mortos.clone();
    Value::Array(
        mortos
            .iter()
            .map(|m| {
                json!({
                    "pid": m.pid,
                    "nome": m.name,
                    "rotulo": classify::rotulo(&m.kind, &m.name),
                    "agente": m.kind.agente(),
                    "motivo": m.reason,
                    "bytes": m.private_bytes,
                    "criado": m.created,
                })
            })
            .collect(),
    )
}

fn matar(s: &AppState, todos: bool, pids: &[u32]) -> Value {
    let mortos = s.ler().mortos.clone();
    let pedidos = if todos { mortos.iter().map(|m| m.pid).collect() } else { pids.to_vec() };
    let resolvidos = resolver_pids(&mortos, &pedidos);
    let validos: Vec<(u32, String, DateTime<Utc>)> = resolvidos.iter().filter_map(|r| r.as_ref().ok().cloned()).collect();
    let mut mensagens = commands::matar_pedidos(s, &validos).into_iter();
    Value::Array(
        pedidos
            .iter()
            .zip(resolvidos)
            .map(|(pid, r)| match r {
                Ok(_) => json!({ "pid": pid, "mensagem": mensagens.next().unwrap_or_default() }),
                Err(e) => json!({ "pid": pid, "mensagem": e }),
            })
            .collect(),
    )
}

fn em_fundo<T>(f: impl FnOnce() -> T) -> T {
    let _fundo = space::ModoFundo::entrar();
    f()
}

pub fn indisponivel(p: &Pedido) -> bool {
    !crate::copias::ANALISE_COPIAS && matches!(p, Pedido::Wt | Pedido::WtRemover { .. })
}

pub fn atender(s: &AppState, p: Pedido) -> Result<Value, String> {
    if indisponivel(&p) {
        return Err(crate::copias::INDISPONIVEL.into());
    }
    let json_de = |v: Result<Value, serde_json::Error>| v.map_err(|e| e.to_string());
    match p {
        Pedido::Status => Ok(status(s)),
        Pedido::Parados => Ok(parados(s)),
        Pedido::Matar { todos, pids } => Ok(matar(s, todos, &pids)),
        Pedido::Fechar { rotulo, forcar } => json_de(serde_json::to_value(commands::fechar_detalhado(s, &rotulo, forcar))),
        Pedido::Caches => json_de(serde_json::to_value(em_fundo(|| space::known_caches(&s.regras())))),
        Pedido::Limpar { caminho } => match em_fundo(|| commands::limpar_cache_pedido(s, &caminho.unwrap_or_default())) {
            Ok(r) => json_de(serde_json::to_value(r)),
            Err(e) if s.simulacao && e.starts_with(SIM_PREFIXO) => Ok(json!({ "mensagem": e })),
            Err(e) => Err(e),
        },
        Pedido::Wt => commands::listar_wt(s, PRAZO_ACAO.saturating_sub(PRAZO_CONSULTA)).and_then(|e| json_de(serde_json::to_value(e))),
        Pedido::WtRemover { caminhos } => json_de(serde_json::to_value(em_fundo(|| commands::remover_wt(s, &caminhos)))),
        Pedido::Historico { n } => json_de(serde_json::to_value(history::read(&s.data_dir, n.clamp(1, HISTORICO_MAX)))),
    }
}

pub fn responder(s: &AppState, linha: &str) -> String {
    let r = serde_json::from_str::<Pedido>(linha.trim())
        .map_err(|e| format!("pedido inválido: {e}"))
        .and_then(|p| atender(s, p));
    Resposta::de(r).texto()
}

pub fn nome_pipe(sid: &str) -> String {
    format!(r"\\.\pipe\cleaner-{sid}")
}

pub fn sddl(sid: &str) -> String {
    format!("D:P(A;;GA;;;{sid})")
}

fn sid_do_token(token: HANDLE) -> Result<String, String> {
    unsafe {
        let mut tamanho = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut tamanho);
        if tamanho == 0 {
            return Err("token sem usuário".into());
        }
        let mut buf = vec![0u64; (tamanho as usize).div_ceil(8)];
        GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr().cast()), tamanho, &mut tamanho).map_err(|e| e.to_string())?;
        let usuario = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut texto = PWSTR::null();
        ConvertSidToStringSidW(usuario.User.Sid, &mut texto).map_err(|e| e.to_string())?;
        let sid = texto.to_string().map_err(|e| e.to_string());
        let _ = LocalFree(Some(HLOCAL(texto.0.cast())));
        sid
    }
}

fn sid_do_processo(processo: HANDLE) -> Result<String, String> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(processo, TOKEN_QUERY, &mut token) }.map_err(|e| e.to_string())?;
    let token = Canal(token);
    sid_do_token(token.0)
}

pub fn sid_atual() -> Result<String, String> {
    sid_do_processo(unsafe { GetCurrentProcess() })
}

struct Canal(HANDLE);

unsafe impl Send for Canal {}

impl Drop for Canal {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

struct Vaga(Arc<AtomicUsize>);

impl Drop for Vaga {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn reservar(contador: &Arc<AtomicUsize>, limite: usize) -> Option<Vaga> {
    if contador.fetch_add(1, Ordering::SeqCst) >= limite {
        contador.fetch_sub(1, Ordering::SeqCst);
        return None;
    }
    Some(Vaga(contador.clone()))
}

fn cliente_autorizado(c: &Canal, sid: &str) -> bool {
    let mut pid = 0u32;
    if unsafe { GetNamedPipeClientProcessId(c.0, &mut pid) }.is_err() || pid == 0 {
        return false;
    }
    let Ok(processo) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else { return false };
    let processo = Canal(processo);
    sid_do_processo(processo.0).is_ok_and(|s| s == sid)
}

fn ler_linha(c: &Canal) -> Option<String> {
    let prazo = Instant::now() + LEITURA_MAX;
    let mut dados = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let mut disponivel = 0u32;
        if unsafe { PeekNamedPipe(c.0, None, 0, None, Some(&mut disponivel), None) }.is_err() {
            break;
        }
        if disponivel == 0 {
            if Instant::now() >= prazo {
                return None;
            }
            std::thread::sleep(ESPERA_LEITURA);
            continue;
        }
        let quero = (disponivel as usize).min(buf.len());
        let mut lidos = 0u32;
        let ok = unsafe { ReadFile(c.0, Some(&mut buf[..quero]), Some(&mut lidos), None) };
        if ok.is_err() || lidos == 0 {
            break;
        }
        dados.extend_from_slice(&buf[..lidos as usize]);
        if dados.contains(&b'\n') || dados.len() > LIMITE_PEDIDO {
            break;
        }
    }
    let fim = dados.iter().position(|b| *b == b'\n').unwrap_or(dados.len());
    if fim == 0 || dados.len() > LIMITE_PEDIDO {
        return None;
    }
    String::from_utf8(dados[..fim].to_vec()).ok()
}

fn escrever(c: &Canal, texto: &str) {
    let mut bytes = texto.as_bytes().to_vec();
    bytes.push(b'\n');
    let mut enviado = 0usize;
    while enviado < bytes.len() {
        let mut n = 0u32;
        if unsafe { WriteFile(c.0, Some(&bytes[enviado..]), Some(&mut n), None) }.is_err() || n == 0 {
            return;
        }
        enviado += n as usize;
    }
    unsafe {
        let _ = FlushFileBuffers(c.0);
    }
}

fn erro(texto: &str) -> String {
    Resposta::de(Err(texto.into())).texto()
}

fn atender_conexao(c: Canal, sid: &str, tratar: &(dyn Fn(&str) -> String + Send + Sync), trabalhando: &Arc<AtomicUsize>) {
    let resposta = if !cliente_autorizado(&c, sid) {
        erro("cliente não autorizado")
    } else {
        match ler_linha(&c) {
            None => erro("pedido vazio, lento ou grande demais"),
            Some(linha) => match reservar(trabalhando, MAX_PEDIDOS) {
                Some(_vaga) => tratar(&linha),
                None => erro("ocupado"),
            },
        }
    };
    escrever(&c, &resposta);
    unsafe {
        let _ = DisconnectNamedPipe(c.0);
    }
}

pub type Tratador = Arc<dyn Fn(&str) -> String + Send + Sync>;

struct Servidor {
    nome: HSTRING,
    sa: SECURITY_ATTRIBUTES,
}

impl Servidor {
    fn novo(nome: &str, sid: &str) -> Result<Servidor, String> {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(sddl(sid)), SDDL_REVISION_1, &mut sd, None)
                .map_err(|e| format!("descritor de segurança: {e}"))?;
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        Ok(Servidor { nome: HSTRING::from(nome), sa })
    }

    fn instancia(&self, primeira: bool) -> Result<Canal, String> {
        let modo_abertura = if primeira {
            FILE_FLAGS_AND_ATTRIBUTES(PIPE_ACCESS_DUPLEX.0 | FILE_FLAG_FIRST_PIPE_INSTANCE.0)
        } else {
            PIPE_ACCESS_DUPLEX
        };
        let h = unsafe {
            CreateNamedPipeW(
                &self.nome,
                modo_abertura,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                BUFFER_PIPE,
                BUFFER_PIPE,
                0,
                Some(&self.sa),
            )
        };
        if h.is_invalid() {
            return Err(windows::core::Error::from_thread().to_string());
        }
        Ok(Canal(h))
    }
}

impl Drop for Servidor {
    fn drop(&mut self) {
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.sa.lpSecurityDescriptor)));
        }
    }
}

fn despachar(c: Canal, sid: &str, tratar: &Tratador, conexoes: &Arc<AtomicUsize>, trabalhando: &Arc<AtomicUsize>) {
    let Some(vaga) = reservar(conexoes, MAX_CONEXOES) else {
        unsafe {
            let _ = DisconnectNamedPipe(c.0);
        }
        return;
    };
    let (sid, tratar, trabalhando) = (sid.to_string(), tratar.clone(), trabalhando.clone());
    let lancado = std::thread::Builder::new().name("cleaner-controle-pedido".into()).spawn(move || {
        let _vaga = vaga;
        atender_conexao(c, &sid, tratar.as_ref(), &trabalhando);
    });
    if let Err(e) = lancado {
        crate::diag!("não foi possível atender um comando: {e}");
    }
}

pub fn servir(nome: &str, sid: &str, tratar: Tratador) -> Result<(), String> {
    let servidor = Servidor::novo(nome, sid)?;
    let mut atual = servidor.instancia(true).map_err(|e| format!("não foi possível abrir o canal de comandos: {e}"))?;
    let conexoes = Arc::new(AtomicUsize::new(0));
    let trabalhando = Arc::new(AtomicUsize::new(0));
    loop {
        match unsafe { ConnectNamedPipe(atual.0, None) } {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => {}
            Err(_) => {
                unsafe {
                    let _ = DisconnectNamedPipe(atual.0);
                }
                continue;
            }
        }
        let conectado = atual;
        let proximo = servidor.instancia(false);
        despachar(conectado, sid, &tratar, &conexoes, &trabalhando);
        atual = proximo.map_err(|e| format!("canal de comandos parou: {e}"))?;
    }
}

pub fn iniciar(estado: AppState) {
    let lancado = std::thread::Builder::new().name("cleaner-controle".into()).spawn(move || {
        let sid = match sid_atual() {
            Ok(s) => s,
            Err(e) => {
                crate::diag!("canal de comandos desligado, sem usuário: {e}");
                return;
            }
        };
        let s = AppState { origem: ORIGEM_CLAUDE, ..estado };
        let tratar: Tratador = Arc::new(move |linha| responder(&s, linha));
        if let Err(e) = servir(&nome_pipe(&sid), &sid, tratar) {
            crate::diag!("{e}");
        }
    });
    if let Err(e) = lancado {
        crate::diag!("não foi possível iniciar o canal de comandos: {e}");
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ErroCliente {
    NaoRodando,
    Falha(String),
}

pub fn enviar(nome: &str, linha: &str) -> Result<String, ErroCliente> {
    let mut ocupado = 0;
    let mut ausente = 0;
    let arquivo = loop {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION.0)
            .open(nome)
        {
            Ok(f) => break f,
            Err(e) if e.raw_os_error() == Some(ERRO_OCUPADO) && ocupado < TENTATIVAS_OCUPADO => ocupado += 1,
            Err(e) if e.raw_os_error() == Some(ERRO_NAO_ACHADO) => {
                ausente += 1;
                if ausente >= TENTATIVAS_AUSENTE {
                    return Err(ErroCliente::NaoRodando);
                }
            }
            Err(e) => return Err(ErroCliente::Falha(format!("não foi possível falar com o Cleaner: {e}"))),
        }
        std::thread::sleep(ESPERA_TENTATIVA);
    };
    let mut escrita = &arquivo;
    escrita
        .write_all(format!("{}\n", linha.trim()).as_bytes())
        .map_err(|e| ErroCliente::Falha(format!("não foi possível enviar o pedido: {e}")))?;
    let mut resposta = String::new();
    BufReader::new(&arquivo)
        .read_line(&mut resposta)
        .map_err(|e| ErroCliente::Falha(format!("não foi possível ler a resposta: {e}")))?;
    if resposta.trim().is_empty() {
        return Err(ErroCliente::Falha("o Cleaner não respondeu".into()));
    }
    Ok(resposta.trim().to_string())
}

fn preparar_console() {
    let tem_saida = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }.is_ok_and(|h| !h.is_invalid() && !h.0.is_null());
    if tem_saida {
        return;
    }
    if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_err() {
        return;
    }
    let ainda_sem = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }.map_or(true, |h| h.is_invalid() || h.0.is_null());
    if !ainda_sem {
        return;
    }
    if let Ok(con) = std::fs::OpenOptions::new().read(true).write(true).open("CONOUT$") {
        use std::os::windows::io::IntoRawHandle;
        let h = HANDLE(con.into_raw_handle());
        unsafe {
            let _ = SetStdHandle(STD_OUTPUT_HANDLE, h);
            let _ = SetStdHandle(STD_ERROR_HANDLE, h);
        }
    }
}

fn imprimir(texto: &str) {
    let mut saida = std::io::stdout().lock();
    let _ = writeln!(saida, "{texto}");
    let _ = saida.flush();
}

pub fn codigo_saida(resposta: &str) -> i32 {
    match serde_json::from_str::<Resposta>(resposta) {
        Ok(r) if r.ok => 0,
        _ => 1,
    }
}

pub fn main_cli(args: &[String]) -> i32 {
    preparar_console();
    let pedido = match interpretar(args) {
        Ok(p) => p,
        Err(e) => {
            imprimir(&Resposta::de(Err(e)).texto());
            return 1;
        }
    };
    if indisponivel(&pedido) {
        imprimir(&erro(crate::copias::INDISPONIVEL));
        return 2;
    }
    let sid = match sid_atual() {
        Ok(s) => s,
        Err(e) => {
            imprimir(&Resposta::de(Err(format!("não foi possível ler o usuário: {e}"))).texto());
            return 1;
        }
    };
    let linha = match serde_json::to_string(&pedido) {
        Ok(l) => l,
        Err(e) => {
            imprimir(&Resposta::de(Err(e.to_string())).texto());
            return 1;
        }
    };
    let nome = nome_pipe(&sid);
    let (tx, rx) = std::sync::mpsc::channel();
    let lancado = std::thread::Builder::new().name("cleaner-cli".into()).spawn(move || {
        let _ = tx.send(enviar(&nome, &linha));
    });
    if let Err(e) = lancado {
        imprimir(&erro(&format!("não foi possível iniciar o pedido: {e}")));
        return 1;
    }
    match rx.recv_timeout(prazo(&pedido)) {
        Ok(Ok(resposta)) => {
            imprimir(&resposta);
            codigo_saida(&resposta)
        }
        Ok(Err(ErroCliente::NaoRodando)) => {
            imprimir(&erro("o Cleaner não está rodando"));
            2
        }
        Ok(Err(ErroCliente::Falha(e))) => {
            imprimir(&erro(&e));
            1
        }
        Err(_) => {
            imprimir(&erro("tempo esgotado"));
            1
        }
    }
}

pub fn prazo(p: &Pedido) -> Duration {
    match p {
        Pedido::Status | Pedido::Parados | Pedido::Historico { .. } => PRAZO_CONSULTA,
        Pedido::Caches => PRAZO_MEDICAO,
        _ => PRAZO_ACAO,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::Kind;
    use crate::monitor::Estado;
    use chrono::TimeZone;
    use std::sync::RwLock;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    fn morto(pid: u32) -> DeadProcess {
        DeadProcess {
            pid,
            created: Utc.with_ymd_and_hms(2026, 12, 18, 10, 0, 0).unwrap(),
            name: "java.exe".into(),
            kind: Kind::GradleDaemon,
            reason: "parado há 12 min".into(),
            private_bytes: 1 << 30,
        }
    }

    #[test]
    fn interpreta_comandos_validos() {
        assert_eq!(interpretar(&args(&["status"])), Ok(Pedido::Status));
        assert_eq!(interpretar(&args(&["matar", "--todos"])), Ok(Pedido::Matar { todos: true, pids: vec![] }));
        assert_eq!(interpretar(&args(&["matar", "12", "34"])), Ok(Pedido::Matar { todos: false, pids: vec![12, 34] }));
        assert_eq!(
            interpretar(&args(&["fechar", "Visual", "Studio", "--forcar"])),
            Ok(Pedido::Fechar { rotulo: "Visual Studio".into(), forcar: true })
        );
        assert_eq!(interpretar(&args(&["limpar", "--lixeira"])), Ok(Pedido::Limpar { caminho: None }));
        assert_eq!(interpretar(&args(&["limpar", "C:\\x"])), Ok(Pedido::Limpar { caminho: Some("C:\\x".into()) }));
        assert_eq!(interpretar(&args(&["historico"])), Ok(Pedido::Historico { n: HISTORICO_PADRAO }));
        assert_eq!(interpretar(&args(&["historico", "5"])), Ok(Pedido::Historico { n: 5 }));
        assert_eq!(
            interpretar(&args(&["wt-remover", "C:\\wt\\a", "C:\\wt\\b"])),
            Ok(Pedido::WtRemover { caminhos: vec!["C:\\wt\\a".into(), "C:\\wt\\b".into()] })
        );
    }

    #[test]
    fn recusa_comando_desconhecido_e_argumentos_ruins() {
        assert!(interpretar(&[]).is_err());
        assert!(interpretar(&args(&["tarefa", "dism"])).unwrap_err().contains("comando desconhecido"));
        assert!(interpretar(&args(&["status", "x"])).is_err());
        assert!(interpretar(&args(&["matar"])).is_err());
        assert!(interpretar(&args(&["matar", "12", "--todos"])).is_err());
        assert!(interpretar(&args(&["matar", "abc"])).unwrap_err().contains("pid inválido"));
        assert!(interpretar(&args(&["fechar", "--forcar"])).is_err());
        assert!(interpretar(&args(&["fechar", "Chrome", "--agora"])).is_err());
        assert!(interpretar(&args(&["limpar"])).is_err());
        assert!(interpretar(&args(&["limpar", "a", "b"])).is_err());
        assert!(interpretar(&args(&["wt-remover"])).is_err());
        assert!(interpretar(&args(&["historico", "0"])).is_err());
        assert!(interpretar(&args(&["historico", "9999"])).is_err());
    }

    #[test]
    fn pedido_vai_e_volta_em_json() {
        for p in [
            Pedido::Status,
            Pedido::Matar { todos: false, pids: vec![1] },
            Pedido::Limpar { caminho: None },
            Pedido::WtRemover { caminhos: vec!["C:\\wt\\a".into()] },
        ] {
            let t = serde_json::to_string(&p).unwrap();
            assert_eq!(serde_json::from_str::<Pedido>(&t).unwrap(), p);
        }
        assert_eq!(serde_json::to_string(&Pedido::Status).unwrap(), r#"{"comando":"status"}"#);
    }

    #[test]
    fn pid_fora_da_lista_de_parados_e_recusado() {
        let r = resolver_pids(&[morto(10), morto(20)], &[20, 30]);
        assert_eq!(r[0].as_ref().unwrap().0, 20);
        assert_eq!(r[1], Err("30: não está na lista de parados".into()));
    }

    #[test]
    fn nome_e_acl_do_canal() {
        assert_eq!(nome_pipe("S-1-5-21-1"), r"\\.\pipe\cleaner-S-1-5-21-1");
        assert_eq!(sddl("S-1-5-21-1"), "D:P(A;;GA;;;S-1-5-21-1)");
        assert!(sid_atual().unwrap().starts_with("S-1-"));
    }

    #[test]
    fn hoje_conta_so_o_dia_local() {
        let agora = Local.with_ymd_and_hms(2026, 12, 18, 22, 0, 0).unwrap();
        let e = |ts: DateTime<Local>, b: u64, auto: bool| HistoryEntry {
            ts: ts.with_timezone(&Utc),
            acao: "x".into(),
            alvo: "y".into(),
            liberado_bytes: b,
            automatico: auto,
        };
        let itens = [
            e(Local.with_ymd_and_hms(2026, 12, 18, 0, 5, 0).unwrap(), 10, true),
            e(agora, 5, false),
            e(Local.with_ymd_and_hms(2026, 12, 17, 23, 59, 0).unwrap(), 99, true),
        ];
        assert_eq!(feito_hoje(&itens, agora), json!({ "acoes": 2, "liberado_bytes": 15, "automaticas": 1 }));
    }

    #[test]
    fn codigo_de_saida_segue_ok() {
        assert_eq!(codigo_saida(r#"{"ok":true,"dados":1}"#), 0);
        assert_eq!(codigo_saida(r#"{"ok":false,"erro":"x"}"#), 1);
        assert_eq!(codigo_saida("lixo"), 1);
    }

    #[test]
    fn prazos_por_tipo_de_pedido() {
        assert_eq!(prazo(&Pedido::Status), PRAZO_CONSULTA);
        assert_eq!(prazo(&Pedido::Historico { n: 5 }), PRAZO_CONSULTA);
        assert_eq!(prazo(&Pedido::Caches), PRAZO_MEDICAO);
        assert_eq!(prazo(&Pedido::Matar { todos: true, pids: vec![] }), PRAZO_ACAO);
        assert_eq!(prazo(&Pedido::WtRemover { caminhos: vec![] }), PRAZO_ACAO);
    }

    #[test]
    fn vagas_respeitam_o_limite_e_voltam_ao_soltar() {
        let c = Arc::new(AtomicUsize::new(0));
        let a = reservar(&c, 2);
        let b = reservar(&c, 2);
        assert!(a.is_some() && b.is_some());
        assert!(reservar(&c, 2).is_none());
        drop(a);
        assert!(reservar(&c, 2).is_some());
        drop(b);
        assert_eq!(c.load(Ordering::SeqCst), 0);
    }

    fn estado_teste(dir: &std::path::Path) -> AppState {
        let s = AppState::new(Arc::new(RwLock::new(Estado::novo(Rules::default()))), dir.to_path_buf(), true);
        AppState { origem: ORIGEM_CLAUDE, ..s }
    }

    #[test]
    fn responder_recusa_json_ruim_e_pid_desconhecido() {
        let dir = tempfile::tempdir().unwrap();
        let s = estado_teste(dir.path());
        let r: Resposta = serde_json::from_str(&responder(&s, "{\"comando\":\"tarefa\"}")).unwrap();
        assert!(!r.ok);
        let r: Resposta = serde_json::from_str(&responder(&s, r#"{"comando":"matar","todos":false,"pids":[4242]}"#)).unwrap();
        assert!(r.ok);
        assert_eq!(r.dados.unwrap()[0]["mensagem"], "4242: não está na lista de parados");
        assert!(history::read(dir.path(), 10).is_empty());
    }

    #[test]
    fn simulacao_marca_o_pedido_do_claude_no_historico() {
        let dir = tempfile::tempdir().unwrap();
        let s = estado_teste(dir.path());
        s.estado.write().unwrap().mortos = vec![morto(77)];
        let r: Resposta = serde_json::from_str(&responder(&s, r#"{"comando":"matar","todos":true,"pids":[]}"#)).unwrap();
        assert!(r.ok);
        let h = history::read(dir.path(), 10);
        assert_eq!(h.len(), 1);
        assert!(h[0].acao.ends_with(ORIGEM_CLAUDE));
        assert!(!h[0].automatico);
    }

    #[test]
    fn limpar_em_simulacao_responde_ok_com_a_mensagem() {
        let dir = tempfile::tempdir().unwrap();
        let s = estado_teste(dir.path());
        let r: Resposta = serde_json::from_str(&responder(&s, r#"{"comando":"limpar","caminho":null}"#)).unwrap();
        assert!(r.ok, "{r:?}");
        assert!(r.dados.unwrap()["mensagem"].as_str().unwrap().starts_with(SIM_PREFIXO));
        let r: Resposta = serde_json::from_str(&responder(&s, r#"{"comando":"limpar","caminho":"C:\\Windows"}"#)).unwrap();
        assert!(!r.ok);
    }

    #[test]
    fn canal_responde_status_e_recusa_segundo_servidor() {
        let dir = tempfile::tempdir().unwrap();
        let s = estado_teste(dir.path());
        let sid = sid_atual().unwrap();
        let unico = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let nome = format!(r"\\.\pipe\cleaner-teste-{}-{unico}", std::process::id());
        let tratar: Tratador = Arc::new(move |linha| responder(&s, linha));
        let (n, sd) = (nome.clone(), sid.clone());
        let t = tratar.clone();
        std::thread::spawn(move || servir(&n, &sd, t));
        let resposta = (0..100)
            .find_map(|_| match enviar(&nome, r#"{"comando":"status"}"#) {
                Ok(r) => Some(r),
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(20));
                    None
                }
            })
            .expect("o canal de teste não respondeu");
        let r: Resposta = serde_json::from_str(&resposta).unwrap();
        assert!(r.ok);
        let dados = r.dados.unwrap();
        assert_eq!(dados["nivel"], "sem-dados");
        assert_eq!(dados["simulacao"], true);
        assert!(servir(&nome, &sid, tratar).is_err());
        let calado = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION.0)
            .open(&nome)
            .unwrap();
        let mut linha = String::new();
        BufReader::new(&calado).read_line(&mut linha).unwrap();
        let r: Resposta = serde_json::from_str(linha.trim()).unwrap();
        assert!(!r.ok);
        let segundo = enviar(&nome, r#"{"comando":"historico","n":1}"#).unwrap();
        assert!(serde_json::from_str::<Resposta>(&segundo).unwrap().ok);
        let ausente = format!(r"\\.\pipe\cleaner-teste-ausente-{unico}");
        assert_eq!(enviar(&ausente, "{}"), Err(ErroCliente::NaoRodando));
    }
}
