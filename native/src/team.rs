// Team features, wire-compatible with the Electron pet: same Supabase functions
// (supabase/setup.sql), same shared-folder layout (lib/team.js), same message kinds and the
// same AES-256-GCM chat sealing (lib/chat.js). Native and Electron pets can visit each other.
//
// The team setup (code, neighbors, member id, names) is read from the Electron pet's
// settings.json; this app never writes to it. Only one of the two apps may run at a time:
// both would read (and so delete) the same inbox.
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ---------- HTTPS POST through WinHTTP (Windows' own TLS, no extra crates) ----------
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn post_json(url: &str, headers: &[(&str, &str)], body: &str) -> Result<(u32, String), String> {
    use windows_sys::Win32::Networking::WinHttp::*;
    let rest = url.strip_prefix("https://").ok_or("only https URLs are supported")?;
    let (host, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((rest, "/".into()));
    unsafe {
        let session = WinHttpOpen(wide("GigglesPet/1").as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, std::ptr::null(), std::ptr::null(), 0);
        if session.is_null() {
            return Err("WinHttpOpen failed".into());
        }
        WinHttpSetTimeouts(session, 10_000, 10_000, 10_000, 10_000);
        let close = |h: *mut core::ffi::c_void| {
            if !h.is_null() {
                WinHttpCloseHandle(h);
            }
        };
        let conn = WinHttpConnect(session, wide(host).as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0);
        let req = if conn.is_null() { std::ptr::null_mut() } else {
            WinHttpOpenRequest(conn, wide("POST").as_ptr(), wide(&path).as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null_mut(), WINHTTP_FLAG_SECURE)
        };
        let result = (|| {
            if req.is_null() {
                return Err(format!("can't reach {host}"));
            }
            let hdr: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
            let hdr = wide(&hdr);
            let b = body.as_bytes();
            if WinHttpSendRequest(req, hdr.as_ptr(), u32::MAX, b.as_ptr() as _, b.len() as u32, b.len() as u32, 0) == 0
                || WinHttpReceiveResponse(req, std::ptr::null_mut()) == 0
            {
                return Err(format!("can't reach {host}"));
            }
            let mut status: u32 = 0;
            let mut len = 4u32;
            WinHttpQueryHeaders(req, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, std::ptr::null(), &mut status as *mut u32 as _, &mut len, std::ptr::null_mut());
            let mut out = Vec::new();
            let mut buf = [0u8; 8192];
            loop {
                let mut n = 0u32;
                if WinHttpReadData(req, buf.as_mut_ptr() as _, buf.len() as u32, &mut n) == 0 || n == 0 {
                    break;
                }
                out.extend_from_slice(&buf[..n as usize]);
                if out.len() > 4 << 20 {
                    return Err("response too big".into());
                }
            }
            Ok((status, String::from_utf8_lossy(&out).into_owned()))
        })();
        close(req);
        close(conn);
        close(session);
        result
    }
}

// ---------- the Electron pet's settings (read-only) ----------
#[derive(Clone, Default)]
pub struct TeamCfg {
    pub member_id: String,
    pub owner_name: String,
    pub pet_name: String,
    pub equipped: Value,
    pub badges: Value,
    pub mode: String, // "cloud" | "folder" | ""
    pub code: String,
    pub url: String,
    pub key: String,
    pub folder: String,
    pub left: Vec<String>,
    pub right: Vec<String>,
    pub stats: (String, i64, i64), // date, today, total
}

/// The Electron pet's settings file, shared by both apps (`GIGGLES_SETTINGS` overrides it for tests).
pub fn electron_settings_path() -> PathBuf {
    match std::env::var("GIGGLES_SETTINGS") {
        Ok(p) => PathBuf::from(p),
        Err(_) => PathBuf::from(std::env::var("APPDATA").unwrap_or_default()).join("Giggles Pet").join("settings.json"),
    }
}

pub fn load_cfg() -> TeamCfg {
    let v: Value = std::fs::read_to_string(electron_settings_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    let pkg: Value = serde_json::from_str(include_str!("../../package.json")).unwrap_or(Value::Null);
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let list = |k: &str| v.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    let or = |a: String, b: &str| if a.is_empty() { pkg["teamCloud"][b].as_str().unwrap_or("").to_string() } else { a };
    let st = &v["stats"];
    TeamCfg {
        member_id: s("memberId"),
        owner_name: { let o = s("ownerName"); if o.is_empty() { "A teammate".into() } else { o } },
        pet_name: { let p = s("petName"); if p.is_empty() { "Giggles".into() } else { p } },
        equipped: v.get("equipped").cloned().unwrap_or(json!({})),
        badges: v.get("badges").cloned().unwrap_or(json!([])),
        mode: s("teamMode"),
        code: s("teamCode"),
        url: or(s("cloudUrl"), "url"),
        key: or(s("cloudKey"), "key"),
        folder: s("teamFolder"),
        left: list("neighborsLeft"),
        right: list("neighborsRight"),
        stats: (st["date"].as_str().unwrap_or("").to_string(), st["today"].as_i64().unwrap_or(0), st["total"].as_i64().unwrap_or(0)),
    }
}

// ---------- backends ----------
#[derive(Clone)]
pub enum Backend {
    Cloud { url: String, key: String, code: String },
    Folder(PathBuf),
}

#[derive(Clone, Debug)]
pub struct Member {
    pub id: String,
    pub owner_name: String,
    pub today: i64,
    pub updated_ms: i64,
}

pub struct Msg {
    pub from: String,
    pub kind: String,
    pub payload: Value,
}

const KINDS: [&str; 7] = ["visit", "return", "poke", "msg", "flyby", "recall", "thanks"];

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Local date as YYYY-MM-DD (same as JS toLocaleDateString('en-CA')).
pub fn today_str() -> String {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    let t: windows_sys::Win32::Foundation::SYSTEMTIME = t;
    format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay)
}

fn safe_id(id: &str) -> String {
    id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').take(64).collect()
}

impl Backend {
    pub fn from_cfg(c: &TeamCfg) -> Option<Backend> {
        match c.mode.as_str() {
            "cloud" if !c.url.is_empty() && !c.key.is_empty() && !c.code.is_empty() => Some(Backend::Cloud { url: c.url.clone(), key: c.key.clone(), code: c.code.clone() }),
            "folder" if !c.folder.is_empty() => Some(Backend::Folder(PathBuf::from(&c.folder).join("giggles-team"))),
            _ => None,
        }
    }

    fn rpc(&self, f: &str, body: Value) -> Result<Value, String> {
        let Backend::Cloud { url, key, .. } = self else { return Err("not cloud".into()) };
        let endpoint = format!("{}/rest/v1/rpc/{f}", url.trim().trim_end_matches('/'));
        let auth = format!("Bearer {key}");
        let (status, text) = post_json(&endpoint, &[("apikey", key), ("Authorization", &auth), ("Content-Type", "application/json")], &body.to_string())?;
        if !(200..300).contains(&status) {
            let msg = serde_json::from_str::<Value>(&text).ok().and_then(|v| v["message"].as_str().map(String::from)).unwrap_or(text);
            return Err(if msg.contains("invalid team code") { "Wrong team code".into() } else { format!("HTTP {status}: {msg}") });
        }
        Ok(if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).map_err(|e| e.to_string())? })
    }

    pub fn publish(&self, member: &Value) -> Result<(), String> {
        match self {
            Backend::Cloud { code, .. } => self.rpc("pet_publish", json!({ "p_code": code, "p_member": member })).map(|_| ()),
            Backend::Folder(dir) => {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                let id = member["id"].as_str().unwrap_or("");
                let mut m = member.clone();
                m["updatedAt"] = json!(now_ms());
                let file = dir.join(format!("{id}.json"));
                let tmp = dir.join(format!("{id}.json.tmp"));
                std::fs::write(&tmp, serde_json::to_string_pretty(&m).unwrap()).map_err(|e| e.to_string())?;
                std::fs::rename(&tmp, &file).map_err(|e| e.to_string())
            }
        }
    }

    pub fn board(&self) -> Result<Vec<Member>, String> {
        let today = today_str();
        let mut out = Vec::new();
        match self {
            Backend::Cloud { code, .. } => {
                let rows = self.rpc("pet_board", json!({ "p_code": code }))?;
                for m in rows.as_array().cloned().unwrap_or_default() {
                    let day = m["day"].as_str().unwrap_or("");
                    out.push(Member {
                        id: m["member_id"].as_str().unwrap_or("").to_string(),
                        owner_name: m["owner_name"].as_str().unwrap_or("Anonymous").chars().take(40).collect(),
                        today: if day.starts_with(&today) { m["today"].as_i64().unwrap_or(0) } else { 0 },
                        updated_ms: parse_iso_ms(m["updated_at"].as_str().unwrap_or("")),
                    });
                }
            }
            Backend::Folder(dir) => {
                for e in std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten() {
                    let p = e.path();
                    if p.extension().and_then(|x| x.to_str()) != Some("json") {
                        continue;
                    }
                    let Ok(m) = std::fs::read_to_string(&p).map(|s| serde_json::from_str::<Value>(&s).unwrap_or(Value::Null)) else { continue };
                    let Some(id) = m["id"].as_str() else { continue };
                    let updated = m["updatedAt"].as_i64().unwrap_or(0);
                    if now_ms() - updated > 30 * 24 * 3600 * 1000 {
                        continue;
                    }
                    out.push(Member {
                        id: id.to_string(),
                        owner_name: m["ownerName"].as_str().unwrap_or("Anonymous").chars().take(40).collect(),
                        today: if m["date"].as_str() == Some(today.as_str()) { m["today"].as_i64().unwrap_or(0) } else { 0 },
                        updated_ms: updated,
                    });
                }
            }
        }
        out.sort_by(|a, b| b.today.cmp(&a.today));
        Ok(out)
    }

    pub fn send(&self, from: &str, to: &str, kind: &str, payload: &Value) -> Result<(), String> {
        if !KINDS.contains(&kind) {
            return Err("unknown message kind".into());
        }
        match self {
            Backend::Cloud { code, .. } => self.rpc("pet_send", json!({ "p_code": code, "p_from": from, "p_to": to, "p_kind": kind, "p_payload": payload })).map(|_| ()),
            Backend::Folder(dir) => {
                let d = dir.join("inbox").join(safe_id(to));
                std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
                let name = format!("{}-{:06x}.json", now_ms(), rand_u32() & 0xffffff);
                let tmp = d.join(format!("{name}.tmp"));
                std::fs::write(&tmp, json!({ "from": from, "kind": kind, "payload": payload }).to_string()).map_err(|e| e.to_string())?;
                std::fs::rename(&tmp, d.join(name)).map_err(|e| e.to_string())
            }
        }
    }

    pub fn inbox(&self, me: &str) -> Result<Vec<Msg>, String> {
        match self {
            Backend::Cloud { code, .. } => {
                let rows = self.rpc("pet_inbox", json!({ "p_code": code, "p_member": me }))?;
                Ok(rows
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|r| Msg { from: r["from_member"].as_str().unwrap_or("").to_string(), kind: r["kind"].as_str().unwrap_or("").to_string(), payload: r["payload"].clone() })
                    .collect())
            }
            Backend::Folder(dir) => {
                let d = dir.join("inbox").join(safe_id(me));
                let Ok(rd) = std::fs::read_dir(&d) else { return Ok(vec![]) };
                let mut files: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().and_then(|x| x.to_str()) == Some("json")).collect();
                files.sort();
                let mut out = Vec::new();
                for p in files {
                    let Ok(m) = std::fs::read_to_string(&p).map(|s| serde_json::from_str::<Value>(&s)) else { continue };
                    let Ok(m) = m else { continue }; // half-synced: try again next time
                    let kind = m["kind"].as_str().unwrap_or("").to_string();
                    let sent: i64 = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.split('-').next()).and_then(|n| n.parse().ok()).unwrap_or(0);
                    let max_age = if kind == "msg" { 24 * 3600 * 1000 } else { 10 * 60 * 1000 };
                    if now_ms() - sent < max_age && KINDS.contains(&kind.as_str()) {
                        out.push(Msg { from: m["from"].as_str().unwrap_or("").to_string(), kind, payload: m["payload"].clone() });
                    }
                    let _ = std::fs::remove_file(&p);
                }
                Ok(out)
            }
        }
    }
}

