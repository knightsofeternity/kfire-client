pub mod api;
pub mod autoupdate;
pub mod db;
pub mod hs;
pub mod lol;
pub mod rl;
pub mod scanner;
pub mod status;
pub mod update;
pub mod ws;
pub mod wow;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tauri::{
    menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu},
    tray::TrayIconBuilder,
    Emitter, Manager,
};
use tokio::sync::{mpsc, watch, Notify};

use crate::api::ApiClient;
use crate::db::Db;
use crate::scanner::ScannerState;
use crate::status::{aggregate_icon_state, composite_status_dot, effective_status, IconState};
use crate::ws::{Notification, WsTask};

/// Shared application state behind Tauri's state manager.
pub struct AppState {
    pub db: Arc<Db>,
    pub scanner: Arc<ScannerState>,
    /// Wakes the WS tasks when the scanner queued an event.
    pub queue_notify: Arc<Notify>,
    /// Latest access token per server (for best-effort server-side logout).
    pub access_tokens: Arc<Mutex<HashMap<String, String>>>,
    /// Last WS connection status seen per server (for the tray icon).
    pub conn_status: Arc<Mutex<HashMap<String, String>>>,
    /// Stop senders, one per running server session (keyed by server_id).
    sessions: Mutex<HashMap<String, watch::Sender<bool>>>,
    notifications: mpsc::UnboundedSender<Notification>,
    /// Scanner events channel, reused to push synthetic stops from the UI.
    events: mpsc::UnboundedSender<crate::scanner::GameEvent>,
    /// Le dernier état de match en direct, diffusé à toutes les connexions.
    pub live: watch::Sender<Option<String>>,
}

impl AppState {
    /// Starts (or restarts) the WebSocket session task for one server.
    fn start_session(&self, server_id: &str) {
        self.stop_session(server_id);
        let (stop_tx, stop_rx) = watch::channel(false);
        self.sessions
            .lock()
            .unwrap()
            .insert(server_id.to_string(), stop_tx);

        let task = WsTask {
            server_id: server_id.to_string(),
            db: self.db.clone(),
            scanner: self.scanner.clone(),
            queue_notify: self.queue_notify.clone(),
            notifications: self.notifications.clone(),
            access_tokens: self.access_tokens.clone(),
            shutdown: stop_rx,
            live: self.live.subscribe(),
        };
        tauri::async_runtime::spawn(task.run());
    }

    /// Starts a session for every linked server (honoring offline status).
    fn start_all(&self) {
        for s in self.db.list_servers() {
            self.apply_server_status(&s.id);
        }
    }

    fn stop_session(&self, server_id: &str) {
        if let Some(stop) = self.sessions.lock().unwrap().remove(server_id) {
            let _ = stop.send(true);
        }
        self.conn_status.lock().unwrap().remove(server_id);
    }

    /// Effective status for a server (its override, else the global status).
    fn effective_status(&self, server_id: &str) -> String {
        let global = self.db.get_setting("global_status").unwrap_or_default();
        let over = self
            .db
            .get_server(server_id)
            .map(|s| s.status_override)
            .unwrap_or_default();
        crate::status::effective_status(&global, &over)
    }

    /// Pushes a server's effective presence status to the server over REST,
    /// using its stored access token. Lets a status change take effect
    /// immediately even when the WS is already open, and persists `offline`
    /// server-side before the socket closes.
    fn push_presence_status(&self, server_id: &str) {
        let status = self.effective_status(server_id);
        let server = match self.db.get_server(server_id) {
            Some(s) => s,
            None => return,
        };
        let token = match self.access_tokens.lock().unwrap().get(server_id).cloned() {
            Some(t) => t,
            None => return,
        };
        let server_id = server_id.to_string();
        tauri::async_runtime::spawn(async move {
            let api = crate::api::ApiClient::new(&server.url);
            if let Err(e) = api.set_presence_status(&token, &status).await {
                log::warn!("push presence_status[{server_id}] failed: {e}");
            }
        });
    }

    /// (Re)starts or stops a server's session to match its effective status.
    /// Offline → stop; online/invisible → (re)start so the WS task re-applies
    /// the presence status on connect. Pushes the new status over REST first so
    /// the change takes effect immediately (and offline persists before close).
    fn apply_server_status(&self, server_id: &str) {
        self.push_presence_status(server_id);
        if self.effective_status(server_id) == "offline" {
            self.stop_session(server_id);
        } else {
            self.start_session(server_id);
        }
    }

    /// Pushes a synthetic stop for `slug` to every server that has it, reusing
    /// the scanner's events channel (so it goes through the same queue/WS path).
    fn emit_game_stopped(&self, slug: &str) {
        let now = chrono::Utc::now();
        for (server_id, slug) in self.scanner.servers_for_slug(slug) {
            let _ = self.events.send(crate::scanner::GameEvent {
                started: false,
                server_id,
                game_slug: slug,
                ts: now,
            });
        }
    }
}

// --- Tauri commands ---------------------------------------------------------

#[derive(serde::Serialize)]
pub struct UiServer {
    id: String,
    url: String,
    org_name: String,
    status_override: String,
}

#[derive(serde::Serialize)]
pub struct UiState {
    servers: Vec<UiServer>,
    global_status: String,
    logged_in: bool,
    games_count: i64,
    running: Vec<RunningGame>,
    ignored: Vec<IgnoredGame>,
    /// Address of the last link the server refused, to pre-fill the form.
    expired_server_url: Option<String>,
}

