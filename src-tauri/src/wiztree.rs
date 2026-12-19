use crate::copias::{self, Copia};
use crate::paths;
use crate::seguranca::{self, DONOS_ADMIN, DONOS_SISTEMA};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};
use windows::Win32::UI::Shell::FOLDERID_ProgramFiles;

pub const TAREFA: &str = r"\Cleaner\WizTree";
pub const SITE: &str = "https://diskanalyzer.com";
pub const PROFUNDIDADE: u32 = 8;
pub const PROFUNDIDADE_TOPO: usize = 2;
pub const TOP: usize = 30;
pub const LINHA_MAX: usize = 64 * 1024;
const ARQUIVO_CSV: &str = "c.csv";
const ARQUIVO_XML: &str = "tarefa-wiztree.xml";
const ESPERA: Duration = Duration::from_secs(150);
const PASSO: Duration = Duration::from_millis(500);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const REPARSE: u32 = 0x400;
const FILE_SHARE_READ: u32 = 1;
const SDDL_BASE: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";
const SISTEMA: [&str; 3] = ["S-1-5-18", "SYSTEM", "NT AUTHORITY\\SYSTEM"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Situacao {
    Ausente,
    Desativado,
    Pronto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SituacaoWiz {
    pub situacao: Situacao,
    pub motivo: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Resultado {
    pub quando: Option<DateTime<Utc>>,
    pub top: Vec<(PathBuf, u64)>,
    pub repos: Vec<PathBuf>,
    pub tamanhos: HashMap<String, u64>,
    pub copias: Vec<Copia>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WizEstado {
    pub rodando: bool,
    pub segundos: u64,
    pub erro: Option<String>,
    pub medido_em: Option<DateTime<Utc>>,
    pub top: Vec<(PathBuf, u64)>,
}

#[derive(Default)]
struct Interno {
    rodando: bool,
    inicio: Option<Instant>,
    erro: Option<String>,
    resultado: Option<Arc<Resultado>>,
    lido_do_disco: bool,
}

#[derive(Default)]
pub struct WizTree {
    interno: Mutex<Interno>,
}

struct FimDaLeitura(Arc<WizTree>);

impl Drop for FimDaLeitura {
    fn drop(&mut self) {
        self.0.i().rodando = false;
    }
}

pub fn exe() -> Option<PathBuf> {
    let p = paths::pasta_conhecida(&FOLDERID_ProgramFiles)?.join("WizTree").join("WizTree64.exe");
    std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_file() && m.file_attributes() & REPARSE == 0).then_some(p)
}

pub fn pasta_base() -> Option<PathBuf> {
    Some(paths::pasta_conhecida(&FOLDERID_ProgramFiles)?.join("Cleaner"))
}

pub fn pasta_dados() -> Option<PathBuf> {
    Some(pasta_base()?.join("wiztree"))
}

pub fn csv() -> Option<PathBuf> {
    Some(pasta_dados()?.join(ARQUIVO_CSV))
}

fn schtasks(args: &[&str]) -> Result<String, String> {
    let saida = Command::new(paths::sistema32("schtasks.exe"))
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("não foi possível chamar o agendador de tarefas: {e}"))?;
    if saida.status.success() {
        Ok(crate::admin::decodificar_saida(&saida.stdout))
    } else {
        Err(crate::admin::decodificar_saida(&saida.stderr))
    }
}

pub fn argumentos(disco: &Path, csv: &Path) -> String {
    format!(
        r#"{} /export="{}" /admin=1 /exportfolders=1 /exportfiles=0 /exportmaxdepth={PROFUNDIDADE}"#,
        disco.display(),
        csv.display()
    )
}

fn xml_escapar(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

fn xml_desescapar(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

pub fn sid_valido(sid: &str) -> bool {
    sid.starts_with("S-1-") && sid.len() < 200 && sid[4..].bytes().all(|c| c.is_ascii_digit() || c == b'-')
}

pub fn sddl_pasta(sid: &str) -> String {
    format!("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;{sid})")
}

pub fn sddl_tarefa(sid: &str) -> String {
    format!("D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;GRGX;;;{sid})")
}

pub fn xml_tarefa(sid: &str, exe: &Path, disco: &Path, csv: &Path) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.3" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Cleaner: mede o disco do sistema com o WizTree</Description>
    <SecurityDescriptor>{sd}</SecurityDescriptor>
  </RegistrationInfo>
  <Triggers />
  <Principals>
    <Principal id="Sistema">
      <UserId>S-1-5-18</UserId>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <ExecutionTimeLimit>PT10M</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Sistema">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>{args}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        sd = xml_escapar(&sddl_tarefa(sid)),
        exe = xml_escapar(&exe.display().to_string()),
        args = xml_escapar(&argumentos(disco, csv)),
    )
}

fn valores(xml: &str, tag: &str) -> Vec<String> {
    let abre = format!("<{tag}>");
    let fecha = format!("</{tag}>");
    let mut out = Vec::new();
    let mut resto = xml;
    while let Some(i) = resto.find(&abre) {
        let depois = &resto[i + abre.len()..];
        let Some(j) = depois.find(&fecha) else { break };
        out.push(xml_desescapar(depois[..j].trim()));
        resto = &depois[j + fecha.len()..];
    }
    out
}

fn ocorrencias(xml: &str, tag: &str) -> usize {
    xml.matches(&format!("<{tag}>")).count() + xml.matches(&format!("<{tag} ")).count() + xml.matches(&format!("<{tag}/")).count()
}

pub fn conferir_xml(xml: &str, exe: &Path, args: &str) -> Result<(), String> {
    for proibida in ["ComHandler", "SendEmail", "ShowMessage", "WorkingDirectory", "GroupId"] {
        if ocorrencias(xml, proibida) > 0 {
            return Err(format!("a tarefa tem {proibida}"));
        }
    }
    if ocorrencias(xml, "Exec") != 1 {
        return Err("a tarefa não tem exatamente uma ação".into());
    }
    if ocorrencias(xml, "Principal") != 1 {
        return Err("a tarefa não tem exatamente um usuário".into());
    }
    let comando = valores(xml, "Command");
    if comando.len() != 1 || !comando[0].trim_matches('"').eq_ignore_ascii_case(&exe.display().to_string()) {
        return Err("o programa da tarefa mudou".into());
    }
    if valores(xml, "Arguments") != [args.to_string()] {
        return Err("os argumentos da tarefa mudaram".into());
    }
    let usuario = valores(xml, "UserId");
    if usuario.len() != 1 || !SISTEMA.iter().any(|s| usuario[0].eq_ignore_ascii_case(s)) {
        return Err("a tarefa não roda como sistema".into());
    }
    let logon = valores(xml, "LogonType");
    if !(logon.is_empty() || logon == ["ServiceAccount"]) {
        return Err("o tipo de logon da tarefa mudou".into());
    }
    if valores(xml, "RunLevel") != ["HighestAvailable"] {
        return Err("o nível da tarefa mudou".into());
    }
    Ok(())
}

pub fn conferir_wiztree(exe: &Path) -> Result<(), String> {
    let pasta = exe.parent().ok_or("pasta do WizTree inválida")?;
    let _pasta = seguranca::pasta_confiavel(pasta, &DONOS_ADMIN)?;
    let mut viu_exe = false;
    for e in std::fs::read_dir(pasta).map_err(|e| e.to_string())?.flatten() {
        let nome = e.file_name().to_string_lossy().to_lowercase();
        if ![".exe", ".dll", ".ini"].iter().any(|x| nome.ends_with(x)) {
            continue;
        }
        let sddl = seguranca::sddl_do_caminho(&e.path())?;
        if !seguranca::dono_entre(&sddl, &DONOS_ADMIN) || !seguranca::so_admin_escreve(&sddl) {
            return Err(format!("{} pode ser alterado sem administrador, recusado", e.path().display()));
        }
        viu_exe |= e.path().file_name() == exe.file_name();
    }
    if !viu_exe {
        return Err("o WizTree não foi encontrado".into());
    }
    Ok(())
}

fn conferir(exe: &Path, xml: &str) -> Result<(), String> {
    conferir_wiztree(exe)?;
    let csv = csv().ok_or("pasta de Arquivos de Programas não encontrada")?;
    conferir_xml(xml, exe, &argumentos(&paths::disco_do_sistema(), &csv))
}

pub fn situacao() -> SituacaoWiz {
    let Some(exe) = exe() else {
        return SituacaoWiz { situacao: Situacao::Ausente, motivo: None };
    };
    let Ok(xml) = schtasks(&["/query", "/xml", "/tn", TAREFA]) else {
        return SituacaoWiz { situacao: Situacao::Desativado, motivo: None };
    };
    match conferir(&exe, &xml) {
        Ok(()) => SituacaoWiz { situacao: Situacao::Pronto, motivo: None },
        Err(m) => SituacaoWiz { situacao: Situacao::Desativado, motivo: Some(m) },
    }
}

fn esvaziar(p: &Path) -> Result<(), String> {
    for e in std::fs::read_dir(p).map_err(|e| e.to_string())?.flatten() {
        let caminho = e.path();
        let m = std::fs::symlink_metadata(&caminho).map_err(|e| e.to_string())?;
        let r = if m.is_dir() && m.file_attributes() & REPARSE == 0 {
            std::fs::remove_dir_all(&caminho)
        } else if m.is_dir() {
            std::fs::remove_dir(&caminho)
        } else {
            std::fs::remove_file(&caminho)
        };
        r.map_err(|e| format!("não foi possível limpar {}: {e}", caminho.display()))?;
    }
    Ok(())
}

fn utf16_com_bom(s: &str) -> Vec<u8> {
    let mut v = vec![0xFF, 0xFE];
    for u in s.encode_utf16() {
        v.extend_from_slice(&u.to_le_bytes());
    }
    v
}

pub fn preparar_pasta(p: &Path, sddl: &str, donos: &[&str]) -> Result<File, String> {
    if !seguranca::criar_pasta(p, sddl)? {
        let mut acesso = seguranca::READ_CONTROL | seguranca::LER_ATRIBUTOS | seguranca::WRITE_DAC;
        if sddl.starts_with("O:") {
            acesso |= seguranca::WRITE_OWNER;
        }
        match seguranca::pasta_confiavel_com(p, donos, acesso) {
            Ok(f) => seguranca::aplicar(&f, sddl)?,
            Err(motivo) => {
                let afastada = seguranca::mover_de_lado(p)?;
                crate::diag!("{motivo}; movida para {}", afastada.display());
                if !seguranca::criar_pasta(p, sddl)? {
                    return Err(format!("não foi possível recriar {}", p.display()));
                }
            }
        }
    }
    seguranca::pasta_confiavel(p, donos)
}

pub fn ativar(sid: &str) -> Result<String, String> {
    if !sid_valido(sid) {
        return Err("usuário inválido".into());
    }
    let exe = exe().ok_or("o WizTree não está instalado em Arquivos de Programas")?;
    conferir_wiztree(&exe)?;
    let base = pasta_base().ok_or("pasta de Arquivos de Programas não encontrada")?;
    let dados = pasta_dados().ok_or("pasta de Arquivos de Programas não encontrada")?;
    seguranca::criar_pasta(&base, SDDL_BASE)?;
    let _base = seguranca::pasta_confiavel(&base, &DONOS_ADMIN)?;
    let _dados = preparar_pasta(&dados, &sddl_pasta(sid), &DONOS_ADMIN)?;
    esvaziar(&dados)?;
    let xml = dados.join(ARQUIVO_XML);
    let texto = xml_tarefa(sid, &exe, &paths::disco_do_sistema(), &dados.join(ARQUIVO_CSV));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(seguranca::OPEN_REPARSE_POINT)
        .open(&xml)
        .and_then(|mut f| std::io::Write::write_all(&mut f, &utf16_com_bom(&texto)))
        .map_err(|e| format!("não foi possível gravar a tarefa: {e}"))?;
    let xml_texto = xml.to_string_lossy().into_owned();
    let r = schtasks(&["/create", "/tn", TAREFA, "/xml", &xml_texto, "/f"]);
    let _ = std::fs::remove_file(&xml);
    r.map_err(|e| format!("não foi possível criar a tarefa: {e}"))?;
    Ok("Leitura rápida do disco ativada.".into())
}

pub fn abrir(caminho: &Path) -> Result<(), String> {
    let exe = exe().ok_or("o WizTree não está instalado")?;
    let m = std::fs::symlink_metadata(caminho).map_err(|_| "pasta não encontrada".to_string())?;
    if !m.is_dir() || m.file_attributes() & REPARSE != 0 {
        return Err("só dá pra abrir pastas".into());
    }
    Command::new(exe)
        .arg(caminho)
        .arg("/admin=0")
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("não foi possível abrir o WizTree: {e}"))
}

pub fn chave(p: &str) -> String {
    p.trim_end_matches('\\').to_lowercase()
}

pub fn ler_linha(linha: &str) -> Option<(String, u64)> {
    let resto = linha.strip_prefix('"')?;
    let mut nome = String::new();
    let mut chars = resto.char_indices();
    let fim = loop {
        let (i, c) = chars.next()?;
        if c == '"' {
            if resto[i + 1..].starts_with('"') {
                nome.push('"');
                chars.next();
                continue;
            }
            break i + 1;
        }
        nome.push(c);
    };
    let depois = resto[fim..].strip_prefix(',')?;
    let tamanho = depois.split(',').next()?.trim().parse::<u64>().ok()?;
    if nome.len() < 3 {
        return None;
    }
    Some((nome, tamanho))
}

pub fn profundidade(caminho: &str) -> usize {
    caminho.trim_end_matches('\\').split('\\').filter(|s| !s.is_empty()).count().saturating_sub(1)
}

fn manter_top(v: &mut Vec<(String, u64)>, n: usize) {
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v.truncate(n);
}

#[derive(Debug, Default)]
pub struct Leitura {
    pub top: Vec<(String, u64)>,
    pub repos: Vec<(String, u64)>,
}

pub fn linhas<R: BufRead>(mut r: R, mut f: impl FnMut(&str)) -> std::io::Result<()> {
    let mut buf = Vec::new();
    let mut primeira = true;
    loop {
        buf.clear();
        let mut longa = false;
        let mut terminou = false;
        let mut leu = false;
        loop {
            let disponivel = r.fill_buf()?;
            if disponivel.is_empty() {
                break;
            }
            leu = true;
            let (n, achou) = match disponivel.iter().position(|&b| b == b'\n') {
                Some(i) => (i + 1, true),
                None => (disponivel.len(), false),
            };
            if !longa {
                if buf.len() + n > LINHA_MAX {
                    longa = true;
                    buf.clear();
                } else {
                    buf.extend_from_slice(&disponivel[..n]);
                }
            }
            r.consume(n);
            if achou {
                terminou = true;
                break;
            }
        }
        if !leu {
            return Ok(());
        }
        if !terminou {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "o CSV terminou no meio de uma linha"));
        }
        if longa {
            primeira = false;
            continue;
        }
        let texto = String::from_utf8_lossy(&buf);
        let mut l = texto.trim_end_matches(['\r', '\n']);
        if primeira {
            l = l.trim_start_matches('\u{feff}');
            primeira = false;
        }
        f(l);
    }
}