fn parse_iso_ms(s: &str) -> i64 {
    // "2026-12-17T11:22:33.123456+00:00" -> ms since epoch (UTC); good enough for "online in the last 5 min"
    let n = |a: usize, b: usize| s.get(a..b).and_then(|x| x.parse::<i64>().ok());
    let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(se)) = (n(0, 4), n(5, 7), n(8, 10), n(11, 13), n(14, 16), n(17, 19)) else { return 0 };
    let days_from_civil = |y: i64, m: i64, d: i64| {
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
        era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
    };
    let mut ms = ((days_from_civil(y, mo, d) * 24 + h) * 60 + mi) * 60_000 + se * 1000;
    // timezone offset like +05:30 after the seconds/fraction
    if let Some(tz) = s.get(19..).and_then(|r| r.find(['+', '-']).map(|i| &r[i..])) {
        let sign = if tz.starts_with('-') { -1 } else { 1 };
        let th = tz.get(1..3).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
        let tm = tz.get(4..6).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
        ms -= sign * (th * 60 + tm) * 60_000;
    }
    ms
}

fn rand_u32() -> u32 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_i64(now_ms());
    h.finish() as u32
}

// ---------- chat (lib/chat.js) ----------
pub fn chat_secret(c: &TeamCfg) -> String {
    if c.mode == "cloud" { c.code.clone() } else { format!("folder:{}", c.folder) }
}

