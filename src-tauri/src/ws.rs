//! WebSocket presence task: connects to one server, authenticates with the
//! `hello` handshake, pushes that server's queued game events, heartbeats every
//! 30 s and reconnects with exponential backoff + jitter.
//!
//! Protocol: https://github.com/knightsofeternity/kfire-protocol/blob/main/websocket-events.md
//!
//! Design notes:
//! - One task per linked server (keyed by `server_id`); they share one scanner.
//! - Every scanner event goes through the SQLite queue first (see lib.rs);
//!   this task drains its own server's queue whenever connected. Offline
//!   resilience falls out naturally: no connection, no drain, events wait.
//! - This task owns its server's token refresh. The only other place that
//!   spends a refresh token is `wow::raids`, after a 401 from the guild site;
//!   both go through `api::REFRESH_LOCK`, so the single-use rotation is
//!   never raced.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::{mpsc::UnboundedSender, watch, Notify};
use tokio_tungstenite::tungstenite::Message;

use crate::api::ApiClient;
use crate::db::{Db, PendingEvent};
use crate::scanner::ScannerState;

const PROTOCOL_VERSION: u64 = 1;
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
const HELLO_ACK_TIMEOUT: Duration = Duration::from_secs(10);
/// Refresh the games catalog when older than this, even if the server never
/// said it changed (a server older than catalog versions).
const CATALOG_MAX_AGE: Duration = Duration::from_secs(24 * 3600);
/// After a `catalog_changed` notice, download within this window, at a random
/// moment: the whole guild must not fetch 2 MB at the same second.
const CATALOG_CHANGED_SPREAD_MS: u64 = 60_000;

/// Updates surfaced to the UI layer (lib.rs forwards them as Tauri events).
/// Each update is attributed to the server it came from.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Notification {
    Status {
        server_id: String,
        status: String,
        detail: String,
    },
    Presence {
        server_id: String,
        update: serde_json::Value,
    },
}

pub struct WsTask {
    pub server_id: String,
    pub db: Arc<Db>,
    pub scanner: Arc<ScannerState>,
    /// Woken whenever the scanner queued a new event (for any server).
    pub queue_notify: Arc<Notify>,
    /// Status / presence notifications for the UI.
    pub notifications: UnboundedSender<Notification>,
    /// Latest access token per server, shared so unlink can revoke server-side.
    pub access_tokens: Arc<Mutex<HashMap<String, String>>>,
    /// Flips to true when this server's session ends (unlink).
    pub shutdown: watch::Receiver<bool>,
    /// Le dernier état de match en direct, à diffuser si la connexion est là.
    ///
    /// Un `watch` et non la file locale : le direct n'est JAMAIS mis en file ni
    /// rejoué. Sans connexion, l'état est perdu, et le suivant le remplace.
    pub live: watch::Receiver<Option<String>>,
}

impl WsTask {
    fn status(&self, status: &str, detail: &str) {
        let _ = self.notifications.send(Notification::Status {
            server_id: self.server_id.clone(),
            status: status.into(),
            detail: detail.into(),
        });
    }

    fn shutting_down(&self) -> bool {
        *self.shutdown.borrow()
    }

