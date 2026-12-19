use serde::Serialize;
use std::collections::HashSet;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

const REPARSE: u32 = 0x400;
pub const PROFUNDIDADE_VARREDURA: usize = 4;

const FORA: [&str; 22] = [
    "appdata",
    "program files",
    "program files (x86)",
    "programdata",
    "windows",
    "$recycle.bin",
    "system volume information",
    "node_modules",
    "target",
    "build",
    ".gradle",
    ".cargo",
    ".rustup",
    ".m2",
    ".nuget",
    ".npm",
    ".vscode",
    "scoop",
    "go",
    ".git",
    "vendor",
    "site-packages",
];

const PASTAS_DO_PERFIL: [&str; 9] = [
    "source\\repos",
    "dev",
    "projects",
    "code",
    "src",
    "repos",
    "IdeaProjects",
    "Documents\\GitHub",
    "orca",
];

const NOMES_NO_DISCO: [&str; 8] = ["wt", "worktrees", "repos", "dev", "projects", "src", "code", "git"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tipo {
    Clone,
    Worktree,
}

pub const ANALISE_COPIAS: bool = false;
pub const INDISPONIVEL: &str = "indisponível nesta versão";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Copia {
    pub caminho: PathBuf,
    pub repo: PathBuf,
    pub tipo: Tipo,
    pub travado: bool,
}

fn reparse(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_attributes() & REPARSE != 0)
}

fn pasta_comum(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && m.file_attributes() & REPARSE == 0)
}

pub fn chave(p: &Path) -> String {
    p.to_string_lossy().trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase()
}

pub fn fora_do_alcance(p: &Path) -> bool {
    p.components().any(|c| match c {
        Component::Normal(n) => FORA.iter().any(|f| n.to_string_lossy().eq_ignore_ascii_case(f)),
        _ => false,
    })
}

pub fn ignorado(p: &Path, ignorar: &[PathBuf]) -> bool {
    let k = chave(p);
    ignorar.iter().map(|i| chave(i)).filter(|i| !i.is_empty()).any(|i| k == i || k.starts_with(&format!("{i}\\")))
}

pub fn eh_repo(p: &Path) -> bool {
    pasta_comum(&p.join(".git"))
}

