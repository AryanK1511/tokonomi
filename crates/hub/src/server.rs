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
    let events = state.events.clone();
    axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown.await;
        events.close_streams();
    })
    .await
    .map_err(store_err)
}

pub fn serve(state: HubState) -> Result<(), HubError> {
    run_server(state, || {}, shutdown_signal())
}

pub fn serve_with_startup(
    state: HubState,
    on_bound: impl FnOnce(),
    stop_requested: impl Fn() -> bool + Send + 'static,
) -> Result<(), HubError> {
    run_server(state, on_bound, async move {
        while !stop_requested() {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
}

fn run_server(
    state: HubState,
    on_bound: impl FnOnce(),
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<(), HubError> {
    let addr = state.bind_addr();
    let runtime = tokio::runtime::Runtime::new().map_err(store_err)?;
    runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind(&addr)
            .await
            .map_err(|e| HubError::Store(format!("failed to bind {addr}: {e}")))?;
        state.watch_config();
        state.spawn_trace_indexer(TRACE_INDEX_INTERVAL);
        on_bound();
        serve_with_shutdown(listener, state, shutdown).await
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