#[derive(serde::Serialize)]
pub struct RunningGame {
    slug: String,
    name: String,
}

#[derive(serde::Serialize)]
pub struct IgnoredGame {
    server_id: String,
    slug: String,
    name: String,
}

#[derive(serde::Serialize)]
pub struct LinkInfo {
    user_code: String,
    verification_url: String,
}

/// Starts browser-based device linking for an additional server: registers a
/// pairing, opens the browser to approve, and polls in the background until
/// tokens arrive (then links the server and starts its session).
#[tauri::command]
async fn start_link(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    server_url: String,
) -> Result<LinkInfo, String> {
    let api = ApiClient::new(&server_url);

    // Refuse linking the same server twice (additive pairing is per-server).
    if state.db.find_server_by_url(&api.base_url).is_some() {
        return Err("this server is already linked".into());
    }

    let device_id = state.db.device_id();
    let start = api
        .start_pairing(&device_id)
        .await
        .map_err(|e| e.to_string())?;

    // Open the browser so the user can approve on the web app.
    use tauri_plugin_opener::OpenerExt;
    if let Err(e) = app
        .opener()
        .open_url(start.verification_url.clone(), None::<&str>)
    {
        log::warn!("could not open browser: {e}");
    }

    let app2 = app.clone();
    let base = api.base_url.clone();
    let device_code = start.device_code.clone();
    let interval = start.interval.max(1);
    tauri::async_runtime::spawn(poll_until_linked(app2, base, device_code, interval));

    Ok(LinkInfo {
        user_code: start.user_code,
        verification_url: start.verification_url,
    })
}

/// Polls the pairing until the user approves it (or it fails), then links the
/// server and starts its presence session.
async fn poll_until_linked(
    app: tauri::AppHandle,
    base: String,
    device_code: String,
    interval: u64,
) {
    use tauri::Manager;

    // Clone the shared handles so we never hold a State borrow across awaits.
    let (db, scanner, access_tokens, notifications) = {
        let s = app.state::<AppState>();
        (
            s.db.clone(),
            s.scanner.clone(),
            s.access_tokens.clone(),
            s.notifications.clone(),
        )
    };
    let api = ApiClient::new(&base);

    loop {
        tokio::time::sleep(std::time::Duration::from_secs(interval)).await;
        let poll = match api.poll_pairing(&device_code).await {
            Ok(p) => p,
            Err(e) => {
                log::warn!("pairing poll error: {e}");
                continue;
            }
        };
        match poll.status.as_str() {
            "pending" => continue,
            "complete" => {
                if let (Some(access), Some(refresh)) = (poll.access_token, poll.refresh_token) {
                    // Label the server with its org name (best-effort).
                    let org = api
                        .fetch_config()
                        .await
                        .map(|c| c.org_name)
                        .unwrap_or_default();
                    let server_id = db.add_server(&api.base_url, &refresh, &org);
                    access_tokens
                        .lock()
                        .unwrap()
                        .insert(server_id.clone(), access.clone());

                    if let Ok(games) = api.fetch_games(&access).await {
                        if db.replace_games(&server_id, &games).is_ok() {
                            db.set_setting(
                                &format!("games_synced_at:{server_id}"),
                                &chrono::Utc::now().to_rfc3339(),
                            );
                            scanner.load_catalog(&db.load_games());
                            scanner.reload_ignored(&db.list_ignored());
                        }
                    }
                    app.state::<AppState>().start_session(&server_id);

                    // First successful link: launch at login by default,
                    // then whatever the member wants. The version is recorded
                    // here too, or the next start of this same version would
                    // check again and undo an "off" set outside the app.
                    ensure_autostart(&app, &db);
                    db.set_setting("last_run_version", env!("CARGO_PKG_VERSION"));
                }
                return;
            }
            _ => {
                let _ = notifications.send(Notification::Status {
                    server_id: String::new(),
                    status: "logged_out".into(),
                    detail: "linking was denied or expired - try again".into(),
                });
                return;
            }
        }
    }
}