pub fn forma_local(p: &Path) -> bool {
    let s = p.to_string_lossy();
    let b = s.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

pub fn resolver_git(linha: &str, base: &Path) -> Option<PathBuf> {
    let t = linha.trim().replace('/', "\\");
    if t.is_empty() {
        return None;
    }
    let p = PathBuf::from(&t);
    let p = if forma_local(&p) {
        p
    } else if t.starts_with('\\') || t.contains(':') || p.has_root() || p.is_absolute() {
        return None;
    } else {
        base.join(p)
    };
    forma_local(&p).then_some(p)
}

pub fn alvo_gitdir(conteudo: &str, base: &Path) -> Option<PathBuf> {
    resolver_git(conteudo.lines().next()?.trim().strip_prefix("gitdir:")?, base)
}

pub fn ler_sem_atalho(p: &Path) -> std::io::Result<String> {
    if std::fs::symlink_metadata(p)?.file_attributes() & REPARSE != 0 {
        return Err(std::io::Error::other("é um atalho"));
    }
    std::fs::read_to_string(p)
}

pub fn ler_gitdir(arquivo: &Path) -> Option<PathBuf> {
    let texto = ler_sem_atalho(arquivo).ok()?;
    resolver_git(texto.lines().next()?, arquivo.parent()?).filter(|p| disco_fixo(p))
}

pub fn disco_fixo(p: &Path) -> bool {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::core::HSTRING;
    const DRIVE_FIXED: u32 = 3;
    if !forma_local(p) {
        return false;
    }
    let raiz = format!("{}:\\", p.to_string_lossy().as_bytes()[0] as char);
    unsafe { GetDriveTypeW(&HSTRING::from(raiz.as_str())) == DRIVE_FIXED }
}

pub fn aceitar_canonico(p: PathBuf) -> Option<PathBuf> {
    let s = p.to_string_lossy().into_owned();
    let limpo = match s.strip_prefix(r"\\?\") {
        Some(r) if r.starts_with("UNC\\") || r.starts_with("UNC/") => return None,
        Some(r) => PathBuf::from(r),
        None => p,
    };
    disco_fixo(&limpo).then_some(limpo)
}

pub fn passa_por_atalho(p: &Path) -> bool {
    p.ancestors().any(|a| std::fs::symlink_metadata(a).is_ok_and(|m| m.file_attributes() & REPARSE != 0))
}

pub fn local_canonico(p: &Path, oque: &str) -> Result<PathBuf, String> {
    if !disco_fixo(p) {
        return Err(format!("{oque} aponta para fora de um disco local"));
    }
    if passa_por_atalho(p) {
        return Err(format!("{oque} aponta por um atalho"));
    }
    let c = std::fs::canonicalize(p).map_err(|_| format!("{oque} aponta para uma pasta que não existe"))?;
    aceitar_canonico(c).ok_or_else(|| format!("{oque} aponta para fora de um disco local"))
}

pub fn gitdir_local(pasta: &Path) -> Result<PathBuf, String> {
    let ponto = pasta.join(".git");
    let m = std::fs::symlink_metadata(&ponto).map_err(|e| e.to_string())?;
    if m.file_attributes() & REPARSE != 0 {
        return Err("o .git é um atalho".into());
    }
    if m.is_dir() {
        return local_canonico(&ponto, "o .git");
    }
    let texto = std::fs::read_to_string(&ponto).map_err(|e| e.to_string())?;
    let alvo = alvo_gitdir(&texto, pasta).ok_or_else(|| "o .git aponta para fora de um disco local".to_string())?;
    local_canonico(&alvo, "o .git")
}

pub fn comum_de(dir: &Path) -> Result<PathBuf, String> {
    match ler_sem_atalho(&dir.join("commondir")) {
        Ok(t) => {
            let alvo = resolver_git(t.lines().next().unwrap_or(""), dir)
                .ok_or_else(|| "o commondir aponta para fora de um disco local".to_string())?;
            local_canonico(&alvo, "o commondir")
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(dir.to_path_buf()),
        Err(e) => Err(e.to_string()),
    }
}

pub fn git_local(pasta: &Path) -> Result<(PathBuf, PathBuf), String> {
    let dir = gitdir_local(pasta)?;
    let comum = comum_de(&dir)?;
    Ok((dir, comum))
}

pub fn dir_git(pasta: &Path) -> Option<PathBuf> {
    gitdir_local(pasta).ok()
}

pub fn configs_git(pasta: &Path) -> Vec<PathBuf> {
    let Ok((dir, comum)) = git_local(pasta) else { return Vec::new() };
    let mut v = vec![comum.join("config"), comum.join("config.worktree"), dir.join("config.worktree")];
    if let Ok(rd) = std::fs::read_dir(comum.join("worktrees")) {
        v.extend(rd.flatten().map(|e| e.path()).filter(|m| pasta_comum(m)).map(|m| m.join("config.worktree")));
    }
    v.sort();
    v.dedup();
    v
}

pub fn chave_arriscada(chave: &str) -> bool {
    let k = chave.trim().to_lowercase();
    let secao = k.split('.').next().unwrap_or("");
    let ultimo = k.rsplit('.').next().unwrap_or("");
    ["filter", "gpg", "include", "includeif", "credential"].contains(&secao)
        || ultimo.ends_with("command")
        || ultimo.ends_with("cmd")
        || [
            "core.fsmonitor",
            "core.hookspath",
            "core.sshcommand",
            "core.worktree",
            "core.excludesfile",
            "core.attributesfile",
            "mailmap.file",
            "mailmap.blob",
        ]
        .contains(&k.as_str())
        || (secao == "diff" && ultimo == "textconv")
}

pub fn decodificar(bruto: &str) -> String {
    let mut out = String::new();
    let mut aspas = false;
    let mut it = bruto.trim_start().chars();
    while let Some(c) = it.next() {
        match c {
            '"' => aspas = !aspas,
            '\\' => match it.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('b') => out.push('\u{8}'),
                Some(o) => out.push(o),
                None => {}
            },
            ';' | '#' if !aspas => break,
            _ => out.push(c),
        }
    }
    out
}

pub fn valor_de_rede(valor: &str) -> bool {
    let v = valor.trim_start();
    let mut c = v.chars();
    let barra = |c: Option<char>| matches!(c, Some('\\' | '/'));
    (barra(c.next()) && matches!(c.next(), Some('\\' | '/' | '?')))
        || v.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("file:"))
}

pub fn arriscada_na_config(saida: &str) -> Option<String> {
    for entrada in saida.split('\0').filter(|e| !e.is_empty()) {
        let (chave, valor) = entrada.split_once('\n').unwrap_or((entrada, ""));
        let chave = chave.trim().to_lowercase();
        if chave_arriscada(&chave) || valor_de_rede(valor) {
            return Some(chave);
        }
    }
    None
}

