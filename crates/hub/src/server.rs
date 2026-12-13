use crate::{HubError, HubState, TRACE_INDEX_INTERVAL, router, store_err};

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            let _ = sig.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
}

pub async fn serve_with_shutdown<F>(
    listener: tokio::net::TcpListener,
    state: HubState,
    shutdown: F,
) -> Result<(), HubError>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown)
        .await
        .map_err(store_err)
}

pub fn serve(state: HubState) -> Result<(), HubError> {
    let addr = state.bind_addr();
    state.watch_config();
    state.spawn_trace_indexer(TRACE_INDEX_INTERVAL);
    let runtime = tokio::runtime::Runtime::new().map_err(store_err)?;
    runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind(&addr)
            .await
            .map_err(|e| HubError::Store(format!("failed to bind {addr}: {e}")))?;
        serve_with_shutdown(listener, state, shutdown_signal()).await
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use crate::{AuditWriter, SystemClock};

    fn audit() -> AuditWriter {
        Arc::new(Mutex::new(Vec::<u8>::new()))
    }

    #[test]
    fn serve_binds_the_configured_address_and_reports_bind_failures() {
        let dir = tempfile::TempDir::new().unwrap();
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = taken.local_addr().unwrap().to_string();
        let config_path = dir.path().join("config.json");
        std::fs::write(
            &config_path,
            json!({ "hub": { "server": { "url": format!("http://{addr}") } } }).to_string(),
        )
        .unwrap();
        let state = HubState::open(
            &dir.path().join("tokonomi.sqlite"),
            Arc::new(SystemClock),
            audit(),
        )
        .unwrap()
        .with_config(&config_path)
        .unwrap();
        assert_eq!(state.bind_addr(), addr);
        let err = serve(state).unwrap_err().to_string();
        assert!(err.contains(&addr), "{err}");
    }
}
