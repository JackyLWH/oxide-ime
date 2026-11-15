//! Windows TSF 原型。

#[cfg(not(all(windows, target_arch = "x86_64")))]
compile_error!("此原型只支援 x64 Windows。");
