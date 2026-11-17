#![windows_subsystem = "windows"]

fn main() {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let result = match args.as_slice() {
        [] => rust_ime::run_dictionary_broker(false),
        [arg] if arg == "--include-private" => rust_ime::run_dictionary_broker(true),
        [arg] if arg == "--check-base" => rust_ime::check_dictionary_broker(false),
        [arg] if arg == "--check-private" => rust_ime::check_dictionary_broker(true),
        _ => Err("無效的啟動參數".into()),
    };
    if let Err(error) = result {
        eprintln!("字庫服務：{error}");
        std::process::exit(1);
    }
}
