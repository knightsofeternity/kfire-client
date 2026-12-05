//! The guild raids of the Knights of Eternity site (www.guilde-ke.fr), carried
//! both ways between the site and KFIRE Guilde in WoW: Forever.
//!
//! - Down: `GET {SITE}/wp-json/ke/v1/kfire/raids` becomes `Raids.lua`
//!   (`KFireGuildeRaids`) in the addon folder of every Forever edition, at
//!   start, every 15 minutes, and right after sign-ups were sent. The game only
//!   reads it when the interface loads (login or /reload).
//! - Up: the sign-ups made in game (`KFireGuildeDB.raidsInscriptions`) are
//!   posted to `{SITE}/wp-json/ke/v1/kfire/raids/{id}/inscription` when the
//!   game writes its SavedVariables, those newer than the last one the site
//!   accepted for that raid. The site ignores a sign-up older than a change
//!   made elsewhere, so replaying one is harmless.
//!
//! The site checks the member's KFIRE access token against the KFIRE server,
//! so this only runs for a server whose host is `kfire.guilde-ke.fr`. The
//! contract is `wow-addon/kfire-guilde/docs/kfire-guilde-liaison.md`.

use super::savedvars::{self, Value};
use super::{addon, guild, guild_addon, install};
use crate::db::{Db, ServerRow};
use serde_json::{json, Value as Json};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// The guild site, for members of the KFIRE server below.
pub const SITE: &str = "https://www.guilde-ke.fr";
pub const KFIRE_HOST: &str = "kfire.guilde-ke.fr";

/// Setting: `{ "<raid id>": <quand of the last sign-up the site took> }`.
const SENT_SETTING: &str = "wow_raids_sent";
const MAX_SENT: usize = 500;

const FIRST_DELAY: Duration = Duration::from_secs(20);
const TICK: Duration = Duration::from_secs(60);
const REFRESH_EVERY: Duration = Duration::from_secs(15 * 60);
/// After a failed download: the site may be down, no need to hammer it.
const RETRY_AFTER_ERROR: Duration = Duration::from_secs(5 * 60);
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);

const MAX_DEPTH: usize = 8;
const MAX_RAIDS: usize = 200;
const STATUSES: &[&str] = &[
    "inscrit",
    "remplacant",
    "retard",
    "peutetre",
    "absent",
    "retire",
];

// --- which server -----------------------------------------------------------

/// Whether a KFIRE server URL is the guild's own server.
pub fn is_guild_server(url: &str) -> bool {
    reqwest::Url::parse(url.trim())
        .ok()
        .and_then(|u| u.host_str().map(|h| h.eq_ignore_ascii_case(KFIRE_HOST)))
        .unwrap_or(false)
}

fn guild_server(db: &Db) -> Option<ServerRow> {
    db.list_servers()
        .into_iter()
        .find(|s| is_guild_server(&s.url))
}

// --- Raids.lua --------------------------------------------------------------

/// A Lua string literal: quotes, backslashes and control characters escaped,
/// everything else (UTF-8 included) as is.
fn lua_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\{:03}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

const LUA_KEYWORDS: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in",
    "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
];

fn lua_key(k: &str) -> String {
    let bare = k
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !LUA_KEYWORDS.contains(&k);
    if bare {
        k.to_string()
    } else {
        format!("[{}]", lua_string(k))
    }
}

fn lua_number(n: &serde_json::Number) -> Option<String> {
    if let Some(i) = n.as_i64() {
        return Some(i.to_string());
    }
    if let Some(u) = n.as_u64() {
        return Some(u.to_string());
    }
    let f = n.as_f64().filter(|f| f.is_finite())?;
    if f.fract() == 0.0 && f.abs() < 1e15 {
        Some(format!("{}", f as i64))
    } else {
        Some(format!("{f}"))
    }
}

