use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

const CHAVE_RUN: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const NOME_ANTIGO: &str = "Vigia";
const EXE_ANTIGO: &str = r"c:\program files\vigia\vigia.exe";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn valor_reg(saida: &str, nome: &str) -> Option<String> {
    saida.lines().find_map(|linha| {
        let resto = linha.trim_start().strip_prefix(nome)?;
        if !resto.starts_with([' ', '\t']) {
            return None;
        }
        let resto = resto.trim_start();
        let depois = resto.strip_prefix("REG_EXPAND_SZ").or_else(|| resto.strip_prefix("REG_SZ"))?;
        Some(depois.trim().to_string())
    })
}

pub fn aponta_pro_vigia_antigo(valor: &str) -> bool {
    let v = valor.trim();
    let exe = match v.strip_prefix('"') {
        Some(r) => r.split('"').next().unwrap_or(""),
        None => v.split(" --").next().unwrap_or(v).trim(),
    };
    exe.to_lowercase() == EXE_ANTIGO
}

fn reg() -> PathBuf {
    crate::paths::sistema32("reg.exe")
}

pub fn remover() -> bool {
    let consulta = Command::new(reg()).args(["query", CHAVE_RUN, "/v", NOME_ANTIGO]).creation_flags(CREATE_NO_WINDOW).output();
    let Ok(saida) = consulta else { return false };
    if !saida.status.success() {
        return false;
    }
    let texto = String::from_utf8_lossy(&saida.stdout);
    let Some(valor) = valor_reg(&texto, NOME_ANTIGO) else { return false };
    if !aponta_pro_vigia_antigo(&valor) {
        crate::diag!("início com o Windows \"Vigia\" aponta para outro lugar, mantido: {valor}");
        return false;
    }
    let apagou = Command::new(reg())
        .args(["delete", CHAVE_RUN, "/v", NOME_ANTIGO, "/f"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .is_ok_and(|o| o.status.success());
    crate::diag!("início com o Windows do Vigia antigo removido: {apagou}");
    apagou
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_o_valor_da_saida_do_reg() {
        let saida = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\r\n    Vigia    REG_SZ    \"C:\\Program Files\\Vigia\\vigia.exe\"\r\n\r\n";
        assert_eq!(valor_reg(saida, "Vigia").as_deref(), Some("\"C:\\Program Files\\Vigia\\vigia.exe\""));
        assert_eq!(valor_reg("    VigiaX    REG_SZ    x", "Vigia"), None);
        assert_eq!(valor_reg("    Vigia    REG_EXPAND_SZ    %X%\\a.exe", "Vigia").as_deref(), Some("%X%\\a.exe"));
    }

    #[test]
    fn so_reconhece_o_exe_antigo_instalado() {
        assert!(aponta_pro_vigia_antigo("\"C:\\Program Files\\Vigia\\vigia.exe\""));
        assert!(aponta_pro_vigia_antigo("\"C:\\Program Files\\Vigia\\vigia.exe\" --minimized"));
        assert!(aponta_pro_vigia_antigo("C:\\Program Files\\Vigia\\Vigia.exe"));
        assert!(!aponta_pro_vigia_antigo("\"C:\\Users\\x\\vigia.exe\""));
        assert!(!aponta_pro_vigia_antigo("\"C:\\Program Files\\Vigia\\vigia.exe.bak\""));
        assert!(!aponta_pro_vigia_antigo(""));
    }
}
