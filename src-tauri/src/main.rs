// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--cli") {
        std::process::exit(cleaner_lib::controle::main_cli(&args[i + 1..]));
    }
    if args.iter().any(|a| a == "--tarefa") {
        std::process::exit(cleaner_lib::admin::main_tarefa(&args));
    }
    if !cleaner_lib::admin::deve_abrir_gui(&args, cleaner_lib::admin::processo_elevado()) {
        cleaner_lib::admin::avisar_elevado();
        std::process::exit(2);
    }
    cleaner_lib::run()
}