/// Opens a message sealed by lib/chat.js seal(): AES-256-GCM, key = scrypt(secret, 'giggles-pet-chat-v1', 32).
/// Returns the message body: { text, file? } (the file itself is fetched by the chat window).
pub fn open_chat(secret: &str, p: &Value) -> Option<Value> {
    use aes_gcm::aead::{Aead, KeyInit};
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD;
    let mut key = [0u8; 32];
    // Node's scryptSync defaults: N = 16384, r = 8, p = 1
    scrypt::scrypt(secret.as_bytes(), b"giggles-pet-chat-v1", &scrypt::Params::new(14, 8, 1, 32).ok()?, &mut key).ok()?;
    let iv = b64.decode(p["iv"].as_str()?).ok()?;
    let mut data = b64.decode(p["data"].as_str()?).ok()?;
    data.extend(b64.decode(p["tag"].as_str()?).ok()?); // aes-gcm wants ciphertext || tag
    if iv.len() != 12 {
        return None;
    }
    let plain = aes_gcm::Aes256Gcm::new_from_slice(&key).ok()?.decrypt(aes_gcm::Nonce::from_slice(&iv), data.as_ref()).ok()?;
    let body: Value = serde_json::from_slice(&plain).ok()?;
    let text: String = body["text"].as_str().unwrap_or("").chars().take(500).collect();
    if text.is_empty() && !body["file"].is_object() {
        return None;
    }
    Some(serde_json::json!({ "text": text, "file": body["file"] }))
}