/// A JSON value as a Lua expression; None for null (left out of its table).
fn lua_value(v: &Json, depth: usize) -> Option<String> {
    match v {
        Json::Null => None,
        Json::Bool(b) => Some(b.to_string()),
        Json::Number(n) => lua_number(n),
        Json::String(s) => Some(lua_string(s)),
        _ if depth >= MAX_DEPTH => None,
        Json::Array(items) => {
            let parts: Vec<String> = items
                .iter()
                .filter_map(|i| lua_value(i, depth + 1))
                .collect();
            Some(lua_table(&parts))
        }
        Json::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .filter_map(|(k, v)| {
                    lua_value(v, depth + 1).map(|v| format!("{} = {v}", lua_key(k)))
                })
                .collect();
            Some(lua_table(&parts))
        }
    }
}

fn lua_table(parts: &[String]) -> String {
    if parts.is_empty() {
        "{}".to_string()
    } else {
        format!("{{ {} }}", parts.join(", "))
    }
}

const HEADER: &str =
    "-- Written by the KFIRE client: the guild raids of the site, read by KFIRE Guilde.\n";

/// The content of `Raids.lua`: the site's answer, or `nil` when the feature is
/// off (no account of the guild's KFIRE server). None when the answer does not
/// look like a raid list.
pub fn raids_lua(answer: Option<&Json>) -> Option<String> {
    let Some(answer) = answer else {
        return Some(format!("{HEADER}KFireGuildeRaids = nil\n"));
    };
    let raids = answer.get("raids")?.as_array()?;
    let mut root = answer.as_object()?.clone();
    root.insert(
        "raids".into(),
        Json::Array(raids.iter().take(MAX_RAIDS).cloned().collect()),
    );
    let body = lua_value(&Json::Object(root), 0)?;
    Some(format!("{HEADER}KFireGuildeRaids = {body}\n"))
}

/// Writes `Raids.lua` into our KFIRE Guilde folder of each edition. A folder
/// without our marker (installed by hand) is left alone.
pub fn write_all(editions: &[PathBuf], content: &str) -> usize {
    let mut written = 0;
    for ed in editions {
        let dir = guild_addon::addon_dir(ed);
        if !dir.join(addon::MARKER).exists() {
            continue;
        }
        let path = dir.join(guild_addon::RAIDS);
        if std::fs::read_to_string(&path).ok().as_deref() == Some(content) {
            continue;
        }
        match std::fs::write(&path, content) {
            Ok(()) => written += 1,
            Err(e) => log::warn!("raids: cannot write {}: {e}", path.display()),
        }
    }
    written
}

// --- sign-ups made in game --------------------------------------------------

/// One sign-up made in game, as KFIRE Guilde saved it.
#[derive(Debug, Clone, PartialEq)]
pub struct Signup {
    pub raid: u64,
    pub personnage: String,
    pub classe: String,
    pub spe: String,
    pub statut: String,
    pub quand: i64,
}

impl Signup {
    /// The body of the POST.
    pub fn body(&self) -> Json {
        json!({
            "personnage": self.personnage,
            "classe": self.classe,
            "spe": self.spe,
            "statut": self.statut,
            "quand": self.quand,
        })
    }
}

fn short_text(v: &Value, key: &str, max: usize) -> Option<String> {
    v.str(key)
        .map(|s| s.trim().to_string())
        .filter(|s| s.chars().count() <= max && !s.chars().any(char::is_control))
}

/// The sign-ups of one saved file (`KFireGuildeDB.raidsInscriptions`).
pub fn signups(src: &str) -> Vec<Signup> {
    let Some(root) = savedvars::global(src, "KFireGuildeDB") else {
        return Vec::new();
    };
    if root.num("v") != Some(1.0) {
        return Vec::new();
    }
    let Some(Value::Table(table)) = root.get("raidsInscriptions") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, s) in table {
        let Some(raid) = key.parse::<u64>().ok().filter(|r| *r > 0) else {
            continue;
        };
        let (Some(personnage), Some(classe), Some(statut), Some(quand)) = (
            short_text(s, "personnage", 48).filter(|p| !p.is_empty()),
            short_text(s, "classe", 16)
                .filter(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_uppercase())),
            short_text(s, "statut", 16).filter(|st| STATUSES.contains(&st.as_str())),
            s.num("quand").filter(|q| *q > 0.0).map(|q| q as i64),
        ) else {
            continue;
        };
        let spe = short_text(s, "spe", 32).unwrap_or_default();
        if spe.is_empty() && statut != "retire" {
            continue;
        }
        out.push(Signup {
            raid,
            personnage,
            classe,
            spe,
            statut,
            quand,
        });
    }
    out
}

