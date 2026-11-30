//! `ShutdownSignals`: Ctrl+C, Ctrl+Break, SIGINT, SIGTERM and SIGQUIT end a long running command cleanly. The first
//! one cancels `stop` and the command ends by itself; a second one ends the process at once.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio_util::sync::CancellationToken;

/// Listens for the signals until the process ends.
pub fn watch(stop: CancellationToken) {
    let requested = Arc::new(AtomicBool::new(false));
    let request = move |signal: &'static str| {
        if requested.swap(true, Ordering::SeqCst) {
            tracing::warn!("{signal} again: ending at once");
            std::process::exit(130);
        }
        tracing::info!("{signal}: stopping (once more ends at once)");
        stop.cancel();
    };
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        for (kind, name) in
            [(SignalKind::interrupt(), "SIGINT"), (SignalKind::terminate(), "SIGTERM"), (SignalKind::quit(), "SIGQUIT")]
        {
            let request = request.clone();
            match signal(kind) {
                Ok(mut stream) => {
                    tokio::spawn(async move {
                        while stream.recv().await.is_some() {
                            request(name);
                        }
                    });
                }
                Err(e) => tracing::debug!("{name} can not be watched: {e}"),
            }
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows::{ctrl_break, ctrl_c};
        match ctrl_c() {
            Ok(mut stream) => {
                let request = request.clone();
                tokio::spawn(async move {
                    while stream.recv().await.is_some() {
                        request("CtrlC");
                    }
                });
            }
            Err(e) => tracing::debug!("Ctrl+C can not be watched: {e}"),
        }
        match ctrl_break() {
            Ok(mut stream) => {
                tokio::spawn(async move {
                    while stream.recv().await.is_some() {
                        request("CtrlBreak");
                    }
                });
            }
            Err(e) => tracing::debug!("Ctrl+Break can not be watched: {e}"),
        }
    }
}