    /// Runs until unlink or until the refresh token is rejected.
    pub async fn run(mut self) {
        let Some(server) = self.db.get_server(&self.server_id) else {
            self.status("logged_out", "no server configured");
            return;
        };
        let api = ApiClient::new(&server.url);
        let device_id = self.db.device_id();
        let mut attempt: u32 = 0;

        loop {
            if self.shutting_down() {
                return;
            }
            self.status("connecting", "");

            // --- fresh access token (refresh rotation) ----------------------
            // Under the shared rotation lock: the raids module may refresh
            // too (after a 401), and a refresh token is single-use.
            let refreshed = {
                let _rotation = crate::api::REFRESH_LOCK.lock().await;
                let Some(server) = self.db.get_server(&self.server_id) else {
                    self.status("logged_out", "");
                    return;
                };
                let r = api.refresh(&server.refresh_token, &device_id).await;
                if let Ok(tokens) = &r {
                    self.db
                        .update_server_refresh(&self.server_id, &tokens.refresh_token);
                    self.access_tokens
                        .lock()
                        .unwrap()
                        .insert(self.server_id.clone(), tokens.access_token.clone());
                }
                r
            };
            let access = match refreshed {
                Ok(tokens) => tokens.access_token,
                Err(e) if e.is_definitive_rejection() => {
                    // The refresh token is dead (revoked, expired, rotated
                    // elsewhere): unlink this server, keeping its address.
                    log::warn!("ws[{}]: refresh rejected, unlinking: {e:?}", self.server_id);
                    self.db.forget_rejected_server(&self.server_id);
                    self.status("logged_out", "session expired, please link again");
                    return;
                }
                Err(e) => {
                    // Anything else is transient: the network, or a server that
                    // is restarting (a proxy 502 during a redeploy). Unlinking
                    // here used to wipe the member's setup on every deploy.
                    log::warn!("ws[{}]: refresh failed, will retry: {e:?}", self.server_id);
                    self.status("disconnected", &format!("server unreachable: {e}"));
                    attempt += 1;
                    if self.backoff(attempt).await {
                        return;
                    }
                    continue;
                }
            };

            // --- connect + serve -------------------------------------------
            let reason = match self.serve(&api, &access, &device_id).await {
                ServeEnd::Shutdown => return,
                ServeEnd::ConnectFailed(e) => {
                    log::warn!("ws[{}]: connect failed: {e}", self.server_id);
                    attempt += 1;
                    e
                }
                ServeEnd::Dropped(e) => {
                    log::warn!("ws[{}]: connection dropped: {e}", self.server_id);
                    attempt = 0; // we did connect: restart backoff from small
                    e
                }
            };
            self.status("disconnected", &reconnect_detail(&reason));
            if self.backoff(attempt.max(1)).await {
                return;
            }
        }
    }

    /// Sleeps `min(2^attempt s + jitter, 60 s)`. Returns true on shutdown.
    async fn backoff(&mut self, attempt: u32) -> bool {
        let base = 2u64.saturating_pow(attempt.min(6));
        let jitter = rand::rng().random_range(0..1000);
        let delay = Duration::from_millis((base * 1000 + jitter).min(60_000));
        log::info!("ws[{}]: retrying in {delay:?}", self.server_id);
        tokio::select! {
            _ = tokio::time::sleep(delay) => false,
            _ = self.shutdown.changed() => self.shutting_down(),
        }
    }