/// The newest sign-up per raid, across every game account of these editions.
pub fn read_signups(editions: &[PathBuf]) -> Vec<Signup> {
    let mut by_raid: BTreeMap<u64, Signup> = BTreeMap::new();
    for ed in editions {
        let Ok(accounts) = std::fs::read_dir(ed.join("WTF").join("Account")) else {
            continue;
        };
        for acc in accounts.flatten() {
            let file = acc.path().join("SavedVariables").join(guild::SAVED_FILE);
            let Ok(src) = std::fs::read_to_string(&file) else {
                continue;
            };
            for s in signups(&src) {
                if by_raid.get(&s.raid).is_none_or(|old| s.quand > old.quand) {
                    by_raid.insert(s.raid, s);
                }
            }
        }
    }
    by_raid.into_values().collect()
}

/// The sign-ups newer than the last one sent for their raid.
pub fn to_send(signups: Vec<Signup>, sent: &BTreeMap<u64, i64>) -> Vec<Signup> {
    signups
        .into_iter()
        .filter(|s| sent.get(&s.raid).is_none_or(|last| s.quand > *last))
        .collect()
}

pub fn parse_sent(raw: Option<&str>) -> BTreeMap<u64, i64> {
    raw.and_then(|r| serde_json::from_str::<BTreeMap<String, i64>>(r).ok())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(k, v)| k.parse().ok().map(|k| (k, v)))
        .collect()
}

/// Kept small: only the newest entries matter.
pub fn encode_sent(sent: &BTreeMap<u64, i64>) -> String {
    let mut entries: Vec<(&u64, &i64)> = sent.iter().collect();
    entries.sort_by(|a, b| b.1.cmp(a.1));
    entries.truncate(MAX_SENT);
    let map: BTreeMap<String, i64> = entries
        .into_iter()
        .map(|(k, v)| (k.to_string(), *v))
        .collect();
    serde_json::to_string(&map).unwrap_or_else(|_| "{}".into())
}

/// When the game last wrote KFIRE Guilde's SavedVariables, any edition.
fn saved_at(editions: &[PathBuf]) -> Option<SystemTime> {
    editions
        .iter()
        .filter_map(|ed| install::saved_file_at(ed, guild::SAVED_FILE))
        .max()
}

// --- the site ---------------------------------------------------------------

#[derive(Debug)]
enum Fail {
    /// No access token yet: the WebSocket session has not refreshed it.
    NoToken,
    Unauthorized,
    Status(u16),
    Network(String),
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fail::NoToken => write!(f, "no access token yet"),
            Fail::Unauthorized => write!(f, "token refused (401)"),
            Fail::Status(s) => write!(f, "HTTP {s}"),
            Fail::Network(e) => write!(f, "{e}"),
        }
    }
}

struct Site {
    http: reqwest::Client,
    db: Arc<Db>,
    tokens: Arc<Mutex<HashMap<String, String>>>,
    server_id: String,
}

impl Site {
    fn token(&self) -> Option<String> {
        self.tokens.lock().unwrap().get(&self.server_id).cloned()
    }

