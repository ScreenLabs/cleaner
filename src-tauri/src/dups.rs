use crate::progresso::{Progresso, marcar};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::os::windows::io::AsRawHandle;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};

const REPARSE_POINT: u32 = 0x400;
const DIRECTORY: u32 = 0x10;
const OFFLINE: u32 = 0x1000;
const RECALL_ON_DATA_ACCESS: u32 = 0x400000;
const PARTIAL: usize = 64 * 1024;
const SKIP_DIRS: [&str; 7] = ["node_modules", ".git", "build", "target", ".gradle", "out", "dist"];
const BULK_EXTS: [&str; 3] = ["jar", "mca", "class"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DupFile {
    pub caminho: PathBuf,
    pub modificado: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DupGroup {
    pub bytes: u64,
    pub arquivos: Vec<DupFile>,
    pub manter: usize,
}

fn is_reparse(p: &Path) -> bool {
    std::fs::symlink_metadata(p).map(|m| m.file_attributes() & REPARSE_POINT != 0).unwrap_or(true)
}

fn link_count(p: &Path) -> u32 {
    let Ok(f) = File::open(p) else { return 1 };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let ok = unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut info) };
    if ok.is_ok() { info.nNumberOfLinks } else { 1 }
}

pub const FASE_LISTANDO: u64 = 1;
pub const FASE_TAMANHOS: u64 = 2;
pub const FASE_CONTEUDO: u64 = 3;

fn collect(
    roots: &[PathBuf],
    min_bytes: u64,
    cancel: &AtomicBool,
    lidos: &AtomicU64,
    fases: Option<&Progresso>,
) -> HashMap<u64, Vec<PathBuf>> {
    marcar(fases, |f| f.etapa(FASE_LISTANDO, 0));
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    let mut stack: Vec<PathBuf> = roots.iter().filter(|r| !is_reparse(r)).cloned().collect();
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return HashMap::new();
        }
        let Ok(read) = std::fs::read_dir(&dir) else { continue };
        for entry in read.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            let a = meta.file_attributes();
            if a & REPARSE_POINT != 0 {
                continue;
            }
            if a & DIRECTORY != 0 {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push(path);
                }
                continue;
            }
            if a & (OFFLINE | RECALL_ON_DATA_ACCESS) != 0 {
                continue;
            }
            lidos.fetch_add(1, Ordering::Relaxed);
            let len = meta.len();
            if len == 0 || len < min_bytes {
                continue;
            }
            by_size.entry(len).or_default().push(path);
        }
    }
    marcar(fases, |f| f.etapa(FASE_TAMANHOS, by_size.len() as u64));
    by_size.retain(|_, v| {
        marcar(fases, |f| f.item());
        v.sort_by_key(|p| p.to_string_lossy().to_lowercase());
        v.dedup_by_key(|p| p.to_string_lossy().to_lowercase());
        if v.len() < 2 {
            return false;
        }
        v.retain(|p| link_count(p) <= 1);
        v.len() >= 2
    });
    by_size
}

fn hash_file(path: &Path, limit: Option<usize>, cancel: &AtomicBool) -> Option<[u8; 32]> {
    let mut f = File::open(path).ok()?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut left = limit.unwrap_or(usize::MAX);
    while left > 0 {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let want = buf.len().min(left);
        let n = f.read(&mut buf[..want]).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        left -= n;
    }
    Some(*h.finalize().as_bytes())
}

fn split_by_hash(paths: Vec<PathBuf>, limit: Option<usize>, cancel: &AtomicBool, fases: Option<&Progresso>) -> Vec<Vec<PathBuf>> {
    let mut m: HashMap<[u8; 32], Vec<PathBuf>> = HashMap::new();
    for p in paths {
        if cancel.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let h = hash_file(&p, limit, cancel);
        marcar(fases, |f| f.item());
        if let Some(h) = h {
            m.entry(h).or_default().push(p);
        }
    }
    m.into_values().filter(|v| v.len() > 1).collect()
}

fn dup_file(p: PathBuf) -> Option<DupFile> {
    let modified = std::fs::metadata(&p).ok()?.modified().ok()?;
    Some(DupFile { caminho: p, modificado: modified.into() })
}

pub fn find(roots: &[PathBuf], min_bytes: u64, cancel: &AtomicBool) -> Vec<DupGroup> {
    find_counting(roots, min_bytes, cancel, &AtomicU64::new(0), None)
}