/// Adds an incoming chat to the Electron pet's history so its chat window shows it later.
pub fn store_chat(from: &str, from_name: &str, body: &Value) {
    let text = body["text"].as_str().unwrap_or("");
    // in test mode (scratch team folder) never touch the real chat history
    let file = match std::env::var("GIGGLES_TEAM_FOLDER") {
        Ok(dir) => PathBuf::from(dir).join("messages.json"),
        Err(_) => electron_settings_path().with_file_name("messages.json"),
    };
    let mut items: Vec<Value> = std::fs::read_to_string(&file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let id = format!("{:08x}-{:04x}-4{:03x}-a{:03x}-{:012x}", rand_u32(), rand_u32() & 0xffff, rand_u32() & 0xfff, rand_u32() & 0xfff, (rand_u32() as u64) << 16 | (rand_u32() & 0xffff) as u64);
    let mut item = json!({ "id": id, "with": from, "withName": from_name, "dir": "in", "text": text, "at": now_ms(), "read": false });
    if body["file"].is_object() {
        item["file"] = body["file"].clone(); // lib/chat.js cleans it again when the chat window loads it
    }
    items.push(item);
    let cutoff = now_ms() - 24 * 3600 * 1000;
    items.retain(|m| m["at"].as_i64().unwrap_or(0) >= cutoff);
    let start = items.len().saturating_sub(500);
    let tmp = file.with_extension("json.tmp");
    if std::fs::write(&tmp, Value::Array(items[start..].to_vec()).to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &file);
    }
}

// ---------- background worker ----------
/// Things the UI asks the worker to send.
pub struct Outgoing {
    pub to: String,
    pub kind: &'static str,
    pub payload: Value,
}

pub enum TeamEvent {
    Inbox(Msg),
    Rank(String, bool), // message, big (confetti)
    HighFive(String),
}

pub struct Shared {
    pub board: Vec<Member>,
    pub stats: (String, i64, i64),
    pub species: String,
}

pub fn online(board: &[Member], id: &str) -> bool {
    board.iter().any(|m| m.id == id && now_ms() - m.updated_ms < 5 * 60 * 1000)
}
pub fn name_of(board: &[Member], id: &str) -> String {
    board.iter().find(|m| m.id == id).map(|m| m.owner_name.clone()).unwrap_or_else(|| "your teammate".into())
}