    /// A new access token after a 401. Another task may already have rotated
    /// the refresh token: then its access token is used as is. A refused
    /// refresh token is left to the WebSocket task, which unlinks the server.
    async fn fresh_token(&self, refused: &str) -> Option<String> {
        let _rotation = crate::api::REFRESH_LOCK.lock().await;
        if let Some(t) = self.token().filter(|t| t != refused) {
            return Some(t);
        }
        let server = self.db.get_server(&self.server_id)?;
        let api = crate::api::ApiClient::new(&server.url);
        match api
            .refresh(&server.refresh_token, &self.db.device_id())
            .await
        {
            Ok(pair) => {
                self.db
                    .update_server_refresh(&self.server_id, &pair.refresh_token);
                self.tokens
                    .lock()
                    .unwrap()
                    .insert(self.server_id.clone(), pair.access_token.clone());
                Some(pair.access_token)
            }
            Err(e) => {
                log::warn!("raids: token refresh failed: {e}");
                None
            }
        }
    }

    async fn send(&self, token: &str, url: &str, body: Option<&Json>) -> Result<Json, Fail> {
        let req = match body {
            Some(b) => self.http.post(url).json(b),
            None => self.http.get(url),
        };
        let resp = req
            .bearer_auth(token)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| Fail::Network(e.to_string()))?;
        match resp.status().as_u16() {
            200..=299 => resp
                .json::<Json>()
                .await
                .map_err(|e| Fail::Network(format!("invalid response: {e}"))),
            401 => Err(Fail::Unauthorized),
            s => Err(Fail::Status(s)),
        }
    }

    /// One call, retried once with a fresh token after a 401.
    async fn call(&self, url: &str, body: Option<&Json>) -> Result<Json, Fail> {
        let token = self.token().ok_or(Fail::NoToken)?;
        match self.send(&token, url, body).await {
            Err(Fail::Unauthorized) => {
                let fresh = self.fresh_token(&token).await.ok_or(Fail::Unauthorized)?;
                self.send(&fresh, url, body).await
            }
            r => r,
        }
    }

    async fn raids(&self) -> Result<Json, Fail> {
        self.call(&format!("{SITE}/wp-json/ke/v1/kfire/raids"), None)
            .await
    }

    /// Sends what is newer than the last sign-up sent per raid. Returns
    /// (everything settled, something was sent).
    async fn send_signups(&self, editions: &[PathBuf]) -> (bool, bool) {
        let mut sent = parse_sent(self.db.get_setting(SENT_SETTING).as_deref());
        let pending = to_send(read_signups(editions), &sent);
        let (mut settled, mut any) = (true, false);
        for s in pending {
            let url = format!("{SITE}/wp-json/ke/v1/kfire/raids/{}/inscription", s.raid);
            match self.call(&url, Some(&s.body())).await {
                Ok(answer) => {
                    let applied = answer.get("applique").and_then(Json::as_bool);
                    log::info!(
                        "raids: sign-up for raid {} ({}) sent, applied: {applied:?}",
                        s.raid,
                        s.statut
                    );
                    sent.insert(s.raid, s.quand);
                    any = true;
                }
                // Unknown or past raid, or data the site refuses: sending it
                // again would get the same answer.
                Err(Fail::Status(code @ (404 | 422))) => {
                    log::warn!("raids: sign-up for raid {} refused (HTTP {code})", s.raid);
                    sent.insert(s.raid, s.quand);
                }
                Err(e) => {
                    log::warn!("raids: sign-up for raid {} not sent: {e}", s.raid);
                    settled = false;
                    break;
                }
            }
        }
        self.db.set_setting(SENT_SETTING, &encode_sent(&sent));
        (settled, any)
    }
}

/// Starts the background loop. It does nothing for members of other servers,
/// apart from writing an empty `Raids.lua`.
pub fn spawn(db: Arc<Db>, tokens: Arc<Mutex<HashMap<String, String>>>) {
    tauri::async_runtime::spawn(run(db, tokens));
}

