//! Verbose engine tracing (port of `internal/vlog`): prints only when `ADAM_ENGINE_DEBUG` is set.

use std::sync::OnceLock;

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("ADAM_ENGINE_DEBUG").is_some_and(|v| !v.is_empty()))
}

/// Logs to stderr when verbose tracing is enabled; use through `vlog!`.
pub fn log(args: std::fmt::Arguments<'_>) {
    write_if(enabled(), &mut std::io::stderr(), args);
}

/// The message and a line end on `out`, only when `on`.
fn write_if(on: bool, out: &mut dyn std::io::Write, args: std::fmt::Arguments<'_>) {
    if on {
        let _ = writeln!(out, "{args}");
    }
}

/// `vlog!("fmt", args..)` like Go's `vlog.Printf`.
#[macro_export]
macro_rules! vlog {
    ($($arg:tt)*) => { $crate::vlog::log(format_args!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    use super::write_if;

    #[test]
    fn macro_compiles_and_does_not_panic() {
        crate::vlog!("value {}", 1);
    }

    #[test]
    fn nothing_is_printed_unless_enabled() {
        let mut buf = Vec::new();
        write_if(false, &mut buf, format_args!("hidden {}", 1));
        assert!(
            buf.is_empty(),
            "printed while disabled: {:?}",
            String::from_utf8_lossy(&buf)
        );
    }

    #[test]
    fn the_message_is_formatted_when_enabled() {
        let mut buf = Vec::new();
        write_if(true, &mut buf, format_args!("track {} took {}ms", "abc", 42));
        assert_eq!(String::from_utf8_lossy(&buf), "track abc took 42ms\n");
    }
}