pub fn chave_suspeita(texto: &str) -> Option<String> {
    let texto = texto.trim_start_matches('\u{feff}');
    let mut secao = String::new();
    for linha in texto.lines() {
        let mut l = linha.trim();
        if l.starts_with('[') {
            let Some(fim) = l.find(']') else { return Some(l.to_string()) };
            let cabecalho = &l[1..fim];
            let (nome, sub) = match cabecalho.split_once(|c: char| c.is_whitespace()) {
                Some((n, r)) => (n.trim(), Some(r.trim().trim_matches('"'))),
                None => (cabecalho.trim(), None),
            };
            secao = nome.to_lowercase();
            if let Some(sub) = sub {
                secao = format!("{secao}.{sub}");
            }
            l = l[fim + 1..].trim();
            if l.contains('[') {
                return Some(linha.trim().to_string());
            }
        }
        if l.is_empty() || l.starts_with('#') || l.starts_with(';') {
            continue;
        }
        let nome = l.split(['=', ' ', '\t']).next().unwrap_or("").trim().to_lowercase();
        let completa = format!("{secao}.{nome}");
        let bruto = l.split_once('=').map(|(_, v)| v).unwrap_or("");
        if chave_arriscada(&completa) || valor_de_rede(&decodificar(bruto)) || valor_de_rede(&bruto.replace('"', "")) {
            return Some(completa);
        }
    }
    None
}

pub fn config_suspeita_nos_arquivos(pasta: &Path) -> Option<String> {
    if let Err(e) = git_local(pasta) {
        return Some(e);
    }
    for c in configs_git(pasta) {
        match std::fs::symlink_metadata(&c) {
            Ok(m) if m.file_attributes() & REPARSE != 0 => return Some(c.display().to_string()),
            Ok(_) => {}
            Err(_) => continue,
        }
        match std::fs::read(&c) {
            Ok(b) => {
                if let Some(k) = chave_suspeita(&String::from_utf8_lossy(&b)) {
                    return Some(k);
                }
            }
            Err(_) => return Some(c.display().to_string()),
        }
    }
    None
}

fn registro(meta: &Path) -> Result<Option<(PathBuf, bool)>, String> {
    let fora = || "um worktree registrado aponta para fora de um disco local".to_string();
    match std::fs::symlink_metadata(meta) {
        Ok(m) if m.file_attributes() & REPARSE != 0 => return Err("um registro de worktree é um atalho".into()),
        Ok(m) if m.is_dir() => {}
        _ => return Ok(None),
    }
    let texto = match ler_sem_atalho(&meta.join("gitdir")) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let gitfile = resolver_git(texto.lines().next().unwrap_or(""), meta).ok_or_else(fora)?;
    let pasta = gitfile.parent().map(Path::to_path_buf).ok_or_else(fora)?;
    if !disco_fixo(&pasta) {
        return Err(fora());
    }
    if passa_por_atalho(&pasta) {
        return Err("um worktree registrado aponta por um atalho".into());
    }
    if std::fs::symlink_metadata(&pasta).is_err() {
        return Ok(None);
    }
    let pasta = local_canonico(&pasta, "um worktree registrado")?;
    if !pasta_comum(&pasta) || !pasta.join(".git").is_file() {
        return Ok(None);
    }
    Ok(Some((pasta, std::fs::symlink_metadata(meta.join("locked")).is_ok())))
}

fn registros(comum: &Path) -> Vec<Result<Option<(PathBuf, bool)>, String>> {
    let Ok(rd) = std::fs::read_dir(comum.join("worktrees")) else { return Vec::new() };
    rd.flatten().map(|e| registro(&e.path())).collect()
}

pub fn worktrees_registrados(comum: &Path) -> Result<Vec<(PathBuf, bool)>, String> {
    let mut v = Vec::new();
    for r in registros(comum) {
        if let Some(w) = r? {
            v.push(w);
        }
    }
    v.sort();
    Ok(v)
}

pub fn worktrees_de(repo: &Path) -> Vec<(PathBuf, bool)> {
    let mut v: Vec<_> = registros(&repo.join(".git")).into_iter().filter_map(|r| r.ok().flatten()).collect();
    v.sort();
    v
}

pub fn atalho_no_git(dir: &Path, comum: &Path) -> Result<(), String> {
    let mut pastas = vec![dir.to_path_buf(), comum.to_path_buf()];
    for base in [dir, comum] {
        pastas.push(base.join("refs"));
        pastas.push(base.join("objects").join("info"));
    }
    pastas.sort();
    pastas.dedup();
    for p in pastas {
        let rd = match std::fs::read_dir(&p) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.to_string()),
        };
        for e in rd {
            let e = e.map_err(|e| e.to_string())?;
            let m = std::fs::symlink_metadata(e.path()).map_err(|e| e.to_string())?;
            if m.file_attributes() & REPARSE != 0 {
                return Err("o .git tem um atalho dentro".into());
            }
        }
    }
    Ok(())
}

pub fn sem_prefixo(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(r) if !r.starts_with("UNC\\") => PathBuf::from(r),
        _ => p,
    }
}