async fn run(db: Arc<Db>, tokens: Arc<Mutex<HashMap<String, String>>>) {
    let http = match reqwest::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .user_agent(format!("kfire-client/{}", env!("CARGO_PKG_VERSION")))
        .build()
    {
        Ok(h) => h,
        Err(e) => {
            log::warn!("raids: no HTTP client: {e}");
            return;
        }
    };
    tokio::time::sleep(FIRST_DELAY).await;
    let mut editions: Vec<PathBuf> = Vec::new();
    let mut editions_at: Option<Instant> = None;
    let mut next_fetch = Instant::now();
    let mut last_saved: Option<SystemTime> = None;
    let mut settled = false;
    let mut active: Option<bool> = None;
    loop {
        if editions_at.is_none_or(|t| t.elapsed() >= REFRESH_EVERY) {
            let db2 = db.clone();
            editions = tauri::async_runtime::spawn_blocking(move || super::guild_editions(&db2))
                .await
                .unwrap_or_default();
            editions_at = Some(Instant::now());
        }
        let server = guild_server(&db);
        if active != Some(server.is_some()) {
            log::info!(
                "raids: {}",
                if server.is_some() {
                    "on, linked to kfire.guilde-ke.fr"
                } else {
                    "off, no account of kfire.guilde-ke.fr"
                }
            );
            active = Some(server.is_some());
            next_fetch = Instant::now();
            last_saved = None;
        }
        match server {
            None => {
                if let Some(nil) = raids_lua(None) {
                    write_all(&editions, &nil);
                }
            }
            Some(_) if editions.is_empty() => {}
            Some(server) => {
                let site = Site {
                    http: http.clone(),
                    db: db.clone(),
                    tokens: tokens.clone(),
                    server_id: server.id,
                };
                let saved = saved_at(&editions);
                if saved.is_some() && (saved != last_saved || !settled) {
                    let (ok, any) = site.send_signups(&editions).await;
                    settled = ok;
                    last_saved = saved;
                    if any {
                        next_fetch = Instant::now();
                    }
                }
                if Instant::now() >= next_fetch {
                    next_fetch = match site.raids().await {
                        Ok(answer) => match raids_lua(Some(&answer)) {
                            Some(lua) => {
                                let n = answer["raids"].as_array().map_or(0, Vec::len);
                                let w = write_all(&editions, &lua);
                                log::info!("raids: {n} raids from the site, Raids.lua written in {w} edition(s)");
                                Instant::now() + REFRESH_EVERY
                            }
                            None => {
                                log::warn!("raids: the site's answer is not a raid list");
                                Instant::now() + RETRY_AFTER_ERROR
                            }
                        },
                        Err(Fail::NoToken) => Instant::now() + TICK,
                        Err(e) => {
                            log::warn!("raids: cannot fetch the raids: {e}");
                            Instant::now() + RETRY_AFTER_ERROR
                        }
                    };
                }
            }
        }
        tokio::time::sleep(TICK).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer() -> Json {
        json!({
            "maj": 1797191100,
            "site": "https://www.guilde-ke.fr",
            "raids": [{
                "id": 4321,
                "titre": "Premier \"raid\"\nsoir\\",
                "debut": 1797191100, "fin": 1797201900,
                "instance": { "id": "onyxia", "nom": "Repaire d'Onyxia", "type": "raid", "taille": 40 },
                "meneur": "Symbiio",
                "url": "https://www.guilde-ke.fr/calendar/?ke_event=1898",
                "cibles": { "tank": 2, "heal": 5, "dps": 13 },
                "inscrits": [
                    { "nom": "Symbiio", "classe": "WARRIOR", "spe": "protection", "type": "tank", "statut": "inscrit", "ordre": 1 }
                ],
                "moi": null
            }]
        })
    }

    #[test]
    fn the_site_answer_becomes_raids_lua() {
        let lua = raids_lua(Some(&answer())).unwrap();
        assert!(lua.starts_with(HEADER));
        assert!(lua.ends_with("}\n"));
        assert!(lua.contains("KFireGuildeRaids = { maj = 1797191100, raids = { { cibles = { dps = 13, heal = 5, tank = 2 }, debut = 1797191100, fin = 1797201900, id = 4321, inscrits = { { classe = \"WARRIOR\", nom = \"Symbiio\", ordre = 1, spe = \"protection\", statut = \"inscrit\", type = \"tank\" } }, instance = { id = \"onyxia\", nom = \"Repaire d'Onyxia\", taille = 40, type = \"raid\" }, meneur = \"Symbiio\", titre = \"Premier \\\"raid\\\"\\nsoir\\\\\", url = \"https://www.guilde-ke.fr/calendar/?ke_event=1898\" } }, site = \"https://www.guilde-ke.fr\" }"));
        assert!(!lua.contains("moi"), "moi = null is left out (nil)");
    }

    #[test]
    fn raids_lua_reads_back_as_lua() {
        let mut a = answer();
        a["raids"][0]["titre"] = json!("A \u{1} b\té\r");
        a["raids"][0]["moi"] = json!({ "personnage": "Trayn", "classe": "PRIEST", "spe": "ombre", "type": "range", "statut": "inscrit", "ordre": 6 });
        a["raids"][0]["end"] = json!(1);
        a["raids"][0]["clé bizarre"] = json!([1, null, 2.5]);
        let lua = raids_lua(Some(&a)).unwrap();
        let v = savedvars::global(&lua, "KFireGuildeRaids").expect("valid Lua table");
        let r = v.get("raids").and_then(|r| r.get("1")).unwrap();
        assert_eq!(r.str("titre").as_deref(), Some("A \u{1} b\té\r"));
        assert_eq!(
            r.get("moi").and_then(|m| m.str("spe")).as_deref(),
            Some("ombre")
        );
        assert_eq!(r.num("end"), Some(1.0), "a keyword key is bracketed");
        let odd = r.get("clé bizarre").unwrap();
        assert_eq!(
            (odd.num("1"), odd.num("2")),
            (Some(1.0), Some(2.5)),
            "null leaves no hole"
        );
        assert_eq!(v.num("maj"), Some(1797191100.0));
    }

    #[test]
    fn no_account_no_raids() {
        assert_eq!(
            raids_lua(None).unwrap(),
            format!("{HEADER}KFireGuildeRaids = nil\n")
        );
        assert!(raids_lua(Some(&json!({ "maj": 1 }))).is_none());
        assert!(raids_lua(Some(&json!([]))).is_none());
        assert!(raids_lua(Some(&json!({ "raids": [] })))
            .unwrap()
            .contains("KFireGuildeRaids = { raids = {} }"));
    }

    #[test]
    fn lua_strings_are_escaped() {
        assert_eq!(lua_string("a\"b\\c\n\0"), "\"a\\\"b\\\\c\\n\\000\"");
        assert_eq!(lua_key("titre"), "titre");
        assert_eq!(lua_key("end"), "[\"end\"]");
        assert_eq!(lua_key("4321"), "[\"4321\"]");
        assert_eq!(
            lua_key("a\"] = os.exit() --"),
            "[\"a\\\"] = os.exit() --\"]"
        );
    }

    #[test]
    fn only_the_guild_server() {
        assert!(is_guild_server("https://kfire.guilde-ke.fr"));
        assert!(is_guild_server(" https://KFIRE.guilde-ke.fr/ \n"));
        assert!(!is_guild_server("https://kfire.example.org"));
        assert!(!is_guild_server("https://kfire.guilde-ke.fr.evil.example"));
        assert!(!is_guild_server("not a url"));
    }

    /// Shaped like the file WoW writes (numeric keys in brackets).
    const SAVED: &str = r#"
KFireGuildeDB = {
["v"] = 1,
["version"] = "0.3.0",
["raidsInscriptions"] = {
  [4321] = { ["personnage"] = "Trayn", ["classe"] = "PRIEST", ["spe"] = "ombre", ["statut"] = "inscrit", ["quand"] = 1797100000, },
  [4322] = { ["personnage"] = "Trayn", ["classe"] = "PRIEST", ["spe"] = "", ["statut"] = "retire", ["quand"] = 1797100500, },
  [4323] = { ["personnage"] = "Trayn", ["classe"] = "PRIEST", ["spe"] = "ombre", ["statut"] = "pirate", ["quand"] = 1797100600, },
  [4324] = { ["personnage"] = "Trayn", ["classe"] = "PRIEST", ["spe"] = "", ["statut"] = "inscrit", ["quand"] = 1797100700, },
  ["abc"] = { ["personnage"] = "Trayn", ["classe"] = "PRIEST", ["spe"] = "ombre", ["statut"] = "inscrit", ["quand"] = 1, },
},
}
"#;

    #[test]
    fn signups_are_read_from_the_saved_variables() {
        let s = signups(SAVED);
        assert_eq!(
            s.len(),
            2,
            "unknown status, missing spec and bad id are dropped"
        );
        assert_eq!(
            s[0],
            Signup {
                raid: 4321,
                personnage: "Trayn".into(),
                classe: "PRIEST".into(),
                spe: "ombre".into(),
                statut: "inscrit".into(),
                quand: 1797100000,
            }
        );
        assert_eq!((s[1].raid, s[1].statut.as_str()), (4322, "retire"));
        assert_eq!(
            s[0].body(),
            json!({ "personnage": "Trayn", "classe": "PRIEST", "spe": "ombre", "statut": "inscrit", "quand": 1797100000 })
        );
        assert!(signups("KFireGuildeDB = { [\"v\"] = 1, }").is_empty());
        assert!(signups("garbage").is_empty());
    }

    #[test]
    fn only_newer_than_the_last_sent() {
        let s = signups(SAVED);
        let mut sent = BTreeMap::new();
        assert_eq!(to_send(s.clone(), &sent).len(), 2);
        sent.insert(4321, 1797100000);
        sent.insert(4322, 1797100000);
        let pending = to_send(s.clone(), &sent);
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].raid, 4322);
        sent.insert(4322, 1797100500);
        assert!(to_send(s, &sent).is_empty());
        let back = parse_sent(Some(&encode_sent(&sent)));
        assert_eq!(back, sent);
        assert!(parse_sent(Some("not json")).is_empty());
        assert!(parse_sent(None).is_empty());
    }

    #[test]
    fn the_newest_account_wins_and_raids_lua_goes_into_our_folder_only() {
        let root = std::env::temp_dir().join(format!("kfire-raids-{}", uuid::Uuid::new_v4()));
        let (ours, hand) = (root.join("_forever_"), root.join("_other_"));
        for (acc, quand) in [("111#1", 1797100000), ("222#1", 1797109999)] {
            let sv = ours
                .join("WTF")
                .join("Account")
                .join(acc)
                .join("SavedVariables");
            std::fs::create_dir_all(&sv).unwrap();
            let src = SAVED.replace("1797100000", &quand.to_string());
            std::fs::write(sv.join(guild::SAVED_FILE), src).unwrap();
        }
        let s = read_signups(&[ours.clone()]);
        assert_eq!(s.iter().find(|s| s.raid == 4321).unwrap().quand, 1797109999);
        assert!(saved_at(&[ours.clone()]).is_some());

        std::fs::create_dir_all(guild_addon::addon_dir(&ours)).unwrap();
        std::fs::write(guild_addon::addon_dir(&ours).join(addon::MARKER), "x").unwrap();
        std::fs::create_dir_all(guild_addon::addon_dir(&hand)).unwrap();
        let lua = raids_lua(None).unwrap();
        assert_eq!(write_all(&[ours.clone(), hand.clone()], &lua), 1);
        assert_eq!(
            write_all(&[ours.clone(), hand.clone()], &lua),
            0,
            "unchanged: not rewritten"
        );
        assert!(!guild_addon::addon_dir(&hand)
            .join(guild_addon::RAIDS)
            .exists());
        assert_eq!(
            std::fs::read_to_string(guild_addon::addon_dir(&ours).join(guild_addon::RAIDS))
                .unwrap(),
            lua
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