pub fn find_counting(
    roots: &[PathBuf],
    min_bytes: u64,
    cancel: &AtomicBool,
    lidos: &AtomicU64,
    fases: Option<&Progresso>,
) -> Vec<DupGroup> {
    let mut groups = Vec::new();
    let candidatos = collect(roots, min_bytes, cancel, lidos, fases);
    let total: usize = candidatos.values().map(|v| v.len()).sum();
    marcar(fases, |f| f.etapa(FASE_CONTEUDO, total as u64));
    for (size, paths) in candidatos {
        if paths.len() < 2 {
            continue;
        }
        for partial in split_by_hash(paths, Some(PARTIAL), cancel, fases) {
            let full = if size <= PARTIAL as u64 {
                vec![partial]
            } else {
                split_by_hash(partial, None, cancel, None)
            };
            for same in full {
                let mut arquivos: Vec<DupFile> = same.into_iter().filter_map(dup_file).collect();
                if arquivos.len() < 2 {
                    continue;
                }
                arquivos.sort_by(|a, b| a.caminho.cmp(&b.caminho));
                let manter = default_keep(&arquivos);
                groups.push(DupGroup { bytes: size, arquivos, manter });
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return Vec::new();
        }
    }
    groups.sort_by(|a, b| {
        let wa = a.bytes * (a.arquivos.len() as u64 - 1);
        let wb = b.bytes * (b.arquivos.len() as u64 - 1);
        wb.cmp(&wa).then_with(|| a.arquivos[0].caminho.cmp(&b.arquivos[0].caminho))
    });
    groups
}

pub fn default_keep(files: &[DupFile]) -> usize {
    files
        .iter()
        .enumerate()
        .min_by_key(|(_, f)| (f.caminho.as_os_str().len(), f.modificado))
        .map(|(i, _)| i)
        .unwrap_or(0)
}

pub fn is_bulk_ext(p: &Path) -> bool {
    p.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .is_some_and(|e| BULK_EXTS.contains(&e.as_str()))
}

pub fn delete_to_recycle(paths: &[PathBuf]) -> Result<u64, String> {
    let mut sizes = Vec::with_capacity(paths.len());
    for p in paths {
        let meta = std::fs::symlink_metadata(p).map_err(|_| format!("não existe: {}", p.display()))?;
        if meta.is_dir() || meta.file_attributes() & (DIRECTORY | REPARSE_POINT) != 0 {
            return Err(format!("é uma pasta ou atalho, não foi apagado nada: {}", p.display()));
        }
        sizes.push(meta.len());
    }
    let mut total = 0u64;
    for (i, p) in paths.iter().enumerate() {
        trash::delete(p).map_err(|e| {
            format!("falhou em {} ({e}); {} de {} já foram para a Lixeira", p.display(), i, paths.len())
        })?;
        total += sizes[i];
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::Ordering;

    fn root() -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("Usuário");
        fs::create_dir_all(&r).unwrap();
        (t, r)
    }

    fn put(p: &Path, data: &[u8]) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, data).unwrap();
    }

    fn no_cancel() -> AtomicBool {
        AtomicBool::new(false)
    }

    fn file(path: &str, secs: i64) -> DupFile {
        DupFile {
            caminho: PathBuf::from(path),
            modificado: DateTime::from_timestamp(secs, 0).unwrap(),
        }
    }

    #[test]
    fn finds_identical_content_different_names() {
        let (_t, r) = root();
        let data = vec![7u8; 200_000];
        put(&r.join("a").join("one.bin"), &data);
        put(&r.join("b").join("two.txt"), &data);
        put(&r.join("c").join("other.bin"), &vec![8u8; 200_000]);
        let g = find(&[r.clone()], 1, &no_cancel());
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].bytes, 200_000);
        assert_eq!(g[0].arquivos.len(), 2);
        assert!(g[0].manter < 2);
    }

    #[test]
    fn fases_terminam_no_conteudo_com_todos_os_candidatos() {
        let (_d, r) = root();
        put(&r.join("a.bin"), &[1u8; 4096]);
        put(&r.join("b.bin"), &[1u8; 4096]);
        put(&r.join("c.bin"), &[2u8; 4096]);
        put(&r.join("d.bin"), &[3u8; 10]);
        let fases = Progresso::default();
        let lidos = AtomicU64::new(0);
        let g = find_counting(&[r.clone()], 1, &no_cancel(), &lidos, Some(&fases));
        assert_eq!(g.len(), 1);
        assert_eq!(lidos.load(Ordering::Relaxed), 4);
        let f = fases.ler();
        assert_eq!(f.etapa, FASE_CONTEUDO);
        assert_eq!(f.total, 3);
        assert_eq!(f.feitos, 3);
    }

    #[test]
    fn same_size_different_content_not_grouped() {
        let (_t, r) = root();
        let mut a = vec![1u8; 200_000];
        let b = a.clone();
        a[150_000] = 2;
        put(&r.join("a.bin"), &a);
        put(&r.join("b.bin"), &b);
        let mut c = vec![1u8; 200_000];
        c[10] = 9;
        put(&r.join("c.bin"), &c);
        assert!(find(&[r], 1, &no_cancel()).is_empty());
    }

    #[test]
    fn skips_node_modules() {
        let (_t, r) = root();
        let data = vec![3u8; 5000];
        put(&r.join("node_modules").join("x").join("a.js"), &data);
        put(&r.join("proj").join("b.js"), &data);
        assert!(find(&[r.clone()], 1, &no_cancel()).is_empty());
        put(&r.join("proj2").join("c.js"), &data);
        assert_eq!(find(&[r], 1, &no_cancel()).len(), 1);
    }

    #[test]
    fn min_bytes_filters() {
        let (_t, r) = root();
        put(&r.join("a.bin"), &vec![1u8; 1000]);
        put(&r.join("b.bin"), &vec![1u8; 1000]);
        assert_eq!(find(&[r.clone()], 1000, &no_cancel()).len(), 1);
        assert!(find(&[r], 1001, &no_cancel()).is_empty());
    }

    #[test]
    fn default_keep_shortest_then_oldest() {
        let f = vec![file("C:\\a\\bbbb\\x.bin", 10), file("C:\\a\\x.bin", 50), file("C:\\a\\y.bin", 20)];
        assert_eq!(default_keep(&f), 2);
        let g = vec![file("C:\\z\\x.bin", 50), file("C:\\a\\x.bin", 10)];
        assert_eq!(default_keep(&g), 1);
    }

    #[test]
    fn bulk_ext_true_for_jar_false_for_png() {
        assert!(is_bulk_ext(Path::new("C:\\m\\lib.JAR")));
        assert!(is_bulk_ext(Path::new("r.0.0.mca")));
        assert!(is_bulk_ext(Path::new("C:\\b\\Main.class")));
        for pessoal in ["a.bin", "x.dll", "y.pak", "z.cache"] {
            assert!(!is_bulk_ext(Path::new(pessoal)), "{pessoal}");
        }
        assert!(!is_bulk_ext(Path::new("C:\\fotos\\a.png")));
        assert!(!is_bulk_ext(Path::new("semextensao")));
    }

    #[test]
    fn cancel_stops_early() {
        let (_t, r) = root();
        put(&r.join("a.bin"), &vec![1u8; 1000]);
        put(&r.join("b.bin"), &vec![1u8; 1000]);
        let c = AtomicBool::new(false);
        c.store(true, Ordering::Relaxed);
        assert!(find(&[r], 1, &c).is_empty());
    }

    #[test]
    fn delete_refuses_directories_and_missing_files() {
        let (_t, r) = root();
        let f = r.join("keep.txt");
        put(&f, b"abc");
        let d = r.join("pasta");
        fs::create_dir_all(&d).unwrap();
        assert!(delete_to_recycle(&[f.clone(), d]).is_err());
        assert!(f.exists());
        assert!(delete_to_recycle(&[f.clone(), r.join("nao-existe.txt")]).is_err());
        assert!(f.exists());
    }

    fn junction(link: &Path, target: &Path) {
        let ok = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        assert!(ok);
    }

    #[test]
    fn find_skips_junction() {
        let (_t, r) = root();
        let data = vec![5u8; 4000];
        put(&r.join("real").join("a.bin"), &data);
        junction(&r.join("link"), &r.join("real"));
        assert!(find(&[r.clone()], 1, &no_cancel()).is_empty());
        assert!(find(&[r.join("link")], 1, &no_cancel()).is_empty());
    }

    #[test]
    fn find_skips_hardlinks() {
        let (_t, r) = root();
        put(&r.join("a.bin"), &vec![5u8; 4000]);
        fs::hard_link(r.join("a.bin"), r.join("b.bin")).unwrap();
        assert!(find(&[r.clone()], 1, &no_cancel()).is_empty());
        put(&r.join("c.bin"), &vec![5u8; 4000]);
        assert!(find(&[r], 1, &no_cancel()).is_empty());
    }

    #[test]
    fn find_overlapping_roots_do_not_self_match() {
        let (_t, r) = root();
        put(&r.join("a.bin"), &vec![5u8; 4000]);
        assert!(find(&[r.clone(), r.join("a.bin").parent().unwrap().to_path_buf()], 1, &no_cancel()).is_empty());
    }

    #[test]
    fn delete_rejects_junction_to_dir() {
        let (_t, r) = root();
        put(&r.join("real").join("a.bin"), b"x");
        let l = r.join("link");
        junction(&l, &r.join("real"));
        assert!(delete_to_recycle(&[l]).is_err());
        assert!(r.join("real").join("a.bin").exists());
    }

    #[test]
    fn delete_goes_to_recycle_bin() {
        let (_t, r) = root();
        let name = format!("cleaner-teste-{}-{}.txt", std::process::id(), Utc::now().timestamp_nanos_opt().unwrap());
        let f = r.join(&name);
        put(&f, b"conteudo de teste");
        let bytes = delete_to_recycle(&[f.clone()]).unwrap();
        assert_eq!(bytes, 17);
        assert!(!f.exists());
        let items = trash::os_limited::list().unwrap();
        let hit: Vec<_> = items.into_iter().filter(|i| i.name.to_string_lossy() == name).collect();
        assert_eq!(hit.len(), 1);
        trash::os_limited::purge_all(hit).unwrap();
    }
}
