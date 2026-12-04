//! Verbose engine tracing (port of `internal/vlog`): prints only when `ADAM_ENGINE_DEBUG` is set.

use std::sync::OnceLock;

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("ADAM_ENGINE_DEBUG").is_some_and(|v| !v.is_empty()))
}

/// Logs to stderr when verbose tracing is enabled; use through `vlog!`.
pub fn log(args: std::fmt::Arguments<'_>) {
    if enabled() {
        eprintln!("{args}");
    }
}

/// `vlog!("fmt", args..)` like Go's `vlog.Printf`.
#[macro_export]
macro_rules! vlog {
    ($($arg:tt)*) => { $crate::vlog::log(format_args!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    #[test]
    fn macro_compiles_and_does_not_panic() {
        crate::vlog!("value {}", 1);
    }
}
