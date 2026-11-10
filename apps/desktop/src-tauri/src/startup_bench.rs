//! Instrumentation for the separate startup-bench artifact only.

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use tauri::{plugin::TauriPlugin, Manager, Wry};

pub fn plugin(started: Instant) -> TauriPlugin<Wry> {
    let reported = AtomicBool::new(false);
    tauri::plugin::Builder::new("startup-bench")
        .js_init_script(include_str!("startup_bench.js"))
        .on_navigation(move |webview, url| {
            let local_origin = (url.scheme() == "tauri" && url.host_str() == Some("localhost"))
                || (matches!(url.scheme(), "http" | "https")
                    && url.host_str() == Some("tauri.localhost"));
            if webview.label() != "main"
                || !local_origin
                || url.path() != "/__seiri_startup_ready"
                || url.query().is_some()
                || url.fragment().is_some()
            {
                return true;
            }
            if !reported.swap(true, Ordering::SeqCst) {
                let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
                let mut output = io::stdout().lock();
                writeln!(
                    output,
                    "SEIRI_STARTUP_BENCH {{\"event\":\"ready\",\"main_to_ready_ms\":{elapsed_ms:.3}}}"
                )
                .expect("could not write startup benchmark marker");
                output.flush().expect("could not flush startup benchmark marker");
                webview.app_handle().exit(0);
            }
            // The marker is local instrumentation, never a document or network request.
            false
        })
        .build()
}