    async fn serve(&mut self, api: &ApiClient, access: &str, device_id: &str) -> ServeEnd {
        let url = api.ws_url();
        let (mut stream, _) = match tokio_tungstenite::connect_async(&url).await {
            Ok(ok) => ok,
            Err(e) => return ServeEnd::ConnectFailed(e.to_string()),
        };

        // --- hello handshake -------------------------------------------------
        let hello = envelope(
            "hello",
            json!({
                "protocol_version": PROTOCOL_VERSION,
                "access_token": access,
                "device_id": device_id,
                "client": format!("kfire-client/{} ({})", env!("CARGO_PKG_VERSION"), std::env::consts::OS),
            }),
        );
        if let Err(e) = stream.send(Message::Text(hello.into())).await {
            return ServeEnd::ConnectFailed(e.to_string());
        }

        // The catalog version the server announces (absent on older servers).
        let catalog_version = match tokio::time::timeout(HELLO_ACK_TIMEOUT, stream.next()).await {
            Ok(Some(Ok(Message::Text(txt)))) => {
                let env: Envelope = match serde_json::from_str(&txt) {
                    Ok(env) => env,
                    Err(e) => return ServeEnd::ConnectFailed(format!("bad hello_ack: {e}")),
                };
                if env.r#type != "hello_ack" {
                    return ServeEnd::ConnectFailed(format!("expected hello_ack, got {}", env.r#type));
                }
                catalog_version_of(&env.payload)
            }
            Ok(_) | Err(_) => return ServeEnd::ConnectFailed("no hello_ack".into()),
        };
        log::info!("ws[{}]: connected to {url}", self.server_id);
        self.status("connected", "");

        // --- apply the chosen presence status (online | invisible) -----------
        // Offline servers never get here (their session is not started), so the
        // effective status resolves to online or invisible.
        let server_override = self
            .db
            .get_server(&self.server_id)
            .map(|s| s.status_override)
            .unwrap_or_default();
        let global = self.db.get_setting("global_status").unwrap_or_default();
        let status = crate::status::effective_status(&global, &server_override);
        if let Err(e) = api.set_presence_status(access, &status).await {
            log::warn!("ws[{}]: set presence_status failed: {e}", self.server_id);
        }

        // --- catalog refresh (uses the still-fresh access token) -------------
        self.maybe_sync_catalog(api, access, catalog_version.as_deref()).await;

        // --- re-announce running games (server dedups open sessions) ---------
        for slug in self.scanner.running_for(&self.server_id) {
            let msg = envelope("game_started", json!({ "game_slug": slug }));
            if stream.send(Message::Text(msg.into())).await.is_err() {
                return ServeEnd::Dropped("send failed".into());
            }
        }
        // Anything queued while offline goes out now.
        if let Err(e) = self.drain_queue(&mut stream).await {
            return ServeEnd::Dropped(e);
        }

        // --- main loop --------------------------------------------------------
        let mut heartbeat = tokio::time::interval(HEARTBEAT_INTERVAL);
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // A catalog_changed notice waiting for its download moment.
        let mut catalog_due: Option<(tokio::time::Instant, String)> = None;

        loop {
            tokio::select! {
                _ = self.shutdown.changed() => {
                    if self.shutting_down() {
                        let _ = stream.close(None).await;
                        return ServeEnd::Shutdown;
                    }
                }
                _ = self.queue_notify.notified() => {
                    if let Err(e) = self.drain_queue(&mut stream).await {
                        return ServeEnd::Dropped(e);
                    }
                }
                _ = self.live.changed() => {
                    // borrow_and_update marque la valeur comme vue : sans cela
                    // la branche se redéclencherait aussitôt, en boucle.
                    let msg = self.live.borrow_and_update().clone();
                    if let Some(msg) = msg {
                        if stream.send(Message::Text(msg.into())).await.is_err() {
                            return ServeEnd::Dropped("live match send failed".into());
                        }
                    }
                }
                _ = async {
                    match &catalog_due {
                        Some((at, _)) => tokio::time::sleep_until(*at).await,
                        None => std::future::pending().await,
                    }
                } => {
                    if let Some((_, version)) = catalog_due.take() {
                        self.maybe_sync_catalog(api, access, Some(&version)).await;
                    }
                }
                _ = heartbeat.tick() => {
                    let msg = envelope("heartbeat", json!({}));
                    if stream.send(Message::Text(msg.into())).await.is_err() {
                        return ServeEnd::Dropped("heartbeat send failed".into());
                    }
                }
                incoming = stream.next() => {
                    match incoming {
                        Some(Ok(Message::Text(txt))) => {
                            if let Some(version) = self.handle_incoming(&txt) {
                                let wait = rand::rng().random_range(0..CATALOG_CHANGED_SPREAD_MS);
                                catalog_due = Some((
                                    tokio::time::Instant::now() + Duration::from_millis(wait),
                                    version,
                                ));
                            }
                        }
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                        Some(Ok(Message::Close(frame))) => {
                            return ServeEnd::Dropped(format!("server closed: {frame:?}"));
                        }
                        Some(Ok(_)) => {}
                        Some(Err(e)) => return ServeEnd::Dropped(e.to_string()),
                        None => return ServeEnd::Dropped("stream ended".into()),
                    }
                }
            }
        }
    }

    /// Handles a server message; returns the new catalog version when the
    /// server announced that the games catalog changed.
    fn handle_incoming(&self, txt: &str) -> Option<String> {
        let Ok(env) = serde_json::from_str::<Envelope>(txt) else {
            return None;
        };
        match env.r#type.as_str() {
            "presence_update" => {
                let _ = self.notifications.send(Notification::Presence {
                    server_id: self.server_id.clone(),
                    update: env.payload,
                });
            }
            "catalog_changed" => return catalog_version_of(&env.payload),
            "error" => log::warn!("ws[{}]: server error notice: {}", self.server_id, env.payload),
            // Unknown types ignored for forward compatibility.
            _ => {}
        }
        None
    }