pub fn ler_csv<R: BufRead>(r: R, n: usize) -> std::io::Result<Leitura> {
    let mut out = Leitura::default();
    let mut pilha: Vec<(String, u64)> = Vec::new();
    linhas(r, |l| {
        let Some((nome, bytes)) = ler_linha(l) else { return };
        let d = profundidade(&nome);
        pilha.truncate(d);
        let ultimo = nome.trim_end_matches('\\');
        if let Some((pai, fim)) = ultimo.rsplit_once('\\') {
            if fim.eq_ignore_ascii_case(".git") && !pai.is_empty() && !copias::fora_do_alcance(Path::new(pai)) {
                let tam = pilha.last().filter(|(p, _)| p.eq_ignore_ascii_case(pai)).map(|(_, b)| *b).unwrap_or(0);
                out.repos.push((pai.to_string(), tam));
            }
        }
        if d == PROFUNDIDADE_TOPO {
            out.top.push((ultimo.to_string(), bytes));
            if out.top.len() > n * 4 {
                manter_top(&mut out.top, n);
            }
        }
        if pilha.len() == d {
            pilha.push((ultimo.to_string(), bytes));
        }
    })?;
    manter_top(&mut out.top, n);
    Ok(out)
}

pub fn tamanhos_de<R: BufRead>(r: R, queridos: &HashSet<String>) -> std::io::Result<HashMap<String, u64>> {
    let mut out = HashMap::new();
    if queridos.is_empty() {
        return Ok(out);
    }
    linhas(r, |l| {
        if let Some((nome, bytes)) = ler_linha(l) {
            let k = chave(&nome);
            if queridos.contains(&k) {
                out.insert(k, bytes);
            }
        }
    })?;
    Ok(out)
}