pub fn de_repos(repos: &[PathBuf]) -> Vec<Copia> {
    let mut vistos = HashSet::new();
    let mut out = Vec::new();
    for repo in repos {
        if !disco_fixo(repo) || !eh_repo(repo) || reparse(repo) {
            continue;
        }
        let repo = &std::fs::canonicalize(repo).map(sem_prefixo).unwrap_or_else(|_| repo.clone());
        if !disco_fixo(repo) {
            continue;
        }
        if vistos.insert(chave(repo)) {
            out.push(Copia { caminho: repo.clone(), repo: repo.clone(), tipo: Tipo::Clone, travado: false });
        }
        for (wt, travado) in worktrees_de(repo) {
            if vistos.insert(chave(&wt)) {
                out.push(Copia { caminho: wt, repo: repo.clone(), tipo: Tipo::Worktree, travado });
            }
        }
    }
    out
}

pub fn varrer(raizes: &[PathBuf], profundidade: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut vistos = HashSet::new();
    for r in raizes {
        descer(r, profundidade, &mut out, &mut vistos);
    }
    out
}

fn descer(dir: &Path, resta: usize, out: &mut Vec<PathBuf>, vistos: &mut HashSet<String>) {
    if !disco_fixo(dir) || !pasta_comum(dir) || !vistos.insert(chave(dir)) {
        return;
    }
    if eh_repo(dir) {
        out.push(dir.to_path_buf());
        return;
    }
    if resta == 0 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut filhos: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| !FORA.iter().any(|f| n.to_string_lossy().eq_ignore_ascii_case(f))))
        .collect();
    filhos.sort();
    for f in filhos {
        descer(&f, resta - 1, out, vistos);
    }
}

pub fn raizes_padrao(perfil: &Path, discos: &[PathBuf]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = PASTAS_DO_PERFIL.iter().map(|p| perfil.join(p)).filter(|p| pasta_comum(p)).collect();
    for d in discos {
        let Ok(rd) = std::fs::read_dir(d) else { continue };
        let mut achados: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name().is_some_and(|n| NOMES_NO_DISCO.iter().any(|x| n.to_string_lossy().eq_ignore_ascii_case(x)))
                    && pasta_comum(p)
            })
            .collect();
        achados.sort();
        v.extend(achados);
    }
    v
}

fn pastas_pessoais() -> &'static [String] {
    static P: OnceLock<Vec<String>> = OnceLock::new();
    P.get_or_init(|| {
        use windows::Win32::UI::Shell::{
            FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
            FOLDERID_Profile, FOLDERID_Public, FOLDERID_SkyDrive, FOLDERID_Videos,
        };
        [
            FOLDERID_Desktop,
            FOLDERID_Documents,
            FOLDERID_Downloads,
            FOLDERID_Pictures,
            FOLDERID_Music,
            FOLDERID_Videos,
            FOLDERID_SkyDrive,
            FOLDERID_Profile,
            FOLDERID_Public,
        ]
        .iter()
        .filter_map(crate::paths::pasta_conhecida)
        .map(|p| chave(&p))
        .chain(std::env::var_os("OneDrive").map(|p| chave(Path::new(&p))))
        .filter(|k| !k.is_empty())
        .collect()
    })
}

fn cobre(k: &str, pasta: &str) -> bool {
    pasta == k || pasta.starts_with(&format!("{k}\\"))
}

pub fn proibido(p: &Path, perfil: Option<&Path>) -> bool {
    let k = chave(p);
    if k.len() <= 3 || p.parent().is_none() {
        return true;
    }
    if perfil.map(chave).is_some_and(|pf| cobre(&k, &pf)) || pastas_pessoais().iter().any(|pf| cobre(&k, pf)) {
        return true;
    }
    let partes: Vec<&str> = k.split('\\').collect();
    let primeira = partes.get(1).copied().unwrap_or("");
    ["windows", "program files", "program files (x86)", "programdata"].contains(&primeira)
        || (partes.len() <= 3 && primeira == "users")
}

pub fn discos_fixos() -> Vec<PathBuf> {
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    use windows::core::HSTRING;
    const DRIVE_FIXED: u32 = 3;
    let mascara = unsafe { GetLogicalDrives() };
    (0..26u32)
        .filter(|i| mascara & (1 << i) != 0)
        .map(|i| format!("{}:\\", (b'A' + i as u8) as char))
        .filter(|d| unsafe { GetDriveTypeW(&HSTRING::from(d.as_str())) } == DRIVE_FIXED)
        .map(PathBuf::from)
        .collect()
}