/// Opens the folder holding KFIRE's log files, for a member to send them
/// when something goes wrong.
#[tauri::command]
fn open_logs(app: tauri::AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let dir = app.path().app_log_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    app.opener()
        .open_path(dir.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// Unlinks one server: stops its session, best-effort server-side token
/// revocation, and drops its local data.
#[tauri::command]
async fn unlink_server(state: tauri::State<'_, AppState>, server_id: String) -> Result<(), String> {
    state.stop_session(&server_id);

    let access = state.access_tokens.lock().unwrap().remove(&server_id);
    if let (Some(access), Some(server)) = (access, state.db.get_server(&server_id)) {
        let api = ApiClient::new(&server.url);
        if let Err(e) = api.logout(&access).await {
            log::warn!("unlink: server revocation failed: {e}");
        }
    }

    state.db.remove_server(&server_id);
    Ok(())
}

/// Whether the app is registered to launch at login.
#[tauri::command]
fn get_autostart(app: tauri::AppHandle) -> Result<bool, String> {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

/// Register/unregister the app to launch at login. The choice is remembered as
/// the member's wish (`autostart_wanted`), which startup keeps applying.
#[tauri::command]
fn set_autostart(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    use tauri_plugin_autostart::ManagerExt;
    let manager = app.autolaunch();
    let res = if enabled {
        manager.enable()
    } else {
        manager.disable()
    };
    res.map_err(|e| e.to_string())?;
    let wanted = if enabled { "1" } else { "0" };
    state.db.set_setting("autostart_wanted", wanted);
    Ok(())
}

/// What to do about launch at login, given the member's stored wish and
/// whether it is registered right now: (store the wish "1", enable it).
///
/// No wish yet means "on", once. A wish of "1" is re-applied when it went
/// missing: installing an update runs the old uninstaller, which removes the
/// registration. A wish of "0" is never touched. Called at the first link and
/// on the first start of a new version only.
fn autostart_action(stored_wanted: Option<&str>, enabled_now: bool) -> (bool, bool) {
    match stored_wanted {
        None => (true, !enabled_now),
        Some("1") => (false, !enabled_now),
        Some(_) => (false, false),
    }
}

/// Whether this start is the first one of a new version (or the very first).
///
/// Only then is launch at login checked at startup: an update removes it, but
/// on any other start a missing registration means the member turned it off
/// outside the app (Task Manager, the system settings, a deleted .desktop
/// file), and that choice must stand.
fn version_changed(last_run: Option<&str>, current: &str) -> bool {
    last_run != Some(current)
}

/// Keeps launch at login in line with the member's wish, see `autostart_action`.
fn ensure_autostart(app: &tauri::AppHandle, db: &Db) {
    use tauri_plugin_autostart::ManagerExt;
    let manager = app.autolaunch();
    let enabled_now = manager.is_enabled().unwrap_or(false);
    let stored = db.get_setting("autostart_wanted");
    let (store, enable) = autostart_action(stored.as_deref(), enabled_now);
    if store {
        db.set_setting("autostart_wanted", "1");
    }
    if enable {
        match manager.enable() {
            Ok(()) => log::info!("autostart: launch at login restored"),
            Err(e) => log::warn!("autostart: could not enable launch at login: {e}"),
        }
    }
}

#[tauri::command]
fn get_state(state: tauri::State<'_, AppState>) -> UiState {
    let servers = state
        .db
        .list_servers()
        .into_iter()
        .map(|s| UiServer {
            id: s.id,
            url: s.url,
            org_name: s.org_name,
            status_override: s.status_override,
        })
        .collect::<Vec<_>>();

    let running = state
        .scanner
        .running_games()
        .into_iter()
        .map(|(slug, name)| RunningGame { slug, name })
        .collect();

    let names = state.scanner.names.read().unwrap();
    let ignored = state
        .db
        .list_ignored()
        .into_iter()
        .map(|(server_id, slug)| IgnoredGame {
            name: names.get(&slug).cloned().unwrap_or_else(|| slug.clone()),
            server_id,
            slug,
        })
        .collect();
    drop(names);

    UiState {
        global_status: state
            .db
            .get_setting("global_status")
            .unwrap_or_else(|| "online".into()),
        logged_in: !servers.is_empty(),
        games_count: state.db.games_count(),
        servers,
        running,
        ignored,
        expired_server_url: state.db.expired_server_url(),
    }
}

/// Stops a currently-detected game: suppresses it until its process exits and
/// pushes a synthetic stop so every server sees it end now.
#[tauri::command]
fn stop_game(state: tauri::State<'_, AppState>, slug: String) {
    state.scanner.suppress_slug(&slug);
    state.emit_game_stopped(&slug);
}

/// Toggles a game on the persistent ignore list. When ignoring, also suppress
/// and stop it immediately so it disappears from the running set right away.
#[tauri::command]
fn ignore_game(state: tauri::State<'_, AppState>, slug: String, ignored: bool) {
    for (sid, s) in state.scanner.servers_for_slug(&slug) {
        if ignored {
            state.db.add_ignored(&sid, &s);
        } else {
            state.db.remove_ignored(&sid, &s);
        }
    }
    state.scanner.reload_ignored(&state.db.list_ignored());
    if ignored {
        state.scanner.suppress_slug(&slug);
        state.emit_game_stopped(&slug);
    }
}

/// What the member is asked to agree to, and the current state.
#[derive(serde::Serialize)]
pub struct HsStatus {
    /// False on Linux, where Hearthstone has no native client.
    supported: bool,
    enabled: bool,
    /// The exact file the client would write, shown before writing it.
    config_path: String,
    /// Its exact contents, shown before writing them.
    config_block: String,
    /// The install directory, when found.
    install_dir: Option<String>,
    /// The last match recorded, exactly as it was queued.
    last_match: Option<serde_json::Value>,
    /// Whether Hearthstone Deck Tracker's file exists on this machine.
    hdt_available: bool,
    /// Whether the member asked for the rating to be read from it.
    hdt_enabled: bool,
}

#[tauri::command]
fn hs_status(state: tauri::State<'_, AppState>) -> HsStatus {
    let path = crate::hs::config::log_config_path();
    HsStatus {
        supported: path.is_some(),
        enabled: state.db.get_setting("hs_enabled").as_deref() == Some("1"),
        config_path: path
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        config_block: crate::hs::config::POWER_BLOCK.trim_start().to_string(),
        install_dir: crate::hs::installed_dir(&state.db).map(|p| p.to_string_lossy().to_string()),
        last_match: state.db.last_match(crate::hs::SLUG),
        hdt_available: crate::hs::hdt::available(),
        hdt_enabled: state.db.get_setting("hs_hdt_rating").as_deref() == Some("1"),
    }
}

/// Writes or removes the game's log configuration, then remembers the choice.
///
/// An existing [Power] section, most likely another tracker's, is left alone by
/// with_power_block, so enabling is a no-op for a member who already logs.
#[tauri::command]
fn hs_set_enabled(state: tauri::State<'_, AppState>, enabled: bool) -> Result<(), String> {
    let path = crate::hs::config::log_config_path().ok_or("unsupported platform")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let current = std::fs::read_to_string(&path).unwrap_or_default();
    let next = if enabled {
        crate::hs::config::with_power_block(&current)
    } else {
        crate::hs::config::without_power_block(&current)
    };
    std::fs::write(&path, next).map_err(|e| e.to_string())?;
    state
        .db
        .set_setting("hs_enabled", if enabled { "1" } else { "0" });
    if !enabled {
        crate::hs::stop_watching();
    }
    Ok(())
}

/// Turns reading the Battlegrounds rating from HDT on or off.
#[tauri::command]
fn hs_set_hdt_rating(state: tauri::State<'_, AppState>, enabled: bool) {
    state
        .db
        .set_setting("hs_hdt_rating", if enabled { "1" } else { "0" });
}

/// Lets the member point at their install when detection failed.
#[tauri::command]
fn hs_set_install_dir(state: tauri::State<'_, AppState>, dir: String) {
    state.db.set_setting("hs_install_dir", &dir);
}

#[derive(serde::Serialize)]
struct RlStatus {
    /// Si le dossier d'installation est connu ; sans lui on ne peut rien écrire.
    supported: bool,
    enabled: bool,
    config_path: String,
    config_block: String,
    install_dir: Option<String>,
    /// Le pseudo Rocket League du membre. Il ne quitte jamais cette machine :
    /// il sert à retrouver sa ligne dans la feuille de match.
    player_name: String,
    /// Les pseudos vus au dernier match qui n'a correspondu à personne, s'il y
    /// en a eu un. Uniquement pour que le membre corrige son réglage lui-même.
    last_mismatch: String,
    /// Le dernier match enregistré, tel qu'il a été mis en file.
    last_match: Option<serde_json::Value>,
}

#[tauri::command]
fn rl_status(state: tauri::State<'_, AppState>) -> RlStatus {
    let dir = crate::rl::installed_dir(&state.db);
    RlStatus {
        supported: dir.is_some(),
        enabled: state.db.get_setting("rl_enabled").as_deref() == Some("1"),
        config_path: dir
            .as_ref()
            .map(|d| crate::rl::paths::config_path_in(&d.to_string_lossy()))
            .unwrap_or_default(),
        config_block: crate::rl::config::STATS_BLOCK.trim_start().to_string(),
        install_dir: dir.map(|p| p.to_string_lossy().to_string()),
        player_name: state.db.get_setting("rl_player_name").unwrap_or_default(),
        last_mismatch: state.db.get_setting("rl_last_mismatch").unwrap_or_default(),
        last_match: state.db.last_match(crate::rl::SLUG),
    }
}

/// Écrit ou retire la configuration de statistiques du jeu, puis retient le choix.
///
/// Une section déjà présente, très probablement celle d'un autre traqueur, est
/// laissée intacte par with_stats_block : activer est donc sans effet pour un
/// membre qui exporte déjà, et on lira SON port.
#[tauri::command]
fn rl_set_enabled(state: tauri::State<'_, AppState>, enabled: bool) -> Result<(), String> {
    let dir = crate::rl::installed_dir(&state.db)
        .ok_or("Rocket League install directory not found")?;
    let path = crate::rl::paths::config_path_in(&dir.to_string_lossy());
    if let Some(parent) = std::path::Path::new(&path).parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let current = std::fs::read_to_string(&path).unwrap_or_default();
    let next = if enabled {
        crate::rl::config::with_stats_block(&current)
    } else {
        crate::rl::config::without_stats_block(&current)
    };
    std::fs::write(&path, next).map_err(|e| e.to_string())?;
    state
        .db
        .set_setting("rl_enabled", if enabled { "1" } else { "0" });
    if !enabled {
        crate::rl::stop_watching();
    }
    Ok(())
}

/// Laisse le membre désigner son installation quand la détection a échoué.
#[tauri::command]
fn rl_set_install_dir(state: tauri::State<'_, AppState>, dir: String) {
    state.db.set_setting("rl_install_dir", &dir);
}

/// Le pseudo Rocket League du membre, sans lequel on ne sait pas quelle ligne
/// de la feuille de match est la sienne.
#[tauri::command]
fn rl_set_player_name(state: tauri::State<'_, AppState>, name: String) {
    state.db.set_setting("rl_player_name", name.trim());
}

/// L'état de l'addon WoW dans chaque édition trouvée.
#[tauri::command]
fn wow_status(state: tauri::State<'_, AppState>) -> crate::wow::Status {
    crate::wow::status(&state.db)
}

/// Installe ou retire l'addon partout, puis renvoie le nouvel état.
#[tauri::command]
fn wow_set_enabled(state: tauri::State<'_, AppState>, enabled: bool) -> crate::wow::Status {
    state
        .db
        .set_setting(crate::wow::SETTING, if enabled { "1" } else { "0" });
    crate::wow::sync(&state.db);
    crate::wow::status(&state.db)
}

/// Installe ou retire KFIRE Guilde dans WoW Forever, puis renvoie le nouvel état.
#[tauri::command]
fn wow_set_guild_enabled(state: tauri::State<'_, AppState>, enabled: bool) -> crate::wow::Status {
    state
        .db
        .set_setting(crate::wow::GUILD_SETTING, if enabled { "1" } else { "0" });
    crate::wow::sync(&state.db);
    crate::wow::status(&state.db)
}

/// Installe ou retire Appel d'Alliance dans WoW Forever, puis renvoie le nouvel état.
#[tauri::command]
fn wow_set_alliance_enabled(
    state: tauri::State<'_, AppState>,
    enabled: bool,
) -> crate::wow::Status {
    state
        .db
        .set_setting(crate::wow::ALLIANCE_SETTING, if enabled { "1" } else { "0" });
    crate::wow::sync(&state.db);
    crate::wow::status(&state.db)
}

/// Les champs Rocket League qui changent sans que le membre ait rien fait,
/// donc les seuls qu'il faille sonder.
///
/// Volontairement séparé de `rl_status` : celui-ci peut énumérer les
/// processus de la machine pour trouver l'installation, ce qu'on ne fait pas
/// toutes les quatre secondes. Cette commande, elle, ne fait rien d'autre que
/// lire les réglages et quelques atomiques.
#[derive(serde::Serialize)]
struct RlLive {
    /// Les pseudos du dernier match qui n'a correspondu à personne.
    last_mismatch: String,
    /// Si un fil de suivi tourne.
    watching: bool,
    /// Si ce fil est connecté à la socket du jeu.
    socket_connected: bool,
    /// Combien de messages du jeu ont été décodés depuis le lancement.
    decoded: u64,
}

#[tauri::command]
fn rl_live(state: tauri::State<'_, AppState>) -> RlLive {
    RlLive {
        last_mismatch: state.db.get_setting("rl_last_mismatch").unwrap_or_default(),
        watching: crate::rl::is_watching(),
        socket_connected: crate::rl::is_socket_connected(),
        decoded: crate::rl::decoded_messages(),
    }
}

#[derive(serde::Serialize)]
struct LolStatus {
    enabled: bool,
    /// Si un fil de suivi tourne en ce moment.
    watching: bool,
}

/// L'état du suivi League of Legends.
///
/// Aucun pseudo, aucun dossier d'installation, aucun fichier de configuration à
/// écrire : le jeu ouvre son API tout seul pendant une partie, et elle dit
/// elle-même qui est le joueur local.
#[tauri::command]
fn lol_status(state: tauri::State<'_, AppState>) -> LolStatus {
    LolStatus {
        enabled: state.db.get_setting("lol_enabled").as_deref() == Some("1"),
        watching: crate::lol::is_watching(),
    }
}

#[tauri::command]
fn lol_set_enabled(state: tauri::State<'_, AppState>, enabled: bool) {
    state
        .db
        .set_setting("lol_enabled", if enabled { "1" } else { "0" });
    if !enabled {
        crate::lol::stop_watching();
    }
}

/// Sets the global status and re-applies it to every server that inherits it.
#[tauri::command]
fn set_global_status(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    status: String,
) -> Result<(), String> {
    if !matches!(status.as_str(), "online" | "invisible" | "offline") {
        return Err("invalid status".into());
    }
    state.db.set_setting("global_status", &status);
    for s in state.db.list_servers() {
        if s.status_override == "inherit" {
            state.apply_server_status(&s.id);
        }
    }
    rebuild_tray(&app);
    Ok(())
}

/// Sets one server's status override and re-applies it.
#[tauri::command]
fn set_server_status(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    server_id: String,
    status: String,
) -> Result<(), String> {
    if !matches!(status.as_str(), "inherit" | "online" | "invisible" | "offline") {
        return Err("invalid status".into());
    }
    state.db.set_server_status_override(&server_id, &status);
    state.apply_server_status(&server_id);
    rebuild_tray(&app);
    Ok(())
}

// --- system tray ---------------------------------------------------------------

/// Human label for a server row's current state in the tray menu.
fn server_state_word(effective: &str, conn: Option<&String>) -> &'static str {
    match effective {
        "offline" => "offline",
        "invisible" => "invisible",
        _ => match conn.map(String::as_str) {
            Some("connected") => "online",
            Some("disconnected") => "reconnecting",
            _ => "connecting",
        },
    }
}

/// Rebuilds the tray menu, tooltip and status icon from the current state.
/// Safe to call from any thread that has the `AppHandle`.
fn rebuild_tray(app: &tauri::AppHandle) {
    let state = app.state::<AppState>();
    let global = state
        .db
        .get_setting("global_status")
        .unwrap_or_else(|| "online".into());
    let servers = state.db.list_servers();
    let conn = state.conn_status.lock().unwrap().clone();
    let running = state.scanner.running_games();
    let in_game = !running.is_empty();

    // --- global status submenu ---
    let checked = |v: &str| global == v;
    let g_on = CheckMenuItem::with_id(app, "g:online", "Online", true, checked("online"), None::<&str>);
    let g_inv = CheckMenuItem::with_id(app, "g:invisible", "Invisible", true, checked("invisible"), None::<&str>);
    let g_off = CheckMenuItem::with_id(app, "g:offline", "Offline", true, checked("offline"), None::<&str>);
    let (g_on, g_inv, g_off) = match (g_on, g_inv, g_off) {
        (Ok(a), Ok(b), Ok(c)) => (a, b, c),
        _ => return,
    };
    let Ok(status_sub) = Submenu::with_items(app, "Status", true, &[&g_on, &g_inv, &g_off]) else {
        return;
    };

    // --- per-server submenus ---
    let mut server_subs: Vec<Submenu<tauri::Wry>> = Vec::new();
    for s in &servers {
        let eff = effective_status(&global, &s.status_override);
        let ov = |v: &str| s.status_override == v;
        let mk = |id: &str, label: &str, on: bool| {
            CheckMenuItem::with_id(app, format!("s:{}:{id}", s.id), label, true, on, None::<&str>)
        };
        let (portal, inh, on, inv, off, unlink, sep) = match (
            MenuItem::with_id(app, format!("o:{}", s.id), "Open the portal", true, None::<&str>),
            mk("inherit", "Use global", ov("inherit")),
            mk("online", "Online", ov("online")),
            mk("invisible", "Invisible", ov("invisible")),
            mk("offline", "Offline", ov("offline")),
            MenuItem::with_id(app, format!("u:{}", s.id), "Unlink", true, None::<&str>),
            PredefinedMenuItem::separator(app),
        ) {
            (Ok(p), Ok(a), Ok(b), Ok(c), Ok(d), Ok(e), Ok(f)) => (p, a, b, c, d, e, f),
            _ => return,
        };
        let name = if s.org_name.is_empty() { &s.url } else { &s.org_name };
        let label = format!("{name} — {}", server_state_word(&eff, conn.get(&s.id)));
        let items: [&dyn IsMenuItem<tauri::Wry>; 7] = [&portal, &inh, &on, &inv, &off, &sep, &unlink];
        if let Ok(sub) = Submenu::with_items(app, label, true, &items) {
            server_subs.push(sub);
        }
    }

    // --- assemble ---
    let (add, show, quit, sep1, sep2) = match (
        MenuItem::with_id(app, "add", "Add a server…", true, None::<&str>),
        MenuItem::with_id(app, "show", "Show KFIRE", true, None::<&str>),
        MenuItem::with_id(app, "quit", "Quit", true, None::<&str>),
        PredefinedMenuItem::separator(app),
        PredefinedMenuItem::separator(app),
    ) {
        (Ok(a), Ok(b), Ok(c), Ok(d), Ok(e)) => (a, b, c, d, e),
        _ => return,
    };

    let mut items: Vec<&dyn IsMenuItem<tauri::Wry>> = vec![&status_sub, &sep1];
    for sub in &server_subs {
        items.push(sub);
    }
    items.push(&sep2);
    items.push(&add);
    items.push(&show);
    items.push(&quit);

    let Ok(menu) = Menu::with_items(app, &items) else {
        return;
    };

    // --- tooltip + icon ---
    let server_states: Vec<(String, String)> = servers
        .iter()
        .map(|s| {
            (
                effective_status(&global, &s.status_override),
                conn.get(&s.id).cloned().unwrap_or_default(),
            )
        })
        .collect();
    let icon_state = aggregate_icon_state(in_game, &server_states);
    let word = match icon_state {
        IconState::InGame | IconState::Idle => "Online",
        IconState::Invisible => "Invisible",
        IconState::Problem => "Reconnecting",
        IconState::Offline => "Offline (not recording)",
    };
    let tooltip = if in_game {
        let names: Vec<String> = running.iter().map(|(_, n)| n.clone()).collect();
        format!("KFIRE — Playing {} · {word}", names.join(", "))
    } else {
        format!("KFIRE — {word}")
    };

    if let Some(tray) = app.tray_by_id("kfire-tray") {
        let _ = tray.set_menu(Some(menu));
        let _ = tray.set_tooltip(Some(&tooltip));
        if let Some(base) = app.default_window_icon() {
            let rgba = composite_status_dot(
                base.rgba(),
                base.width(),
                base.height(),
                icon_state.color(),
            );
            let img = tauri::image::Image::new_owned(rgba, base.width(), base.height());
            let _ = tray.set_icon(Some(img));
        }
    }
}

/// The web portal of a linked server: its stored URL, trimmed of the spaces
/// and trailing slash a member may have typed. Same normalisation as the API
/// client, which learned it from a real paste with a trailing space.
fn portal_url(server_url: &str) -> String {
    server_url.trim().trim_end_matches('/').to_string()
}

/// Handles a tray menu click: status changes, unlink, window, quit.
fn handle_tray_menu(app: &tauri::AppHandle, id: &str) {
    match id {
        "show" => {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
        }
        "quit" => app.exit(0),
        "add" => {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
        }
        id if id.starts_with("g:") => {
            let status = id[2..].to_string();
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let state = app.state::<AppState>();
                state.db.set_setting("global_status", &status);
                for s in state.db.list_servers() {
                    if s.status_override == "inherit" {
                        state.apply_server_status(&s.id);
                    }
                }
                rebuild_tray(&app);
            });
        }
        id if id.starts_with("s:") => {
            // s:{server_id}:{status}
            let rest = &id[2..];
            if let Some(pos) = rest.rfind(':') {
                let server_id = rest[..pos].to_string();
                let status = rest[pos + 1..].to_string();
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let state = app.state::<AppState>();
                    state.db.set_server_status_override(&server_id, &status);
                    state.apply_server_status(&server_id);
                    rebuild_tray(&app);
                });
            }
        }
        id if id.starts_with("o:") => {
            // Opens the server's web portal in the default browser.
            if let Some(server) = app.state::<AppState>().db.get_server(&id[2..]) {
                use tauri_plugin_opener::OpenerExt;
                let _ = app.opener().open_url(portal_url(&server.url), None::<&str>);
            }
        }
        id if id.starts_with("u:") => {
            let server_id = id[2..].to_string();
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let state = app.state::<AppState>();
                state.stop_session(&server_id);
                let access = state.access_tokens.lock().unwrap().remove(&server_id);
                if let (Some(access), Some(server)) = (access, state.db.get_server(&server_id)) {
                    let api = ApiClient::new(&server.url);
                    let _ = api.logout(&access).await;
                }
                state.db.remove_server(&server_id);
                rebuild_tray(&app);
            });
        }
        _ => {}
    }
}