pub fn csv_confiavel(sddl_pasta: &str, sddl_arquivo: &str) -> bool {
    seguranca::dono_entre(sddl_pasta, &DONOS_SISTEMA)
        && seguranca::so_admin_escreve(sddl_pasta)
        && seguranca::dono_entre(sddl_arquivo, &DONOS_SISTEMA)
        && seguranca::so_admin_escreve(sddl_arquivo)
}

pub struct CsvAberto {
    _pasta: File,
    pub leitor: BufReader<File>,
}

pub fn abrir_csv(p: &Path) -> std::io::Result<CsvAberto> {
    let recusa = |m: String| std::io::Error::new(std::io::ErrorKind::PermissionDenied, m);
    let pasta = p.parent().ok_or_else(|| recusa("caminho sem pasta".into()))?;
    let d = seguranca::abrir(pasta, seguranca::READ_CONTROL | seguranca::LER_ATRIBUTOS)?;
    if seguranca::eh_atalho(&d) || !d.metadata()?.is_dir() {
        return Err(recusa("a pasta do resultado é suspeita".into()));
    }
    let f = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(seguranca::OPEN_REPARSE_POINT)
        .open(p)?;
    if seguranca::eh_atalho(&f) {
        return Err(recusa("arquivo suspeito".into()));
    }
    let sp = seguranca::sddl_de(&d).map_err(recusa)?;
    let sa = seguranca::sddl_de(&f).map_err(recusa)?;
    if !csv_confiavel(&sp, &sa) {
        return Err(recusa("o resultado do WizTree pode ter sido alterado sem administrador".into()));
    }
    Ok(CsvAberto { _pasta: d, leitor: BufReader::with_capacity(1 << 16, f) })
}