pub fn mesmo_disco(a: &Path, b: &Path) -> bool {
    let letra = |p: &Path| chave(p).chars().next();
    letra(a).is_some() && letra(a) == letra(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(dir: &Path) {
        std::fs::create_dir_all(dir.join(".git").join("objects")).unwrap();
        std::fs::write(dir.join(".git").join("HEAD"), b"ref: refs/heads/main\n").unwrap();
    }

    fn worktree(principal: &Path, nome: &str, pasta: &Path, travado: bool) {
        std::fs::create_dir_all(pasta).unwrap();
        let meta = principal.join(".git").join("worktrees").join(nome);
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(pasta.join(".git"), format!("gitdir: {}\n", meta.display())).unwrap();
        let gitfile = pasta.join(".git").to_string_lossy().replace('\\', "/");
        std::fs::write(meta.join("gitdir"), format!("{gitfile}\n")).unwrap();
        if travado {
            std::fs::write(meta.join("locked"), b"").unwrap();
        }
    }

    #[test]
    fn acha_clones_e_worktrees_ligados() {
        let d = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(d.path()).map(sem_prefixo).unwrap();
        let principal = base.join("proj");
        repo(&principal);
        worktree(&principal, "a", &base.join("wt").join("proj-a"), false);
        worktree(&principal, "b", &base.join("outro").join("proj-b"), true);
        let meta_sumido = principal.join(".git").join("worktrees").join("sumiu");
        std::fs::create_dir_all(&meta_sumido).unwrap();
        std::fs::write(meta_sumido.join("gitdir"), "C:/nao/existe/.git\n").unwrap();
        let c = de_repos(&[principal.clone(), principal.clone()]);
        assert_eq!(c.len(), 3);
        assert_eq!(c[0], Copia { caminho: principal.clone(), repo: principal.clone(), tipo: Tipo::Clone, travado: false });
        assert_eq!(c[1].caminho, base.join("outro").join("proj-b"));
        assert!(c[1].travado);
        assert_eq!(c[2].caminho, base.join("wt").join("proj-a"));
        assert_eq!(c[2].tipo, Tipo::Worktree);
        assert!(!c[2].travado);
    }

    #[test]
    fn varredura_respeita_profundidade_e_pula_pastas_pesadas() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        repo(&r.join("a"));
        repo(&r.join("x").join("y").join("b"));
        repo(&r.join("node_modules").join("c"));
        repo(&r.join("a").join("dentro"));
        repo(&r.join("1").join("2").join("3").join("4").join("fundo"));
        let achados = varrer(&[r.to_path_buf()], 3);
        assert_eq!(achados, vec![r.join("a"), r.join("x").join("y").join("b")]);
    }

    #[test]
    fn raizes_padrao_so_as_que_existem() {
        let d = tempfile::tempdir().unwrap();
        let perfil = d.path().join("perfil");
        std::fs::create_dir_all(perfil.join("source").join("repos")).unwrap();
        std::fs::create_dir_all(perfil.join("Documents")).unwrap();
        let disco = d.path().join("disco");
        std::fs::create_dir_all(disco.join("wt")).unwrap();
        std::fs::create_dir_all(disco.join("Repos")).unwrap();
        std::fs::create_dir_all(disco.join("fotos")).unwrap();
        std::fs::write(disco.join("dev"), b"arquivo").unwrap();
        assert_eq!(
            raizes_padrao(&perfil, &[disco.clone()]),
            vec![perfil.join("source\\repos"), disco.join("Repos"), disco.join("wt")]
        );
    }

    #[test]
    fn fora_do_alcance_e_ignorados() {
        assert!(fora_do_alcance(Path::new("C:\\Users\\a\\AppData\\Local\\x")));
        assert!(fora_do_alcance(Path::new("C:\\p\\node_modules\\y")));
        assert!(!fora_do_alcance(Path::new("C:\\wt\\proj")));
        let ign = vec![PathBuf::from("C:\\wt\\Velho")];
        assert!(ignorado(Path::new("c:\\wt\\velho"), &ign));
        assert!(ignorado(Path::new("C:\\wt\\velho\\sub"), &ign));
        assert!(!ignorado(Path::new("C:\\wt\\velho2"), &ign));
    }

    #[test]
    fn caminhos_proibidos() {
        let perfil = Path::new("C:\\Users\\ana");
        assert!(proibido(Path::new("C:\\"), Some(perfil)));
        assert!(proibido(Path::new("D:\\"), Some(perfil)));
        assert!(proibido(Path::new("C:\\Users"), Some(perfil)));
        assert!(proibido(Path::new("C:\\Users\\ana"), Some(perfil)));
        assert!(proibido(Path::new("C:\\Windows\\System32"), Some(perfil)));
        assert!(proibido(Path::new("C:\\Program Files\\Git"), Some(perfil)));
        assert!(!proibido(Path::new("C:\\wt\\proj"), Some(perfil)));
        assert!(!proibido(Path::new("C:\\Users\\ana\\dev\\proj"), Some(perfil)));
        assert!(proibido(Path::new("C:\\Users\\Public"), Some(perfil)));
        assert!(proibido(Path::new("D:\\Users\\outra"), Some(perfil)));
        assert!(!proibido(Path::new("D:\\Users\\outra\\proj"), Some(perfil)));
        for id in [
            windows::Win32::UI::Shell::FOLDERID_Documents,
            windows::Win32::UI::Shell::FOLDERID_Desktop,
            windows::Win32::UI::Shell::FOLDERID_Downloads,
        ] {
            if let Some(p) = crate::paths::pasta_conhecida(&id) {
                assert!(proibido(&p, None), "{p:?}");
                if let Some(pai) = p.parent() {
                    assert!(proibido(pai, None), "{pai:?}");
                }
                assert!(!proibido(&p.join("GitHub").join("proj"), None));
            }
        }
    }

    #[test]
    fn so_discos_fixos_locais() {
        let sistema = crate::paths::disco_do_sistema();
        assert!(disco_fixo(&sistema.join("wt")));
        assert!(!disco_fixo(Path::new("\\\\servidor\\pasta\\repo")));
        assert!(!disco_fixo(Path::new("\\\\?\\UNC\\servidor\\pasta")));
        assert!(!disco_fixo(Path::new("wt\\repo")));
        assert!(!disco_fixo(Path::new("C:repo")));
        let livre = (b'A'..=b'Z').rev().map(|c| format!("{}:\\", c as char)).find(|d| !Path::new(d).exists()).unwrap();
        assert!(!disco_fixo(&Path::new(&livre).join("repo")));
        assert!(de_repos(&[PathBuf::from("\\\\servidor\\pasta\\repo")]).is_empty());
        assert!(varrer(&[PathBuf::from("\\\\servidor\\pasta")], 2).is_empty());
    }

    #[test]
    fn gitdir_de_rede_e_recusado_sem_tocar_no_disco() {
        let base = Path::new("Z:\\nao\\existe");
        assert_eq!(alvo_gitdir("gitdir: \\\\host\\share\\x\n", base), None);
        assert_eq!(alvo_gitdir("gitdir: //host/share/x", base), None);
        assert_eq!(alvo_gitdir("gitdir: \\\\?\\UNC\\host\\x", base), None);
        assert_eq!(alvo_gitdir("gitdir: \\\\.\\C:\\x", base), None);
        assert_eq!(alvo_gitdir("gitdir: \\x", base), None);
        assert_eq!(alvo_gitdir("gitdir: C:x", base), None);
        assert_eq!(alvo_gitdir("gitdir: a:b", base), None);
        assert_eq!(alvo_gitdir("nada", base), None);
        assert_eq!(alvo_gitdir("gitdir: C:/repo/.git/worktrees/a", base), Some(PathBuf::from("C:\\repo\\.git\\worktrees\\a")));
        assert_eq!(alvo_gitdir("gitdir: ../r/.git", base), Some(PathBuf::from("Z:\\nao\\existe\\..\\r\\.git")));
        assert_eq!(resolver_git("\\\\host\\share", base), None);
        assert!(!forma_local(Path::new("\\\\host\\share")));
    }

    #[test]
    fn forma_canonica_de_rede_e_recusada() {
        assert_eq!(aceitar_canonico(PathBuf::from("\\\\?\\UNC\\host\\share\\x")), None);
        assert_eq!(aceitar_canonico(PathBuf::from("\\\\host\\share\\x")), None);
        let sistema = crate::paths::disco_do_sistema();
        let s = sistema.to_string_lossy().into_owned();
        assert_eq!(aceitar_canonico(PathBuf::from(format!("\\\\?\\{s}x"))), Some(PathBuf::from(format!("{s}x"))));
        let d = tempfile::tempdir().unwrap();
        let alvo = d.path().join("alvo");
        std::fs::create_dir(&alvo).unwrap();
        let link = d.path().join("link");
        let ok = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&alvo).output().unwrap();
        assert!(ok.status.success());
        std::fs::create_dir(alvo.join(".git")).unwrap();
        assert_eq!(local_canonico(&link, "o .git").unwrap_err(), "o .git aponta por um atalho");
        assert_eq!(local_canonico(&link.join(".git"), "o commondir").unwrap_err(), "o commondir aponta por um atalho");
        assert_eq!(local_canonico(&link.join("..").join("alvo"), "x").unwrap_err(), "x aponta por um atalho");
        assert!(local_canonico(&alvo, "x").is_ok());
        assert!(passa_por_atalho(&link.join("nada")));
        assert!(!passa_por_atalho(&alvo.join("nada")));
        let wt = d.path().join("wt");
        std::fs::create_dir(&wt).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", link.join(".git").display())).unwrap();
        assert_eq!(gitdir_local(&wt).unwrap_err(), "o .git aponta por um atalho");
        assert!(local_canonico(&d.path().join("nada"), "o .git").unwrap_err().contains("não existe"));
    }

    #[test]
    fn atalho_dentro_do_git_e_recusado() {
        let d = tempfile::tempdir().unwrap();
        let principal = d.path().join("proj");
        repo(&principal);
        let git = principal.join(".git");
        std::fs::create_dir_all(git.join("refs").join("heads")).unwrap();
        std::fs::create_dir_all(git.join("objects").join("info")).unwrap();
        assert_eq!(atalho_no_git(&git, &git), Ok(()));
        let fora = d.path().join("fora");
        std::fs::create_dir(&fora).unwrap();
        let junction = |link: &Path| {
            let ok = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(link).arg(&fora).output().unwrap();
            assert!(ok.status.success());
        };
        for link in [git.join("hooks"), git.join("refs").join("tags"), git.join("objects").join("info").join("x")] {
            junction(&link);
            assert_eq!(atalho_no_git(&git, &git).unwrap_err(), "o .git tem um atalho dentro", "{}", link.display());
            std::fs::remove_dir(&link).unwrap();
        }
        let wt = d.path().join("wt");
        worktree(&principal, "a", &wt, false);
        let admin = git.join("worktrees").join("a");
        junction(&admin.join("commondir"));
        assert!(ler_sem_atalho(&admin.join("commondir")).is_err());
        assert!(git_local(&wt).is_err());
        assert_eq!(atalho_no_git(&admin, &git).unwrap_err(), "o .git tem um atalho dentro");
    }

    #[test]
    fn worktree_com_gitdir_de_rede_some_da_lista() {
        let d = tempfile::tempdir().unwrap();
        let principal = d.path().join("proj");
        repo(&principal);
        let meta = principal.join(".git").join("worktrees").join("rede");
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(meta.join("gitdir"), "//host/share/wt/.git\n").unwrap();
        assert!(worktrees_de(&principal).is_empty());
        assert_eq!(
            worktrees_registrados(&principal.join(".git")).unwrap_err(),
            "um worktree registrado aponta para fora de um disco local"
        );
        std::fs::write(meta.join("gitdir"), "C:/nao/existe/wt/.git\n").unwrap();
        assert_eq!(worktrees_registrados(&principal.join(".git")), Ok(Vec::new()));
        let wt = d.path().join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: \\\\host\\share\\x\n").unwrap();
        assert!(gitdir_local(&wt).unwrap_err().contains("fora de um disco local"));
        assert_eq!(dir_git(&wt), None);
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", meta.display())).unwrap();
        std::fs::write(meta.join("commondir"), "\\\\host\\share\n").unwrap();
        assert!(git_local(&wt).unwrap_err().contains("commondir"));
    }

    #[test]
    fn config_local_com_comando_e_suspeita() {
        assert_eq!(chave_suspeita("[core]\n\tbare = false\n[remote \"origin\"]\n\turl = x\n"), None);
        assert_eq!(chave_suspeita("[filter \"lfs\"]\n\tclean = git-lfs clean\n").as_deref(), Some("filter.lfs.clean"));
        assert_eq!(chave_suspeita("[gpg]\n\tprogram = x.exe\n").as_deref(), Some("gpg.program"));
        assert_eq!(chave_suspeita("[core]\n\tsshCommand = evil\n").as_deref(), Some("core.sshcommand"));
        assert_eq!(chave_suspeita("[diff \"x\"]\n\ttextconv = a\n\tcmd = b\n").as_deref(), Some("diff.x.textconv"));
        assert_eq!(chave_suspeita("[include]\n\tpath = ../c\n").as_deref(), Some("include.path"));
        assert_eq!(chave_suspeita("[includeIf \"gitdir:x\"]\n\tpath = ../c\n").as_deref(), Some("includeif.gitdir:x.path"));
        assert_eq!(chave_suspeita("[core] fsmonitorCommand = x\n").as_deref(), Some("core.fsmonitorcommand"));
        assert_eq!(chave_suspeita("# filter = x\n[user]\n\tname = a\n"), None);

        assert_eq!(chave_suspeita("\u{feff}[filter \"x\"]\n\tclean = calc\n").as_deref(), Some("filter.x.clean"));
        assert_eq!(chave_suspeita("[credential]\n\thelper = x\n").as_deref(), Some("credential.helper"));
        assert_eq!(chave_suspeita("[diff \"bin\"]\n\ttextconv = x\n").as_deref(), Some("diff.bin.textconv"));
        assert_eq!(chave_suspeita("[core]\n\tworktree = //host/share\n").as_deref(), Some("core.worktree"));
        assert_eq!(chave_suspeita("[core]\n\thooksPath = x\n").as_deref(), Some("core.hookspath"));
        assert_eq!(chave_suspeita("[core]\n\texcludesFile = //h/s/x\n").as_deref(), Some("core.excludesfile"));
        assert_eq!(chave_suspeita("[core]\n\tattributesFile = //h/s/x\n").as_deref(), Some("core.attributesfile"));

        assert_eq!(chave_suspeita("[mailmap]\n\tfile = x\n").as_deref(), Some("mailmap.file"));
        assert_eq!(chave_suspeita("[mailmap]\n\tblob = HEAD:x\n").as_deref(), Some("mailmap.blob"));
        assert_eq!(chave_suspeita("[remote \"o\"]\n\turl = \\\\host\\share\\r\n").as_deref(), Some("remote.o.url"));
        assert_eq!(chave_suspeita("[remote \"o\"]\n\turl = \"//host/share/r\"\n").as_deref(), Some("remote.o.url"));
        assert_eq!(chave_suspeita("[remote \"o\"]\n\turl = \"/\"/host/r\n").as_deref(), Some("remote.o.url"));
        assert_eq!(chave_suspeita("[x]\n\ty = FILE://host/r\n").as_deref(), Some("x.y"));
        assert_eq!(chave_suspeita("[remote \"o\"]\n\turl = C:/r.git\n\tfetch = +refs/heads/*:refs/remotes/o/*\n"), None);

        let repro = "[x] [core] worktree = /\\\\192.0.2.1/nada\n";
        assert_eq!(chave_suspeita(repro).as_deref(), Some("[x] [core] worktree = /\\\\192.0.2.1/nada"));
        assert!(chave_suspeita("[x] [y] z = a\n").is_some());
        assert_eq!(chave_suspeita("[x]\n\ty = /\\\\192.0.2.1/nada\n").as_deref(), Some("x.y"));
        assert_eq!(chave_suspeita("[x]\n\ty = \"\\\\/h\"\n").as_deref(), Some("x.y"));
        assert_eq!(chave_suspeita("[x]\n\ty = File:C:/r\n").as_deref(), Some("x.y"));
        assert_eq!(chave_suspeita("[x]\n\ty = a ; //h\n"), None);

        assert_eq!(decodificar(" \"/\"/h ; c"), "//h ");
        assert_eq!(decodificar("\\\\\\\\h"), "\\\\h");
        assert_eq!(decodificar("\"a;b\" # c"), "a;b ");
        for v in ["//h", "\\\\h", "/\\h", "\\/h", "\\??\\UNC\\h", "/?/h", "  //h", "file:x", "FILE://h", "File:"] {
            assert!(valor_de_rede(v), "{v}");
        }
        for v in ["C:/r", "/r", "\\r", "../r", "https://h/r", "fil", "a//b", ""] {
            assert!(!valor_de_rede(v), "{v}");
        }

        let z = |v: &[&str]| v.iter().map(|k| format!("{k}\0")).collect::<String>();
        let lista = z(&["core.bare\nfalse", "core.logallrefupdates", "remote.origin.url\nC:/r.git", "user.name\nfile"]);
        assert_eq!(arriscada_na_config(&lista), None);
        let mais = |k: &str| arriscada_na_config(&format!("{lista}{}", z(&[k])));
        assert_eq!(mais("filter.x.clean\ncalc").as_deref(), Some("filter.x.clean"));
        assert_eq!(mais("core.fsmonitor\nx").as_deref(), Some("core.fsmonitor"));
        assert_eq!(mais("includeif.gitdir:c:/x/.path\ny").as_deref(), Some("includeif.gitdir:c:/x/.path"));
        assert_eq!(mais("mailmap.blob\nHEAD:m").as_deref(), Some("mailmap.blob"));
        assert_eq!(mais("remote.o.url\n\\\\host\\share").as_deref(), Some("remote.o.url"));
        assert_eq!(mais("x.y\n/\\192.0.2.1/nada").as_deref(), Some("x.y"));
        assert_eq!(mais("x.y\nfile:host").as_deref(), Some("x.y"));

        let d = tempfile::tempdir().unwrap();
        let principal = d.path().join("proj");
        repo(&principal);
        std::fs::write(principal.join(".git").join("config"), "[core]\n\tbare = false\n").unwrap();
        assert_eq!(config_suspeita_nos_arquivos(&principal), None);
        let wt = d.path().join("wt");
        worktree(&principal, "a", &wt, false);
        std::fs::write(principal.join(".git").join("worktrees").join("a").join("commondir"), "../..\n").unwrap();
        assert_eq!(config_suspeita_nos_arquivos(&wt), None);
        std::fs::write(principal.join(".git").join("config"), "[filter \"x\"]\n\tsmudge = calc\n").unwrap();
        assert_eq!(config_suspeita_nos_arquivos(&wt).as_deref(), Some("filter.x.smudge"));
        assert_eq!(config_suspeita_nos_arquivos(&principal).as_deref(), Some("filter.x.smudge"));
        std::fs::write(principal.join(".git").join("config"), "").unwrap();
        std::fs::write(principal.join(".git").join("worktrees").join("a").join("config.worktree"), "[gpg]\nprogram=x\n").unwrap();
        assert_eq!(config_suspeita_nos_arquivos(&wt).as_deref(), Some("gpg.program"));
        assert_eq!(config_suspeita_nos_arquivos(&principal).as_deref(), Some("gpg.program"));
    }
}