// --- App setup ----------------------------------------------------------------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Must be the first plugin: a second launch hands its args to the
        // running instance (which surfaces its window) and then exits, so the
        // user never ends up with several KFIRE processes and tray icons.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(
            tauri_plugin_log::Builder::new()
                .level(log::LevelFilter::Info)
                .targets([
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout),
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::LogDir {
                        file_name: None,
                    }),
                ])
                .build(),
        )
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .invoke_handler(tauri::generate_handler![
            start_link,
            unlink_server,
            open_logs,
            get_state,
            set_global_status,
            set_server_status,
            get_autostart,
            set_autostart,
            stop_game,
            ignore_game,
            hs_status,
            hs_set_enabled,
            hs_set_hdt_rating,
            hs_set_install_dir,
            rl_status,
            rl_set_enabled,
            rl_set_install_dir,
            rl_set_player_name,
            rl_live,
            wow_status,
            wow_set_enabled,
            wow_set_guild_enabled,
            wow_set_alliance_enabled,
            lol_status,
            lol_set_enabled,
            update::check_for_update
        ])
        .setup(|app| {
            // --- local cache -------------------------------------------------
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            let db = Arc::new(Db::open(&data_dir.join("kfire.db"))?);

            // L'addon WoW est remis d'aplomb à chaque démarrage, hors du fil
            // principal : trouver le jeu peut sonder plusieurs lecteurs.
            {
                let db = db.clone();
                std::thread::spawn(move || crate::wow::sync(&db));
            }

            // --- scanner ------------------------------------------------------
            let scanner_state = Arc::new(ScannerState::default());
            scanner_state.load_catalog(&db.load_games());
            scanner_state.reload_ignored(&db.list_ignored());
            let (event_tx, mut event_rx) = mpsc::unbounded_channel();
            scanner::spawn(scanner_state.clone(), event_tx.clone());
            // Self-update: checks GitHub a minute after start, then every 6 h.
            autoupdate::spawn(app.handle().clone(), scanner_state.clone());

            // Last WS status per server, shared with the notification loop.
            let conn_status: Arc<Mutex<HashMap<String, String>>> =
                Arc::new(Mutex::new(HashMap::new()));

            // --- notifications → conn status + tray + webview events ----------
            let (notif_tx, mut notif_rx) = mpsc::unbounded_channel::<Notification>();
            let handle = app.handle().clone();
            let conn_for_notif = conn_status.clone();
            tauri::async_runtime::spawn(async move {
                while let Some(n) = notif_rx.recv().await {
                    if let Notification::Status { server_id, status, .. } = &n {
                        if !server_id.is_empty() {
                            conn_for_notif
                                .lock()
                                .unwrap()
                                .insert(server_id.clone(), status.clone());
                            rebuild_tray(&handle);
                        }
                    }
                    let event = match &n {
                        Notification::Status { .. } => "kfire://status",
                        Notification::Presence { .. } => "kfire://presence",
                    };
                    let _ = handle.emit(event, &n);
                }
            });

            let state = AppState {
                db: db.clone(),
                scanner: scanner_state,
                queue_notify: Arc::new(Notify::new()),
                access_tokens: Arc::new(Mutex::new(HashMap::new())),
                conn_status,
                sessions: Mutex::new(HashMap::new()),
                notifications: notif_tx,
                events: event_tx,
                live: watch::channel(None).0,
            };

            // What the WoW addon recorded since the last run (a crash, a
            // client closed before the game): sent once at start.
            {
                let db = db.clone();
                let notify = state.queue_notify.clone();
                std::thread::spawn(move || {
                    if crate::wow::report(&db) {
                        notify.notify_one();
                    }
                });
            }

            // Guild raids of the site, for members of kfire.guilde-ke.fr: the
            // list goes into KFIRE Guilde, the sign-ups made in game go up.
            crate::wow::raids::spawn(db.clone(), state.access_tokens.clone());

            // --- scanner events → SQLite queue → WS tasks ----------------------
            let queue_db = db.clone();
            let queue_notify = state.queue_notify.clone();
            let live_tx = state.live.clone();
            let running_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Some(ev) = event_rx.recv().await {
                    let event_type = if ev.started { "game_started" } else { "game_stopped" };
                    // Offline servers have no running session to drain the
                    // queue, so we never enqueue for them (no flood on return).
                    let global = queue_db.get_setting("global_status").unwrap_or_default();
                    let over = queue_db
                        .get_server(&ev.server_id)
                        .map(|s| s.status_override)
                        .unwrap_or_default();
                    if crate::status::effective_status(&global, &over) != "offline" {
                        queue_db.queue_event(
                            &ev.server_id,
                            event_type,
                            &ev.game_slug,
                            &ev.ts.to_rfc3339(),
                            None,
                        );
                        queue_notify.notify_one();
                    }
                    // Hearthstone reports its matches by log reading, which
                    // only makes sense while the game is running.
                    if ev.game_slug == crate::hs::SLUG {
                        if ev.started {
                            crate::hs::start_watching(
                                queue_db.clone(),
                                queue_notify.clone(),
                                live_tx.clone(),
                            );
                        } else {
                            crate::hs::stop_watching();
                        }
                    }
                    // Rocket League rapporte ses matchs par une socket locale,
                    // qui n'existe que pendant que le jeu tourne.
                    if ev.game_slug == crate::rl::SLUG {
                        if ev.started {
                            crate::rl::start_watching(
                                queue_db.clone(),
                                queue_notify.clone(),
                                live_tx.clone(),
                            );
                        } else {
                            crate::rl::stop_watching();
                        }
                    }
                    // League of Legends ouvre une API locale, qui n'existe que
                    // pendant une partie. Rien n'est mis en file : ce module ne
                    // diffuse que du direct, donc il ne reçoit pas `notify`.
                    if ev.game_slug == crate::lol::SLUG {
                        if ev.started {
                            crate::lol::start_watching(queue_db.clone(), live_tx.clone());
                        } else {
                            crate::lol::stop_watching();
                        }
                    }
                    // World of Warcraft : l'addon suit la version du jeu. Au
                    // lancement, on rattrape une mise à jour faite juste avant ;
                    // à l'arrêt, celle que le lanceur appliquera ensuite.
                    if crate::wow::is_wow_slug(&ev.game_slug) {
                        let db = queue_db.clone();
                        let notify = queue_notify.clone();
                        let stopped = !ev.started;
                        std::thread::spawn(move || {
                            crate::wow::sync(&db);
                            // The game writes the addon's file when it closes:
                            // that is when there is something new to send.
                            if stopped && crate::wow::report(&db) {
                                notify.notify_one();
                            }
                        });
                    }
                    let _ = running_handle.emit("kfire://detection", event_type);
                    rebuild_tray(&running_handle);
                }
            });

            app.manage(state);

            // Auto-resume every linked server's session (offline ones stay
            // stopped). A presence app runs in the background, so it launches
            // at login unless the member turned that off (autostart_wanted).
            // An update removes it, so it is restored on the first start of a
            // new version, and only then (see `version_changed`).
            if !db.list_servers().is_empty() {
                app.state::<AppState>().start_all();
                let current = env!("CARGO_PKG_VERSION");
                let last_run = db.get_setting("last_run_version");
                if version_changed(last_run.as_deref(), current) {
                    ensure_autostart(app.handle(), &db);
                    db.set_setting("last_run_version", current);
                }
            }

            // --- system tray (menu/icon/tooltip filled by rebuild_tray) -------
            TrayIconBuilder::with_id("kfire-tray")
                .icon(app.default_window_icon().unwrap().clone())
                .tooltip("KFIRE - gaming presence")
                .show_menu_on_left_click(true)
                .on_menu_event(|app, event| handle_tray_menu(app, event.id.as_ref()))
                .build(app)?;
            rebuild_tray(&app.handle());

            Ok(())
        })
        // Closing the window hides it to the tray instead of quitting.
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_portal_url_drops_spaces_and_trailing_slashes() {
        assert_eq!(super::portal_url(" https://kfire.guilde-ke.fr/ \n"), "https://kfire.guilde-ke.fr");
        assert_eq!(super::portal_url("https://kfire.guilde-ke.fr"), "https://kfire.guilde-ke.fr");
    }

    use super::*;

    #[test]
    fn a_member_without_a_stored_wish_gets_autostart_once() {
        assert_eq!(autostart_action(None, false), (true, true));
        assert_eq!(autostart_action(None, true), (true, false));
    }

    #[test]
    fn autostart_wanted_is_restored_when_an_update_removed_it() {
        assert_eq!(autostart_action(Some("1"), false), (false, true));
        assert_eq!(autostart_action(Some("1"), true), (false, false));
    }

    #[test]
    fn autostart_is_checked_only_when_the_version_changed() {
        // Absent: a first start, or an upgrade from a version before 0.7.1.
        assert!(version_changed(None, "0.7.1"));
        assert!(version_changed(Some("0.7.0"), "0.7.1"));
        // Same version: an "off" set outside the app must stand.
        assert!(!version_changed(Some("0.7.1"), "0.7.1"));
    }

    #[test]
    fn autostart_turned_off_is_never_touched() {
        assert_eq!(autostart_action(Some("0"), false), (false, false));
        assert_eq!(autostart_action(Some("0"), true), (false, false));
    }
}