pub fn copias_de(repos: &[PathBuf]) -> Vec<Copia> {
    if copias::ANALISE_COPIAS { copias::de_repos(repos) } else { Vec::new() }
}

pub fn processar(p: &Path, quando: DateTime<Utc>) -> std::io::Result<Resultado> {
    let leitura = ler_csv(abrir_csv(p)?.leitor, TOP)?;
    let mut tamanhos: HashMap<String, u64> = leitura.repos.iter().map(|(r, b)| (chave(r), *b)).collect();
    let repos: Vec<PathBuf> = leitura.repos.iter().map(|(r, _)| PathBuf::from(r)).collect();
    let copias = copias_de(&repos);
    let faltam: HashSet<String> =
        copias.iter().map(|c| chave(&c.caminho.to_string_lossy())).filter(|k| !tamanhos.contains_key(k)).collect();
    tamanhos.extend(tamanhos_de(abrir_csv(p)?.leitor, &faltam)?);
    Ok(Resultado {
        quando: Some(quando),
        top: leitura.top.into_iter().map(|(c, b)| (PathBuf::from(c), b)).collect(),
        repos,
        tamanhos,
        copias,
    })
}

fn modificado(p: &Path) -> Option<SystemTime> {
    std::fs::symlink_metadata(p).ok().and_then(|m| m.modified().ok())
}

