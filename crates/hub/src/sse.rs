use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::extract::State;
use axum::response::sse::{Event, Sse};
use futures_core::Stream;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc};
use tokio::time::MissedTickBehavior;
use ts_rs::TS;

use crate::HubState;
use crate::api::format_ts_us;

const STREAM_BROADCAST_CAPACITY: usize = 256;
const CLIENT_CHANNEL_CAPACITY: usize = 64;
pub(crate) const DEFAULT_SSE_PING_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HubStreamEvent {
    #[serde(rename = "type")]
    #[ts(type = r#""usage_updated" | "machine_heartbeat" | "config_changed" | "ping""#)]
    pub event_type: String,
    pub timestamp: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub machine_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub event_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub revision: Option<String>,
}

impl HubStreamEvent {
    pub(crate) fn usage_updated(timestamp: String, machine_id: String, event_count: u64) -> Self {
        Self {
            event_type: "usage_updated".to_owned(),
            timestamp,
            machine_id: Some(machine_id),
            event_count: Some(event_count),
            revision: None,
        }
    }

    pub(crate) fn machine_heartbeat(timestamp: String, machine_id: String) -> Self {
        Self {
            event_type: "machine_heartbeat".to_owned(),
            timestamp,
            machine_id: Some(machine_id),
            event_count: None,
            revision: None,
        }
    }

    pub(crate) fn config_changed(timestamp: String, revision: String) -> Self {
        Self {
            event_type: "config_changed".to_owned(),
            timestamp,
            machine_id: None,
            event_count: None,
            revision: Some(revision),
        }
    }

    pub(crate) fn ping(timestamp: String) -> Self {
        Self {
            event_type: "ping".to_owned(),
            timestamp,
            machine_id: None,
            event_count: None,
            revision: None,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct EventBroadcaster {
    tx: broadcast::Sender<HubStreamEvent>,
    closing: tokio::sync::watch::Sender<bool>,
}

impl EventBroadcaster {
    pub(crate) fn new() -> Self {
        let (tx, _) = broadcast::channel(STREAM_BROADCAST_CAPACITY);
        Self {
            tx,
            closing: tokio::sync::watch::channel(false).0,
        }
    }

    pub(crate) fn close_streams(&self) {
        self.closing.send_replace(true);
    }

    pub(crate) fn send(&self, event: HubStreamEvent) {
        let _ = self.tx.send(event);
    }

    pub(crate) fn refresh_usage(&self, now_us: i64, local_machine_id: &str) {
        self.send(HubStreamEvent::usage_updated(
            format_ts_us(now_us),
            local_machine_id.to_owned(),
            0,
        ));
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<HubStreamEvent> {
        self.tx.subscribe()
    }
}

pub(crate) struct HubEventStream {
    rx: mpsc::Receiver<HubStreamEvent>,
    state: HubState,
    session: String,
}

impl Stream for HubEventStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(item)) => {
                if !self
                    .state
                    .store
                    .browser_active(&self.session, self.state.clock.now_us())
                    .unwrap_or(false)
                {
                    return Poll::Ready(None);
                }
                let data = serde_json::to_string(&item).unwrap_or_else(|_| "{}".to_owned());
                let event = Event::default().event(item.event_type).data(data);
                Poll::Ready(Some(Ok(event)))
            }
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

pub(crate) async fn stream_route(
    State(state): State<HubState>,
    axum::Extension(current): axum::Extension<crate::browser::Current>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let mut bcast = state.events.subscribe();
    let mut closing = state.events.closing.subscribe();
    let clock = state.clock.clone();
    let ping_every = state.sse_ping_interval;
    let (tx, rx) = mpsc::channel(CLIENT_CHANNEL_CAPACITY);

    let store = state.store.clone();
    let session = current.0.clone();
    let forward = async move {
        // A separate CLI process can revoke access without an in-process event.
        let mut check = tokio::time::interval(Duration::from_millis(500));
        let mut ticker = tokio::time::interval(ping_every);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = tx.closed() => break,
                _ = check.tick() => {
                    if !store.browser_active(&session, clock.now_us()).unwrap_or(false) {
                        break;
                    }
                },
                _ = ticker.tick() => {
                    let ev = HubStreamEvent::ping(format_ts_us(clock.now_us()));
                    if tx.send(ev).await.is_err() {
                        break;
                    }
                }
                received = bcast.recv() => {
                    match received {
                        Ok(ev) => {
                            if tx.send(ev).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    };
    tokio::spawn(async move {
        tokio::select! {
            () = forward => {},
            _ = closing.wait_for(|closed| *closed) => {},
        }
    });

    Sse::new(HubEventStream {
        rx,
        state,
        session: current.0,
    })
}
