#![windows_subsystem = "windows"]

fn main() {
    let result = if std::env::args_os().skip(1).eq(["--check"]) {
        rust_ime::check_dictionary_broker()
    } else if std::env::args_os().len() == 1 {
        rust_ime::run_dictionary_broker()
    } else {
        Err("無效的啟動參數".into())
    };
    if let Err(error) = result {
        eprintln!("字庫服務：{error}");
        std::process::exit(1);
    }
}