pub fn csv_pronto(modificado_em: Option<SystemTime>, inicio: SystemTime, livre: bool) -> bool {
    livre && modificado_em.is_some_and(|m| m + Duration::from_secs(1) >= inicio)
}

impl WizTree {
    fn i(&self) -> MutexGuard<'_, Interno> {
        self.interno.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn resultado(&self) -> Option<Arc<Resultado>> {
        if let Some(r) = self.i().resultado.clone() {
            return Some(r);
        }
        if std::mem::replace(&mut self.i().lido_do_disco, true) {
            return None;
        }
        let p = csv()?;
        let quando: DateTime<Utc> = modificado(&p)?.into();
        match processar(&p, quando) {
            Ok(r) => {
                let r = Arc::new(r);
                let mut i = self.i();
                if i.resultado.is_none() {
                    i.resultado = Some(r.clone());
                }
                i.resultado.clone()
            }
            Err(e) => {
                crate::diag!("não foi possível ler o resultado do WizTree: {e}");
                None
            }
        }
    }

    pub fn estado(&self) -> WizEstado {
        let r = self.resultado();
        let i = self.i();
        WizEstado {
            rodando: i.rodando,
            segundos: i.inicio.map(|t| t.elapsed().as_secs()).unwrap_or(0),
            erro: i.erro.clone(),
            medido_em: r.as_ref().and_then(|r| r.quando),
            top: r.map(|r| r.top.clone()).unwrap_or_default(),
        }
    }

    pub fn iniciar(self: &Arc<Self>) -> Result<(), String> {
        {
            let mut i = self.i();
            if i.rodando {
                return Ok(());
            }
            i.rodando = true;
            i.inicio = Some(Instant::now());
            i.erro = None;
        }
        let fim = FimDaLeitura(self.clone());
        let eu = self.clone();
        std::thread::Builder::new()
            .name("cleaner-wiztree".into())
            .spawn(move || {
                let _fim = fim;
                let r = eu.medir();
                let mut i = eu.i();
                match r {
                    Ok(r) => i.resultado = Some(Arc::new(r)),
                    Err(e) => {
                        crate::diag!("leitura do WizTree falhou: {e}");
                        i.erro = Some(e);
                    }
                }
            })
            .map(|_| ())
            .map_err(|e| format!("não foi possível iniciar a leitura: {e}"))
    }