    /// Sends every queued event for this server in order, deleting each once sent.
    async fn drain_queue(&self, stream: &mut WsStream) -> Result<(), String> {
        for ev in self.db.pending_events(&self.server_id) {
            stream
                .send(Message::Text(queued_message(&ev).into()))
                .await
                .map_err(|e| e.to_string())?;
            self.db.delete_event(ev.id);
        }
        Ok(())
    }

    /// Downloads this server's games catalog when missing, older than
    /// CATALOG_MAX_AGE, or of another version than the one the server announced.
    async fn maybe_sync_catalog(&self, api: &ApiClient, access: &str, server_version: Option<&str>) {
        let key = format!("games_synced_at:{}", self.server_id);
        let version_key = format!("games_version:{}", self.server_id);
        let outdated = catalog_outdated(server_version, self.db.get_setting(&version_key).as_deref());
        let stale = outdated || match self.db.get_setting(&key) {
            None => true,
            Some(ts) => chrono::DateTime::parse_from_rfc3339(&ts)
                .map(|t| {
                    chrono::Utc::now().signed_duration_since(t.with_timezone(&chrono::Utc))
                        > chrono::Duration::from_std(CATALOG_MAX_AGE).unwrap()
                })
                .unwrap_or(true),
        };
        // The username, for KFIRE Guilde's profile form: fetched with the catalog,
        // or once if this server never gave it.
        let user_key = format!("username:{}", self.server_id);
        if stale || self.db.get_setting(&user_key).is_none() {
            match api.fetch_username(access).await {
                Ok(u) => {
                    let changed = self.db.get_setting(&user_key).as_deref() != Some(u.as_str());
                    self.db.set_setting(&user_key, &u);
                    if changed {
                        let db = self.db.clone();
                        std::thread::spawn(move || crate::wow::sync(&db));
                    }
                }
                Err(e) => log::warn!("ws[{}]: username fetch failed: {e}", self.server_id),
            }
        }
        if !stale {
            return;
        }
        match api.fetch_games(access).await {
            Ok(games) => {
                if let Err(e) = self.db.replace_games(&self.server_id, &games) {
                    log::error!("ws[{}]: cache games: {e}", self.server_id);
                    return;
                }
                // Rebuild the shared index from every server's catalog.
                self.scanner.load_catalog(&self.db.load_games());
                self.scanner.reload_ignored(&self.db.list_ignored());
                self.db.set_setting(&key, &chrono::Utc::now().to_rfc3339());
                if let Some(v) = server_version {
                    self.db.set_setting(&version_key, v);
                }
                log::info!(
                    "ws[{}]: games catalog synced ({} games)",
                    self.server_id,
                    games.len()
                );
            }
            Err(e) => log::warn!("ws[{}]: games sync failed: {e}", self.server_id),
        }
    }
}

enum ServeEnd {
    /// Unlink requested: stop for good.
    Shutdown,
    /// Could not establish/authenticate: keep growing the backoff.
    ConnectFailed(String),
    /// Established connection dropped: reconnect quickly.
    Dropped(String),
}

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

#[derive(Deserialize)]
struct Envelope {
    r#type: String,
    #[serde(default)]
    payload: serde_json::Value,
}