pub fn start_worker(be: Backend, cfg: TeamCfg, shared: Arc<Mutex<Shared>>, out_rx: Receiver<Outgoing>, tx: Sender<TeamEvent>, wake: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        let mut next_publish = Instant::now();
        let mut next_board = Instant::now();
        let mut last_rank: Option<usize> = None;
        let mut last_leader: Option<String> = None;
        loop {
            // outgoing messages first, so a throw is sent at once
            while let Ok(o) = out_rx.try_recv() {
                if let Err(e) = be.send(&cfg.member_id, &o.to, o.kind, &o.payload) {
                    eprintln!("[team] send {} failed: {e}", o.kind);
                }
            }
            if Instant::now() >= next_publish {
                next_publish = Instant::now() + Duration::from_secs(120);
                let (date, today, total, species) = {
                    let s = shared.lock().unwrap();
                    (s.stats.0.clone(), s.stats.1, s.stats.2, s.species.clone())
                };
                let me = json!({ "id": cfg.member_id, "ownerName": cfg.owner_name, "petName": cfg.pet_name, "species": species,
                                 "equipped": cfg.equipped, "badges": cfg.badges, "date": date, "today": today, "total": total });
                if let Err(e) = be.publish(&me) {
                    eprintln!("[team] publish failed: {e}");
                }
            }
            if Instant::now() >= next_board {
                next_board = Instant::now() + Duration::from_secs(60);
                if let Ok(board) = be.board() {
                    // rank nudges (like checkRank in main.js)
                    let active: Vec<&Member> = board.iter().filter(|m| m.today > 0).collect();
                    if let Some(leader) = active.first() {
                        if last_leader.as_ref().is_some_and(|l| *l != leader.id) && leader.id != cfg.member_id {
                            let _ = tx.send(TeamEvent::HighFive(leader.owner_name.clone()));
                        }
                        last_leader = Some(leader.id.clone());
                    }
                    if let Some(idx) = active.iter().position(|m| m.id == cfg.member_id).filter(|_| active.len() >= 2) {
                        if idx == 0 && last_rank != Some(0) {
                            let _ = tx.send(TeamEvent::Rank(format!("You're #1 on the team today, {}!", cfg.owner_name), true));
                        } else if last_rank.is_some_and(|r| idx > r) {
                            let p = active[idx - 1];
                            let _ = tx.send(TeamEvent::Rank(format!("{} just passed you! ({} vs {})", p.owner_name, p.today, active[idx].today), false));
                        }
                        last_rank = Some(idx);
                    }
                    shared.lock().unwrap().board = board;
                    wake();
                }
            }
            match be.inbox(&cfg.member_id) {
                Ok(msgs) if !msgs.is_empty() => {
                    for m in msgs {
                        let _ = tx.send(TeamEvent::Inbox(m));
                    }
                    wake();
                }
                Err(e) => eprintln!("[team] inbox: {e}"),
                _ => {}
            }
            // poll the inbox every 3 s, but react to outgoing messages within 100 ms
            for _ in 0..30 {
                std::thread::sleep(Duration::from_millis(100));
                if let Ok(o) = out_rx.try_recv() {
                    if let Err(e) = be.send(&cfg.member_id, &o.to, o.kind, &o.payload) {
                        eprintln!("[team] send {} failed: {e}", o.kind);
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_a_message_sealed_by_electron() {
        // produced by lib/chat.js: seal('test-code', { text: 'namaste from electron', at: 1 })
        let p: Value = serde_json::from_str(include_str!("../testdata/sealed.json")).unwrap();
        assert_eq!(open_chat("test-code", &p).and_then(|b| b["text"].as_str().map(String::from)).as_deref(), Some("namaste from electron"));
        assert_eq!(open_chat("wrong-code", &p), None);
    }

    #[test]
    fn parses_supabase_timestamps() {
        assert_eq!(parse_iso_ms("1970-01-01T00:00:01+00:00"), 1000);
        assert_eq!(parse_iso_ms("1970-01-01T05:30:00.5+05:30"), 0);
    }

    #[test]
    fn folder_backend_round_trip() {
        let dir = std::env::temp_dir().join(format!("giggles-test-{}", rand_u32()));
        let be = Backend::Folder(dir.join("giggles-team"));
        be.send("a", "b", "poke", &json!({ "byName": "A" })).unwrap();
        let got = be.inbox("b").unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].kind, "poke");
        assert!(be.inbox("b").unwrap().is_empty(), "inbox should be emptied");
        assert!(be.send("a", "b", "nope", &json!({})).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod live {
    // Read-only check against the real team (pet_board never writes). Run with: cargo test -- --ignored
    #[test]
    #[ignore]
    fn reads_the_real_board() {
        let cfg = super::load_cfg();
        let be = super::Backend::from_cfg(&cfg).expect("no team set up in the Electron pet");
        let board = be.board().expect("board");
        println!("members: {} | online now: {}", board.len(), board.iter().filter(|m| super::online(&board, &m.id)).count());
        assert!(!board.is_empty());
    }
}