    fn medir(&self) -> Result<Resultado, String> {
        let exe = exe().ok_or("o WizTree não está instalado")?;
        let p = csv().ok_or("pasta de Arquivos de Programas não encontrada")?;
        let xml = schtasks(&["/query", "/xml", "/tn", TAREFA]).map_err(|_| "A leitura rápida não está ativada.".to_string())?;
        conferir(&exe, &xml).map_err(|m| format!("A tarefa do WizTree não confere ({m}). Ative de novo."))?;
        let pasta = p.parent().ok_or("pasta inválida")?;
        seguranca::pasta_confiavel(pasta, &DONOS_SISTEMA).map_err(|m| format!("{m}. Ative de novo."))?;
        let inicio = SystemTime::now();
        let comeco = Instant::now();
        schtasks(&["/run", "/tn", TAREFA]).map_err(|_| "A leitura rápida não está ativada.".to_string())?;
        let mut tamanho_antes = None;
        loop {
            std::thread::sleep(PASSO);
            if comeco.elapsed() > ESPERA {
                return Err("O WizTree demorou demais para ler o disco.".into());
            }
            let m = modificado(&p);
            let tamanho = std::fs::symlink_metadata(&p).ok().map(|m| m.len());
            let livre = abrir_csv(&p).is_ok();
            if csv_pronto(m, inicio, livre) && tamanho.is_some() && tamanho == tamanho_antes {
                let quando: DateTime<Utc> = m.map(Into::into).unwrap_or_else(Utc::now);
                return processar(&p, quando).map_err(|e| format!("não foi possível ler o resultado: {e}"));
            }
            tamanho_antes = tamanho;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CSV: &str = "\u{feff}Gerado por WizTree 4.31 19/12/2026 01:02:01 (Você pode esconder esta mensagem)\r\n\
Nome do Arquivo,Tamanho,Alocado,Modificado,Atributos,Arquivos,Pastas,DRIVECAPACITY,FREESPACE,USEDSPACE,RESERVEDSPACE\r\n\
\"C:\\\",900,1000,2026/12/19 00:56:22,0,10,10,1023097696256,140834344960,882263351296,0\r\n\
\"C:\\Users\\\",500,600,2026/12/18 05:40:31,16,5,5\r\n\
\"C:\\Users\\Ana Lúcia\\\",480,500,2026/12/18 05:40:31,16,5,5\r\n\
\"C:\\Users\\Ana Lúcia\\proj, \"\"novo\"\"\\\",300,320,2026/12/18 05:40:31,16,5,5\r\n\
\"C:\\Users\\Ana Lúcia\\proj, \"\"novo\"\"\\.git\\\",100,120,2026/12/18 05:40:31,16,5,5\r\n\
linha quebrada sem aspas\r\n\
\"C:\\Users\\Ana Lúcia\\sem-fim,12\r\n\
\"C:\\Users\\Ana Lúcia\\AppData\\\",150,150,2026/12/18 05:40:31,16,5,5\r\n\
\"C:\\Users\\Ana Lúcia\\AppData\\Local\\x\\.git\\\",1,1,2026/12/18 05:40:31,16,5,5\r\n\
\"C:\\wt\\\",400,420,2026/12/18 05:40:31,16,5,5\r\n\
\"C:\\wt\\a\\\",250,260,2026/12/18 05:40:31,16,5,5\r\n\
\"C:\\wt\\a\\.git\\\",50,60,2026/12/18 05:40:31,16,5,5\r\n\
\"C:\\wt\\b\\\",abc,1,2026/12/18 05:40:31,16,5,5\r\n\
\"C:\\wt\\c\\\",150,160,2026/12/18 05:40:31,16,5,5\r\n";

    #[test]
    fn le_linhas_com_aspas_virgulas_e_acentos() {
        assert_eq!(ler_linha("\"C:\\a, \"\"b\"\"\\\",12,13"), Some(("C:\\a, \"b\"\\".into(), 12)));
        assert_eq!(ler_linha("\"C:\\Users\\Ana Lúcia\\\",7,8"), Some(("C:\\Users\\Ana Lúcia\\".into(), 7)));
        assert_eq!(ler_linha("Nome do Arquivo,Tamanho"), None);
        assert_eq!(ler_linha("\"C:\\sem-fim,12"), None);
        assert_eq!(ler_linha("\"C:\\x\\\",abc,1"), None);
        assert_eq!(ler_linha("\"C:\\x\\\""), None);
    }

    #[test]
    fn profundidade_conta_a_partir_do_disco() {
        assert_eq!(profundidade("C:\\"), 0);
        assert_eq!(profundidade("C:\\Users\\"), 1);
        assert_eq!(profundidade("C:\\Users\\x\\"), 2);
    }

    #[test]
    fn csv_da_top_e_repos() {
        let l = ler_csv(CSV.as_bytes(), 2).unwrap();
        assert_eq!(
            l.top,
            vec![("C:\\Users\\Ana Lúcia".to_string(), 480), ("C:\\wt\\a".to_string(), 250)]
        );
        assert_eq!(
            l.repos,
            vec![("C:\\Users\\Ana Lúcia\\proj, \"novo\"".to_string(), 300), ("C:\\wt\\a".to_string(), 250)]
        );
    }

    #[test]
    fn git_na_raiz_ou_sem_pai_nao_quebra() {
        let csv = "\"C:\\\",9,9\r\n\"C:\\.GIT\\\",1,1\r\n\".git\\\",1,1\r\n\"C:\\x\\.GiT\\\",1,1\r\n";
        let l = ler_csv(csv.as_bytes(), 2).unwrap();
        assert_eq!(l.repos, vec![("C:".to_string(), 9), ("C:\\x".to_string(), 0)]);
    }

    #[test]
    fn linha_gigante_e_pulada() {
        let mut csv = String::from("\"C:\\\",9,9\r\n\"C:\\");
        csv.push_str(&"a".repeat(LINHA_MAX + 10));
        csv.push_str("\\\",5,5\r\n\"C:\\wt\\\",7,7\r\n\"C:\\wt\\b\\\",3,3\r\n");
        let l = ler_csv(std::io::BufReader::with_capacity(4096, csv.as_bytes()), 5).unwrap();
        assert_eq!(l.top, vec![("C:\\wt\\b".to_string(), 3)]);
    }

    #[test]
    fn csv_cortado_ou_com_erro_falha() {
        let cortado = "\"C:\\\",9,9\r\n\"C:\\wt\\\",7";
        assert_eq!(ler_csv(cortado.as_bytes(), 2).unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
        struct Quebra(usize);
        impl std::io::Read for Quebra {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                if self.0 == 0 {
                    return Err(std::io::Error::other("disco sumiu"));
                }
                self.0 -= 1;
                let l = b"\"C:\\x\\\",1,1\r\n";
                b[..l.len()].copy_from_slice(l);
                Ok(l.len())
            }
        }
        let e = ler_csv(std::io::BufReader::with_capacity(64, Quebra(3)), 2).unwrap_err();
        assert_eq!(e.to_string(), "disco sumiu");
        let q: HashSet<String> = ["c:\\x".to_string()].into();
        assert!(tamanhos_de(cortado.as_bytes(), &q).is_err());
    }

    #[test]
    fn segunda_passada_so_guarda_o_pedido() {
        let q: HashSet<String> = ["c:\\wt\\c".to_string(), "c:\\nao\\existe".to_string()].into();
        let t = tamanhos_de(CSV.as_bytes(), &q).unwrap();
        assert_eq!(t, HashMap::from([("c:\\wt\\c".to_string(), 150)]));
    }

    fn xml_de_exemplo() -> (String, PathBuf, String) {
        let exe = PathBuf::from("C:\\Program Files\\WizTree\\WizTree64.exe");
        let csv = Path::new("C:\\Program Files\\Cleaner\\wiztree\\c.csv");
        let disco = Path::new("D:\\");
        (xml_tarefa("S-1-5-21-1-2-3-1001", &exe, disco, csv), exe, argumentos(disco, csv))
    }

    #[test]
    fn tarefa_roda_como_sistema_com_acao_fixa() {
        let (xml, _, _) = xml_de_exemplo();
        assert!(xml.contains("<Command>C:\\Program Files\\WizTree\\WizTree64.exe</Command>"));
        assert!(xml.contains(
            "<Arguments>D:\\ /export=&quot;C:\\Program Files\\Cleaner\\wiztree\\c.csv&quot; /admin=1 /exportfolders=1 /exportfiles=0 /exportmaxdepth=8</Arguments>"
        ));
        assert!(xml.contains("<UserId>S-1-5-18</UserId>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(!xml.contains("InteractiveToken"));
        assert!(xml.contains("<SecurityDescriptor>D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;GRGX;;;S-1-5-21-1-2-3-1001)</SecurityDescriptor>"));
        assert!(xml.contains("<Triggers />"));
        assert_eq!(xml.matches("<Exec>").count(), 1);
    }

    #[test]
    fn tarefa_alterada_e_recusada() {
        let (xml, exe, args) = xml_de_exemplo();
        assert_eq!(conferir_xml(&xml, &exe, &args), Ok(()));
        let exportado = xml.replace("<Principal id=\"Sistema\">", "<Principal id=\"Author\">");
        assert_eq!(conferir_xml(&exportado, &exe, &args), Ok(()));
        let casos = [
            xml.replace("WizTree64.exe</Command>", "WizTree.exe</Command>"),
            xml.replace("/exportmaxdepth=8", "/exportmaxdepth=9"),
            xml.replace("<UserId>S-1-5-18</UserId>", "<UserId>S-1-5-21-1-2-3-1001</UserId>"),
            xml.replace("HighestAvailable", "LeastPrivilege"),
            xml.replace("</Exec>", "</Exec><Exec><Command>cmd.exe</Command></Exec>"),
            xml.replace("</Arguments>", "</Arguments><WorkingDirectory>C:\\x</WorkingDirectory>"),
            xml.replace("<RunLevel>", "<LogonType>InteractiveToken</LogonType><RunLevel>"),
            xml.replace("</Principals>", "<Principal id=\"b\"><UserId>S-1-5-18</UserId></Principal></Principals>"),
            xml.replace("<Exec>", "<ComHandler><ClassId>x</ClassId></ComHandler><Exec>"),
        ];
        for c in casos {
            assert!(conferir_xml(&c, &exe, &args).is_err(), "{c}");
        }
        let logon = xml.replace("<RunLevel>", "<LogonType>ServiceAccount</LogonType><RunLevel>");
        assert_eq!(conferir_xml(&logon, &exe, &args), Ok(()));
    }

    #[test]
    fn sid_so_aceita_numeros() {
        assert!(sid_valido("S-1-5-21-1-2-3-1001"));
        assert!(!sid_valido("S-1-5-21)(A;;FA;;;WD"));
        assert!(!sid_valido("WD"));
    }

    #[test]
    fn wiztree_instalado_passa_na_lista_de_permitidos() {
        if let Some(e) = exe() {
            assert_eq!(conferir_wiztree(&e), Ok(()));
        }
        let d = tempfile::tempdir().unwrap();
        let falso = d.path().join("WizTree64.exe");
        std::fs::write(&falso, b"MZ").unwrap();
        assert!(conferir_wiztree(&falso).is_err());
    }

    #[test]
    fn resultado_so_vale_se_so_o_sistema_escreve() {
        let pasta_ok = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;S-1-5-21-9)";
        let arquivo_ok = "O:SYD:(A;ID;FA;;;SY)(A;ID;FA;;;BA)(A;ID;0x1200a9;;;S-1-5-21-9)";
        assert!(csv_confiavel(pasta_ok, arquivo_ok));
        assert!(!csv_confiavel("O:S-1-5-21-9D:P(A;OICI;FA;;;SY)", arquivo_ok));
        assert!(!csv_confiavel("O:BAD:P(A;OICI;FA;;;S-1-5-21-9)", arquivo_ok));
        assert!(!csv_confiavel(pasta_ok, "O:S-1-5-21-9D:(A;ID;FA;;;SY)"));
        assert!(!csv_confiavel(pasta_ok, "O:SYD:(A;;FA;;;WD)"));
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.csv");
        std::fs::write(&p, CSV).unwrap();
        assert_eq!(abrir_csv(&p).err().map(|e| e.kind()), Some(std::io::ErrorKind::PermissionDenied));
        assert!(processar(&p, Utc::now()).is_err());
    }

    #[test]
    fn pasta_de_dados_atalho_ou_fraca_e_afastada() {
        let d = tempfile::tempdir().unwrap();
        let eu = crate::controle::sid_atual().unwrap();
        let sddl = format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;{eu})");
        let donos = [eu.as_str()];
        let nova = d.path().join("nova");
        let f = preparar_pasta(&nova, &sddl, &donos).unwrap();
        drop(f);
        assert!(preparar_pasta(&nova, &sddl, &donos).is_ok());
        let alvo = d.path().join("alvo");
        std::fs::create_dir(&alvo).unwrap();
        std::fs::write(alvo.join("fica.txt"), b"x").unwrap();
        let link = d.path().join("link");
        let ok = Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&alvo).output().unwrap();
        assert!(ok.status.success());
        assert!(preparar_pasta(&link, &sddl, &donos).is_ok());
        assert!(std::fs::symlink_metadata(&link).unwrap().is_dir());
        assert!(!seguranca::eh_atalho(&seguranca::abrir(&link, seguranca::READ_CONTROL).unwrap()));
        assert!(alvo.join("fica.txt").exists());
        let fraca = d.path().join("fraca");
        std::fs::create_dir(&fraca).unwrap();
        std::fs::write(fraca.join("plantado.csv"), b"x").unwrap();
        assert!(preparar_pasta(&fraca, &sddl, &donos).is_ok());
        assert!(!fraca.join("plantado.csv").exists());
        let afastadas = std::fs::read_dir(d.path()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".recusada-")).count();
        assert_eq!(afastadas, 2);
    }

    #[test]
    fn fim_da_leitura_libera_mesmo_com_panico() {
        let w = Arc::new(WizTree::default());
        w.i().rodando = true;
        let fim = FimDaLeitura(w.clone());
        let r = std::thread::spawn(move || {
            let _fim = fim;
            panic!("falhou no meio");
        })
        .join();
        assert!(r.is_err());
        assert!(!w.i().rodando);
    }

    #[test]
    fn csv_so_vale_depois_do_pedido_e_sem_escritor() {
        let t = SystemTime::now();
        assert!(csv_pronto(Some(t), t, true));
        assert!(!csv_pronto(Some(t), t, false));
        assert!(!csv_pronto(Some(t - Duration::from_secs(60)), t, true));
        assert!(!csv_pronto(None, t, true));
    }
}