/// The `catalog_version` of a hello_ack or catalog_changed payload.
fn catalog_version_of(payload: &serde_json::Value) -> Option<String> {
    payload
        .get("catalog_version")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

/// Whether the cached catalog differs from the one the server announces. A
/// server that announces nothing leaves the decision to the 24 h age rule.
fn catalog_outdated(server: Option<&str>, cached: Option<&str>) -> bool {
    matches!(server, Some(s) if cached != Some(s))
}

fn envelope(typ: &str, payload: serde_json::Value) -> String {
    json!({
        "type": typ,
        "ts": chrono::Utc::now().to_rfc3339(),
        "payload": payload,
    })
    .to_string()
}

/// Builds the message for one queued event.
///
/// An event that stored its own payload sends it verbatim. One that did not is
/// a session event, and keeps the exact payload this function has always built
/// for it: changing that shape would break starts and stops in production.
fn queued_message(ev: &PendingEvent) -> String {
    match ev.payload.as_deref() {
        Some(raw) => match serde_json::from_str::<serde_json::Value>(raw) {
            Ok(v) => envelope(&ev.event_type, v),
            // A payload we wrote ourselves and can no longer parse means a
            // corrupted row. Dropping it beats sending nonsense.
            Err(e) => {
                log::warn!("ws: unparsable queued payload for event {}: {e}", ev.id);
                envelope(&ev.event_type, json!({}))
            }
        },
        None => envelope(
            &ev.event_type,
            json!({ "game_slug": ev.game_slug, "started_at": ev.ts }),
        ),
    }
}

/// Builds the user-facing "disconnected" detail from the reason the connection
/// ended. An empty reason (e.g. a clean shutdown path) yields a bare
/// "reconnecting…"; otherwise the real cause is shown so a stuck client is
/// self-diagnosable instead of an opaque spinner.
fn reconnect_detail(reason: &str) -> String {
    if reason.is_empty() {
        "reconnecting…".to_string()
    } else {
        format!("reconnecting… ({reason})")
    }
}

#[cfg(test)]
mod tests {
    use super::reconnect_detail;
    use super::*;

    #[test]
    fn catalog_is_fetched_again_only_when_the_server_version_differs() {
        // New version announced: fetch.
        assert!(catalog_outdated(Some("abc"), Some("old")));
        // Never stored (first run of 0.10.2): fetch once.
        assert!(catalog_outdated(Some("abc"), None));
        // Same version: nothing to download.
        assert!(!catalog_outdated(Some("abc"), Some("abc")));
        // Older server, no version: the 24 h rule decides.
        assert!(!catalog_outdated(None, Some("abc")));
        assert!(!catalog_outdated(None, None));
    }

    #[test]
    fn catalog_version_is_read_from_hello_ack_and_catalog_changed() {
        let ack = serde_json::json!({"protocol_version": 1, "catalog_version": "0123456789abcdef"});
        assert_eq!(catalog_version_of(&ack).as_deref(), Some("0123456789abcdef"));
        assert_eq!(catalog_version_of(&serde_json::json!({"protocol_version": 1})), None);
        assert_eq!(catalog_version_of(&serde_json::json!({"catalog_version": ""})), None);
        assert_eq!(catalog_version_of(&serde_json::json!({"catalog_version": 3})), None);
    }

    #[test]
    fn reconnect_detail_includes_reason() {
        assert_eq!(
            reconnect_detail("no hello_ack"),
            "reconnecting… (no hello_ack)"
        );
    }

    #[test]
    fn reconnect_detail_empty_reason_is_bare() {
        assert_eq!(reconnect_detail(""), "reconnecting…");
    }

    #[test]
    fn session_events_keep_their_historical_payload() {
        let ev = PendingEvent {
            id: 1,
            event_type: "game_started".into(),
            game_slug: "subnautica".into(),
            ts: "2026-09-14T10:00:00Z".into(),
            payload: None,
        };
        let msg = queued_message(&ev);
        let v: serde_json::Value = serde_json::from_str(&msg).unwrap();
        assert_eq!(v["type"], "game_started");
        assert_eq!(v["payload"]["game_slug"], "subnautica");
        assert_eq!(v["payload"]["started_at"], "2026-09-14T10:00:00Z");
    }

    #[test]
    fn stored_payload_is_sent_verbatim() {
        let ev = PendingEvent {
            id: 2,
            event_type: "match_result".into(),
            game_slug: "hearthstone".into(),
            ts: "2026-09-14T10:00:00Z".into(),
            payload: Some(r#"{"game_slug":"hearthstone","mode":"battlegrounds"}"#.into()),
        };
        let msg = queued_message(&ev);
        let v: serde_json::Value = serde_json::from_str(&msg).unwrap();
        assert_eq!(v["type"], "match_result");
        assert_eq!(v["payload"]["mode"], "battlegrounds");
        assert!(v["payload"].get("started_at").is_none());
    }
}
