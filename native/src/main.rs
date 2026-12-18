// Giggles Pet, native: the Electron pet's look and features in a small Rust app, no browser engine.
// Each pet is a layered window; the art is baked from the Electron pet (see actor.rs, tools/bake.js).
// Settings are the Electron pet's own settings.json; its Settings / Wardrobe / Vault / Chat windows
// are opened from the menu (Electron in UI-only mode). Team visits and fights talk the same protocol.
#![windows_subsystem = "windows"]

mod actor;
mod layered;
mod baked;
mod server;
mod sound;
mod team;

use actor::{Actor, Flight, Launcher, Side, State};
use serde_json::{Value, json};
use server::PetEvent;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use layered::Mi;
use std::path::PathBuf;
use team::{Backend, Outgoing, Shared, TeamCfg, TeamEvent};
use winit::event::{ElementState, Event, MouseButton, WindowEvent};
use winit::event_loop::{EventLoopBuilder, EventLoopWindowTarget};

const VISIT_SPEED: f32 = 18.0; // px/frame needed to leave through the screen edge
const HOP_DELAY_MS: u64 = 1400; // per desk it zooms past before arriving

// ---------- settings: the Electron pet's settings.json, shared ----------
const SIZES: [(&str, f32); 5] = [("Tiny", 0.5), ("Small", 0.65), ("Medium", 0.8), ("Large", 1.0), ("Extra large", 1.25)];

struct Prefs {
    path: PathBuf,
    doc: Value,
    mtime: Option<std::time::SystemTime>,
}
impl Prefs {
    fn load() -> Prefs {
        let path = team::electron_settings_path();
        let mut p = Prefs { path, doc: json!({}), mtime: None };
        p.reload();
        p
    }
    fn read_disk(&self) -> Option<Value> {
        let text = std::fs::read_to_string(&self.path).ok()?;
        serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
    }
    fn reload(&mut self) {
        if let Some(v) = self.read_disk() {
            self.doc = v;
        }
        self.mtime = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok();
    }
    /// True (and reloaded) when another app (the Electron Settings window) changed the file.
    fn changed_on_disk(&mut self) -> bool {
        let m = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        if m.is_some() && m != self.mtime {
            self.reload();
            return true;
        }
        false
    }
    fn str(&self, k: &str) -> String {
        self.doc[k].as_str().unwrap_or("").to_string()
    }
    fn flag(&self, k: &str, default: bool) -> bool {
        self.doc[k].as_bool().unwrap_or(default)
    }
    /// 1 free shield, +1 for every 50 tasks done since shields arrived, minus the ones used up (same as main.js).
    fn shields_left(&self) -> i64 {
        let total = self.doc["stats"]["total"].as_i64().unwrap_or(0);
        let base = self.doc["shieldBase"].as_i64().unwrap_or(total);
        (1 + (total - base).max(0) / 50 - self.doc["shieldsUsed"].as_i64().unwrap_or(0)).max(0)
    }
    fn next_shield_in(&self) -> i64 {
        let total = self.doc["stats"]["total"].as_i64().unwrap_or(0);
        50 - (total - self.doc["shieldBase"].as_i64().unwrap_or(total)).max(0) % 50
    }
    fn shield_up(&self) -> bool {
        self.flag("shield", false) && self.shields_left() > 0
    }
    fn num(&self, k: &str, default: f32) -> f32 {
        self.doc[k].as_f64().map(|v| v as f32).unwrap_or(default)
    }
    fn owner(&self) -> String {
        let o = self.str("ownerName");
        if o.trim().is_empty() { "friend".into() } else { o }
    }
    /// Sets one key. Re-reads the file first so changes made by the Electron windows survive.
    fn set(&mut self, k: &str, v: Value) {
        if let Some(disk) = self.read_disk() {
            self.doc = disk;
        }
        if !self.doc.is_object() {
            self.doc = json!({});
        }
        self.doc[k] = v;
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = self.path.with_extension("json.native-tmp");
        if std::fs::write(&tmp, serde_json::to_string_pretty(&self.doc).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
        self.mtime = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok();
    }
    fn species(&self) -> String {
        let sp = self.str("species");
        if baked::SPECIES.iter().any(|(id, _)| *id == sp) { sp } else { "cat".into() }
    }
    fn scale(&self) -> f32 {
        self.num("scale", 0.65).clamp(0.3, 2.0)
    }
    /// The team setup: when any of it changes, the pet restarts to reconnect.
    fn team_key(&self) -> String {
        ["teamMode", "teamCode", "teamFolder", "cloudUrl", "cloudKey", "neighborsLeft", "neighborsRight", "memberId", "ownerName", "petName"]
            .iter()
            .map(|k| self.doc[*k].to_string())
            .collect::<Vec<_>>()
            .join("|")
    }
}

/// Fills "{owner}" in one of the pet's lines and picks one at random.
fn line(lines: &[&str], r: f32, owner: &str) -> String {
    lines[(r * lines.len() as f32) as usize % lines.len()].replace("{owner}", owner)
}

/// Opens one of the Electron pet's windows (settings, wardrobe, team, vault, chat) with Electron
/// in UI-only mode: no pet, no Claude server, no team inbox.
fn open_electron_ui(which: &str) -> Result<(), String> {
    let arg = format!("--ui={which}");
    // a dev checkout this exe was built in: <repo>/native/target/release/giggles-native.exe
    if let Ok(exe) = std::env::current_exe() {
        for dir in exe.ancestors().skip(1) {
            let electron = dir.join("node_modules").join("electron").join("dist").join("electron.exe");
            let is_repo = std::fs::read_to_string(dir.join("package.json")).map(|p| p.contains("\"name\": \"giggles-pet\"")).unwrap_or(false);
            if is_repo && electron.exists() {
                return std::process::Command::new(electron).arg(dir).arg(&arg).spawn().map(|_| ()).map_err(|e| e.to_string());
            }
        }
    }
    // the installed Electron pet, if it is new enough to know --ui
    let inst = PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_default()).join("Programs").join("giggles-pet");
    let asar = std::fs::read(inst.join("resources").join("app.asar")).unwrap_or_default();
    if asar.windows(6).any(|w| w == b"uiArg(") {
        return std::process::Command::new(inst.join("Giggles Pet.exe")).arg(&arg).spawn().map(|_| ()).map_err(|e| e.to_string());
    }
    Err("Update the Giggles Pet app to open this".into())
}

/// The bundled pet-monitor.exe (audio level, microphone, foreground app), as JSON lines.
fn start_monitor(tx: Sender<(f32, bool)>) -> Option<std::process::Child> {
    let exe = std::env::current_exe().ok()?;
    let mut spots: Vec<PathBuf> = exe.ancestors().skip(1).flat_map(|d| [d.join("pet-monitor.exe"), d.join("build").join("pet-monitor.exe")]).collect();
    spots.push(PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_default()).join("Programs").join("giggles-pet").join("resources").join("pet-monitor.exe"));
    let path = spots.into_iter().find(|p| p.exists())?;
    use std::os::windows::process::CommandExt;
    let mut child = std::process::Command::new(path).stdout(std::process::Stdio::piped()).creation_flags(0x0800_0000).spawn().ok()?; // CREATE_NO_WINDOW
    let out = child.stdout.take()?;
    std::thread::spawn(move || {
        use std::io::BufRead;
        for l in std::io::BufReader::new(out).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&l) {
                if tx.send((v["peak"].as_f64().unwrap_or(0.0) as f32, v["mic"].as_bool().unwrap_or(false))).is_err() {
                    return;
                }
            }
        }
    });
    Some(child)
}

// ---------- team state ----------
struct Team {
    cfg: TeamCfg,
    shared: Arc<Mutex<Shared>>,
    out: Sender<Outgoing>,
    rx: Receiver<TeamEvent>,
}
impl Team {
    fn send(&self, to: &str, kind: &'static str, payload: Value) {
        let _ = self.out.send(Outgoing { to: to.to_string(), kind, payload });
    }
    fn name(&self, id: &str) -> String {
        team::name_of(&self.shared.lock().unwrap().board, id)
    }
}

struct Away {
    to: String,
    to_name: String,
    side: Side,
    until: Instant,
}

enum Fight {
    None,
    Wait(Instant),
    Hop { from: (f32, f32), to: (f32, f32), start: Instant },
    Cloud(Instant),
    Shield(Instant), // bounced off our shield; sent home "reflected" when this ends
}

struct Guest {
    a: Actor,
    from: String,
    owner: String,
    pet: String,
    entered: Side,
    flyby: bool,
    leaving: bool,
    poked: bool,
    stay_until: Option<Instant>,
    weapon: String, // "" = friendly visit
    fight: Fight,
    gift: Option<String>,
    gone: bool,      // flew off-screen: drop it
    reflected: bool, // bounced off our shield: its owner's pet bonks itself
}

fn s(v: &Value, k: &str, max: usize) -> String {
    v[k].as_str().unwrap_or("").chars().take(max).collect()
}

/// Which teammate a throw reaches: harder throws go further down the row (same as main.js canVisit).
fn plan_visit(t: &Team, side: Side, speed: f32) -> Result<(String, Vec<String>), Option<String>> {
    let row = if side == Side::Left { &t.cfg.left } else { &t.cfg.right };
    if row.is_empty() || speed < VISIT_SPEED {
        return Err(None);
    }
    let board = t.shared.lock().unwrap().board.clone();
    let reach = (if speed < 45.0 { 0 } else if speed < 80.0 { 1 } else { 2 }).min(row.len() - 1);
    match (0..=reach).rev().find(|&i| team::online(&board, &row[i])) {
        Some(i) => Ok((row[i].clone(), row[..i].iter().filter(|id| team::online(&board, id)).cloned().collect())),
        None => Err(Some(team::name_of(&board, &row[0]))),
    }
}

/// Work area of the monitor our pet lives on: visitors arrive on it, and it comes home to it.
fn home_area(at: (f32, f32), w: i32, h: i32) -> windows_sys::Win32::Foundation::RECT {
    layered::work_area((at.0 + w as f32 / 2.0) as i32, (at.1 + h as f32 / 2.0) as i32)
}

fn spawn_guest(target: &EventLoopWindowTarget<()>, scale: f32, e: windows_sys::Win32::Foundation::RECT, from: &str, p: &Value, flyby: bool) -> Guest {
    let entered = if p["side"].as_str() == Some("right") { Side::Left } else { Side::Right }; // thrown right -> enters on our left
    let prop = p["equipped"]["prop"].as_str().unwrap_or("");
    let weapon = match prop {
        "bat" => "bat",
        "gloves" => "boxing gloves",
        _ if p["fight"].as_bool() == Some(true) => "punch",
        _ => "",
    };
    let species = p["species"].as_str().unwrap_or("cat");
    let mut a = Actor::new(target, species, &p["equipped"], scale, None);
    let yfrac = p["yFrac"].as_f64().unwrap_or(0.3).clamp(0.05, 0.6) as f32;
    let y = (e.top as f32 + (e.bottom - e.top) as f32 * yfrac).min((e.bottom - a.h) as f32);
    // start right at the outer edge (just inside the bounce limit) and fly inward
    let x = if entered == Side::Left { e.left as f32 - a.w as f32 * 0.2 + 1.0 } else { e.right as f32 - a.w as f32 * 0.8 - 1.0 };
    a.pos = (x, y);
    let inward = if entered == Side::Left { 1.0 } else { -1.0 };
    let (owner, pet) = (s(p, "ownerName", 40), s(p, "petName", 40));
    if flyby {
        a.vel = (75.0 * inward, -9.0);
        a.exit = Some(if entered == Side::Left { Side::Right } else { Side::Left });
        a.exit_x = if entered == Side::Left { e.right as f32 } else { e.left as f32 };
        a.say("Wheee! Going to see someone else!", format!("{owner}'s {pet}"), 1.8);
    } else {
        let speed = (p["vx"].as_f64().unwrap_or(30.0).abs() as f32).clamp(22.0, 60.0);
        a.vel = (speed * inward, (p["vy"].as_f64().unwrap_or(-8.0) as f32).clamp(-25.0, 5.0));
    }
    a.set(State::Fly);
    let gift = (!flyby).then(|| p["gift"]["id"].as_str().map(String::from)).flatten();
    Guest { a, from: from.to_string(), owner, pet, entered, flyby, leaving: false, poked: false, stay_until: None, weapon: weapon.to_string(), fight: Fight::None, gift, gone: false, reflected: false }
}

fn send_home(g: &mut Guest) {
    if g.leaving || g.flyby {
        return;
    }
    g.leaving = true;
    g.fight = Fight::None;
    g.a.hidden = false;
    g.a.drag = None;
    g.a.say(format!("Bye! Going back to {}", g.owner), "", 1.5);
    g.a.vel = (if g.entered == Side::Left { -40.0 } else { 40.0 }, -16.0);
    g.a.exit = Some(g.entered);
    let e = home_area(g.a.pos, g.a.w, g.a.h);
    g.a.exit_x = if g.entered == Side::Left { e.left as f32 } else { e.right as f32 };
    g.a.set(State::Fly);
}

fn crash_log(msg: &str) {
    let dir = PathBuf::from(std::env::var("APPDATA").unwrap_or_else(|_| ".".into())).join("Giggles Native");
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("error.log");
    if std::fs::metadata(&file).map(|m| m.len() > 512 * 1024).unwrap_or(false) {
        let _ = std::fs::rename(&file, dir.join("error.log.old"));
    }
    let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
        let _ = writeln!(f, "[{when}] v{} {msg}", env!("CARGO_PKG_VERSION"));
    }
}

/// Keeps the pet running: restarts it after a crash (and on "Restart pet", exit code 3).
/// Gives up after 5 crashes in a minute so a broken build can't loop forever.
fn supervise() -> ! {
    let exe = std::env::current_exe().expect("own path");
    let mut crashes: Vec<Instant> = Vec::new();
    loop {
        let code = std::process::Command::new(&exe).args(std::env::args_os().skip(1)).env("GIGGLES_CHILD", "1").status().map(|s| s.code().unwrap_or(-1)).unwrap_or(-1);
        match code {
            0 => std::process::exit(0),
            3 => continue, // restart asked for
            c => {
                crash_log(&format!("pet stopped with code {c}; restarting"));
                crashes.retain(|t| t.elapsed() < Duration::from_secs(60));
                crashes.push(Instant::now());
                if crashes.len() >= 5 {
                    crash_log("crashed 5 times in a minute; giving up");
                    std::process::exit(1);
                }
                std::thread::sleep(Duration::from_millis(800));
            }
        }
    }
}

fn main() {
    if std::env::var("GIGGLES_CHILD").is_err() && std::env::var("GIGGLES_NO_SUPERVISOR").is_err() {
        supervise();
    }
    std::panic::set_hook(Box::new(|info| crash_log(&format!("panic: {info}"))));
    layered::dark_menus();
    let mut prefs = Prefs::load();
    if prefs.doc["shieldBase"].is_null() {
        let t = prefs.doc["stats"]["total"].as_i64().unwrap_or(0);
        prefs.set("shieldBase", json!(t));
    }
    let mut team_key = prefs.team_key();
    let mut tcfg = team::load_cfg();
    if let Ok(dir) = std::env::var("GIGGLES_TEAM_FOLDER") {
        // testing: a scratch shared folder, a made-up member id and one neighbor on each side
        tcfg.mode = "folder".into();
        tcfg.folder = dir;
        tcfg.member_id = std::env::var("GIGGLES_MEMBER").unwrap_or_else(|_| "native-test".into());
        if let Ok(n) = std::env::var("GIGGLES_TEST_NEIGHBOR") {
            tcfg.left = vec![n.clone()];
            tcfg.right = vec![n];
        }
    }
    let today = team::today_str();
    let mut stats = tcfg.stats.clone();
    if stats.0 != today {
        stats = (today, 0, stats.2);
    }

    let event_loop = EventLoopBuilder::<()>::with_user_event().build();
    let saved = prefs.doc["position"]["x"].as_f64().zip(prefs.doc["position"]["y"].as_f64()).map(|(x, y)| (x as f32, y as f32));
    let mut host = Actor::new(&event_loop, &prefs.species(), &prefs.doc["equipped"], prefs.scale(), saved);
    // stand on the taskbar of whatever monitor the saved spot is on (the Electron window is taller)
    let wa = home_area(host.pos, host.w, host.h);
    host.pos = (host.pos.0.clamp(wa.left as f32 - host.w as f32 * 0.2, (wa.right - host.w) as f32 + host.w as f32 * 0.2), (wa.bottom - host.h) as f32);
    christmas(&mut prefs, &mut host);
    let hour = chrono_hour();
    let hi = match hour { 5..=11 => "Good morning", 12..=16 => "Good afternoon", 17..=20 => "Good evening", _ => "Coding late" };
    host.say(format!("{hi}, {}!", prefs.owner()), "", 3.5);
    let vol = |p: &Prefs| if p.flag("sound", true) { p.num("volume", 0.7) } else { 0.0 };
    sound::play("giggle", vol(&prefs));

    // Claude Code hook events
    let (tx, rx) = std::sync::mpsc::channel::<PetEvent>();
    let port = std::env::var("GIGGLES_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(47321u16);
    let proxy = event_loop.create_proxy();
    let bound = server::start(port, tx, move || {
        let _ = proxy.send_event(());
    });

    // Team: only when the Electron pet isn't running (both would read the same inbox).
    let team_ok = bound && (port == 47321 || std::env::var("GIGGLES_TEAM_FOLDER").is_ok());
    let team: Option<Team> = Backend::from_cfg(&tcfg).filter(|_| team_ok && !tcfg.member_id.is_empty()).map(|be| {
        let shared = Arc::new(Mutex::new(Shared { board: vec![], stats: stats.clone(), species: prefs.species() }));
        let (out_tx, out_rx) = std::sync::mpsc::channel();
        let (ev_tx, ev_rx) = std::sync::mpsc::channel();
        let proxy = event_loop.create_proxy();
        team::start_worker(be, tcfg.clone(), shared.clone(), out_rx, ev_tx, move || {
            let _ = proxy.send_event(());
        });
        Team { cfg: tcfg.clone(), shared, out: out_tx, rx: ev_rx }
    });
    // music & calls (pet-monitor.exe)
    let (mon_tx, mon_rx) = std::sync::mpsc::channel::<(f32, bool)>();
    let mut monitor = if prefs.flag("media", true) { start_monitor(mon_tx.clone()) } else { None };
    let (mut loud, mut quiet) = (0u32, 0u32); // monitor ticks in a row with / without sound
    let mut prefs_checked = Instant::now();
    let mut next_roam = Instant::now() + Duration::from_secs(25);
    let mut menu_pick: Option<u32> = None;

    let t0 = Instant::now();
    let mut last_event = Instant::now();
    let mut last_work = Instant::now() - Duration::from_secs(3600);
    let mut next_frame = Instant::now();
    let mut guests: Vec<Guest> = Vec::new();
    let mut pending: Vec<(Instant, String, Value, bool)> = Vec::new(); // arrival time, from, payload, flyby
    let mut away: Option<Away> = None;
    let mut launch: (f32, f32) = host.pos;
    let mut offline_note = Instant::now() - Duration::from_secs(60);
    let mut last_tick = Instant::now();
    let mut returning = false; // flying home from a visit: may not leave again until it lands
    let mut reflected_by: Option<String> = None; // their shield sent our attack back at us
    let profile = std::env::var("GIGGLES_PROFILE").is_ok();
    let (mut prof_n, mut prof_ms, mut prof_at) = (0u32, 0f64, Instant::now());

    event_loop.run(move |event, target, control_flow| {
        match event {
            Event::WindowEvent { window_id, event } if window_id == host.win.id() => match event {
                WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                    launch = host.pos;
                    if away.is_none() {
                        host.press();
                    }
                }
                WindowEvent::MouseInput { state: ElementState::Released, button: MouseButton::Left, .. } => {
                    last_event = Instant::now();
                    if let Some(a) = away.take() {
                        // the "away" card: click to call the pet back
                        if let Some(t) = &team {
                            t.send(&a.to, "recall", json!({}));
                        }
                        { return_home(&mut host, a.side, ""); returning = true; }
                    } else if !host.release() {
                        sound::play("whee", vol(&prefs)); // thrown
                    } else {
                        match host.state {
                            State::Sleep => {
                                host.set(State::Hello);
                                let r = host.rand();
                                host.say(line(baked::LINES_WAKE, r, &prefs.owner()), "", 2.0);
                            }
                            State::Attention => {
                                host.set(State::Idle);
                                host.bubble.until = Instant::now();
                            }
                            _ => {
                                host.set(State::Tickle);
                                let r = host.rand();
                                host.say(line(baked::LINES_TICKLE, r, &prefs.owner()), "", 1.5);
                                sound::play("giggle", vol(&prefs));
                            }
                        }
                    }
                }
                WindowEvent::MouseInput { state: ElementState::Released, button: MouseButton::Right, .. } => {
                    // the Electron pet's menu, item for item
                    let check = |on: bool| on;
                    let gift = prefs.str("visitGift");
                    let total = prefs.doc["stats"]["total"].as_i64().unwrap_or(0);
                    let collected: Vec<String> = prefs.doc["collected"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
                    let unlocked: Vec<usize> = (0..baked::ACCESSORIES.len()).filter(|&i| { let a = baked::ACCESSORIES[i]; collected.iter().any(|c| c == a.0) || (a.4 >= 0 && total >= a.4) }).collect();
                    let gift_emoji = gift.split_once(':').and_then(|(k, id)| if k == "treat" { baked::TREATS.iter().find(|t| t.0 == id).map(|t| t.2) } else { baked::ACCESSORIES.iter().find(|a| a.0 == id).map(|a| a.3) }).unwrap_or("");
                    let mut gifts = vec![Mi::Item(600, "No gift".into(), gift.is_empty()), Mi::Sep];
                    gifts.extend(baked::TREATS.iter().enumerate().map(|(i, t)| Mi::Item(601 + i as u32, format!("{} {}", t.2, t.1), gift == format!("treat:{}", t.0))));
                    gifts.push(Mi::Sep);
                    gifts.push(Mi::Off("Give one of your accessories:".into()));
                    gifts.extend(unlocked.iter().map(|&i| { let a = baked::ACCESSORIES[i]; Mi::Item(700 + i as u32, format!("{} {}", a.3, a.2), gift == format!("acc:{}", a.0)) }));
                    let title = format!("{}{}", prefs.str("petName"), if prefs.str("ownerName").is_empty() { String::new() } else { format!(" · {}'s pet", prefs.str("ownerName")) });
                    let items = vec![
                        Mi::Off(title),
                        Mi::Sep,
                        Mi::Item(1, "Settings ⚙️".into(), false),
                        Mi::Item(2, "Wardrobe 👕".into(), false),
                        Mi::Item(3, "Team leaderboard 🏆".into(), false),
                        Mi::Item(4, "Password vault 🔐".into(), false),
                        Mi::Item(5, "Message a teammate 💬".into(), false),
                        Mi::Sub(format!("Gift for next visit 🎁{}", if gift_emoji.is_empty() { String::new() } else { format!(" ({gift_emoji})") }), gifts),
                        match prefs.shields_left() {
                            0 => Mi::Off(format!("Shield 🛡️ ×0 (next in {} tasks)", prefs.next_shield_in())),
                            n => Mi::Item(404, format!("Shield 🛡️ ×{n} (fights bounce back)"), check(prefs.shield_up())),
                        },
                        Mi::Item(400, "Fight mode 🥊 (thrown pet fights)".into(), check(prefs.flag("fightMode", false))),
                        Mi::Sub("Size".into(), SIZES.iter().enumerate().map(|(i, (n, sc))| Mi::Item(200 + i as u32, n.to_string(), (prefs.scale() - sc).abs() < 0.01)).collect()),
                        Mi::Sub("Change pet".into(), baked::SPECIES.iter().enumerate().map(|(i, (id, name))| Mi::Item(100 + i as u32, name.to_string(), prefs.species() == *id)).collect()),
                        Mi::Sub("Have fun 🎈".into(), vec![
                            Mi::Item(501, "Feed a snack 🍪".into(), false),
                            Mi::Item(502, "Dance party 💃".into(), false),
                            Mi::Item(503, "Tell me a joke 😂".into(), false),
                            Mi::Item(504, "Give me a tip 💡".into(), false),
                            Mi::Item(505, "Motivate me 💪".into(), false),
                            Mi::Item(506, "Celebrate 🎉".into(), false),
                            Mi::Item(507, "Nap time 😴".into(), false),
                            Mi::Sep,
                            Mi::Item(410, "Cannon launch ⬅️".into(), false),
                            Mi::Item(411, "Cannon launch ➡️".into(), false),
                            Mi::Item(412, "Rocket launch ⬅️".into(), false),
                            Mi::Item(413, "Rocket launch ➡️".into(), false),
                        ]),
                        Mi::Sep,
                        Mi::Item(801, "Sound".into(), prefs.flag("sound", true)),
                        Mi::Item(802, "Walk around".into(), prefs.flag("roam", false)),
                        Mi::Item(803, "React to music & calls".into(), prefs.flag("media", true)),
                        Mi::Item(804, "Snowfall ❄️ (December)".into(), prefs.flag("snowfall", true)),
                        Mi::Sep,
                        Mi::Item(901, "Restart pet 🔄".into(), false),
                        Mi::Item(900, format!("Quit {}", prefs.str("petName")), false),
                    ];
                    menu_pick = Some(host.menu(&items));
                }
                WindowEvent::ScaleFactorChanged { scale_factor, .. } => host.set_dpi(scale_factor as f32),
                _ => {}
            },
            Event::WindowEvent { window_id, event } => {
                let Some(g) = guests.iter_mut().find(|g| g.a.win.id() == window_id) else { return };
                match event {
                    WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } if !g.leaving && g.stay_until.is_some() && matches!(g.fight, Fight::None) => g.a.press(),
                    WindowEvent::MouseInput { state: ElementState::Released, button: MouseButton::Left, .. } => {
                        if g.a.drag.is_none() {
                            return;
                        }
                        if g.a.release() {
                            tickle_guest(g, &team);
                        } else {
                            g.stay_until = Some(Instant::now() + Duration::from_secs(30)); // parked somewhere new: stay a bit longer
                        }
                    }
                    WindowEvent::MouseInput { state: ElementState::Released, button: MouseButton::Right, .. } if !g.leaving && !g.flyby => {
                        let title = format!("{}'s {}", g.owner, g.pet);
                        match g.a.menu(&[Mi::Off(title), Mi::Sep, Mi::Item(1, "Send home 🏠".into(), false), Mi::Item(2, "Tickle 😆".into(), false), Mi::Item(3, "Shake! 🌀".into(), false)]) {
                            1 => send_home(g),
                            2 => tickle_guest(g, &team),
                            3 => {
                                g.a.set(State::Dizzy);
                                g.a.say("Whoa-a-a-a!", "", 2.0);
                                g.stay_until = Some(Instant::now() + Duration::from_secs(30));
                            }
                            _ => {}
                        }
                    }
                    WindowEvent::ScaleFactorChanged { scale_factor, .. } => g.a.set_dpi(scale_factor as f32),
                    _ => {}
                }
            }
            Event::UserEvent(()) | Event::MainEventsCleared => {
                let now = Instant::now();
                // ----- Claude events -----
                while let Ok(ev) = rx.try_recv() {
                    if let PetEvent::Menu(id) = ev {
                        menu_pick = Some(id); // same path as a real right-click choice
                        continue;
                    }
                    last_event = now;
                    if std::env::var("GIGGLES_DEBUG").is_ok() {
                        eprintln!("[event] {ev:?} | state {:?} | away {} | returning {returning}", host.state, away.is_some());
                    }
                    if matches!(host.state, State::Fly | State::Drag | State::Launch) || away.is_some() {
                        if let PetEvent::Done(_) = ev {
                            bump(&mut stats, &mut prefs, &team);
                        }
                        continue;
                    }
                    host.walk_to = None;
                    match ev {
                        PetEvent::Hello => {
                            host.set(State::Hello);
                            host.say(format!("Hi {}! Let's build something 👋", prefs.owner()), "", 3.0);
                            sound::play("giggle", vol(&prefs));
                        }
                        PetEvent::Working(t) => {
                            last_work = now;
                            if !matches!(host.state, State::Done | State::Tickle | State::Hello) {
                                host.set(State::Working);
                            }
                            host.say(t, "Claude is working", 4.0);
                        }
                        PetEvent::Done(project) => {
                            last_work = now - Duration::from_secs(3600);
                            host.set(State::Done);
                            let r = host.rand();
                            host.say(line(baked::LINES_DONE, r, &prefs.owner()), project, 5.0);
                            host.burst();
                            sound::play("chime", vol(&prefs));
                            let before = prefs.shields_left();
                            bump(&mut stats, &mut prefs, &team);
                            if prefs.shields_left() > before {
                                host.say(format!("🛡️ New shield! You have {}", prefs.shields_left()), "+1 every 50 tasks", 5.0);
                            }
                        }
                        PetEvent::Attention(m) => {
                            host.set(State::Attention);
                            host.say(m, format!("Hey {}!", prefs.owner()), 30.0);
                            sound::play("ping", vol(&prefs));
                        }
                        PetEvent::Oops(tool) => host.say("Uh-oh, that failed", if tool.is_empty() { String::new() } else { format!("{tool} error") }, 3.0),
                        PetEvent::Bye => {
                            host.set(State::Idle);
                            let r = host.rand();
                            host.say(line(baked::LINES_BYE, r, &prefs.owner()), "", 2.0);
                        }
                        PetEvent::Sleep => host.set(State::Sleep),
                        PetEvent::Launch(rocket, dir) => {
                            launch = host.pos;
                            host.start_launch(if rocket { Launcher::Rocket } else { Launcher::Cannon }, dir);
                        }
                        PetEvent::Menu(_) => {}
                        PetEvent::Throw(vx) => {
                            launch = host.pos;
                            host.vel = (vx, -12.0);
                            host.exit = None;
                            host.set(State::Fly);
                        }
                    }
                }

                // ----- menu choice (from a right-click, or a test's debug-menu event) -----
                if let Some(id) = menu_pick.take() {
                        let owner = prefs.owner();
                        match id {
                            id @ 1..=5 => {
                                let which = ["settings", "wardrobe", "team", "vault", "chat"][(id - 1) as usize];
                                if let Err(e) = open_electron_ui(which) {
                                    host.say(e, "Can't open that here", 4.0);
                                }
                            }
                            600 => prefs.set("visitGift", json!("")),
                            id @ 601..=699 => {
                                if let Some(t) = baked::TREATS.get((id - 601) as usize) {
                                    prefs.set("visitGift", json!(format!("treat:{}", t.0)));
                                    host.say(format!("{} I'll take {} on my next visit!", t.2, t.1), "🎁 Gift ready", 3.5);
                                }
                            }
                            id @ 700..=799 => {
                                if let Some(a) = baked::ACCESSORIES.get((id - 700) as usize) {
                                    prefs.set("visitGift", json!(format!("acc:{}", a.0)));
                                    host.say(format!("{} I'll take {} on my next visit!", a.3, a.2), "🎁 Gift ready", 3.5);
                                }
                            }
                            id @ 100..=199 => {
                                if let Some((sp, name)) = baked::SPECIES.get((id - 100) as usize) {
                                    prefs.set("species", json!(sp));
                                    host.set_look(sp, &prefs.doc["equipped"]);
                                    if let Some(t) = &team {
                                        t.shared.lock().unwrap().species = sp.to_string();
                                    }
                                    host.set(State::Hello);
                                    host.say(format!("Ta-da! I'm {name} now"), "", 3.0);
                                    sound::play("pop", vol(&prefs));
                                }
                            }
                            id @ 200..=204 => {
                                prefs.set("scale", json!(SIZES[(id - 200) as usize].1));
                                host.resize(prefs.scale());
                            }
                            400 => {
                                let on = !prefs.flag("fightMode", false);
                                prefs.set("fightMode", json!(on));
                                host.say(if on { "🥊 Fight mode ON! Throw me at a teammate 😤" } else { "🕊️ Fight mode off. Friendly visits only" }, "🥊 Fight mode", 3.5);
                            }
                            404 => {
                            let on = !prefs.flag("shield", false) && prefs.shields_left() > 0;
                            prefs.set("shield", json!(on));
                            host.say(if on { "🛡️ Shield ON! Fights will bounce right back" } else { "Shield off" }, "🛡️ Shield", 3.5);
                        }
                        id @ 410..=413 if away.is_none() => {
                                // blasts toward that side's desk neighbours (or just across the screen)
                                let kind = if id < 412 { Launcher::Cannon } else { Launcher::Rocket };
                                launch = host.pos;
                                host.walk_to = None;
                                host.start_launch(kind, if id % 2 == 0 { -1.0 } else { 1.0 });
                                host.say("3... 2... 1...", if kind == Launcher::Cannon { "Cannon ready!" } else { "Rocket ready!" }, 1.2);
                            }
                            501 => {
                                host.set(State::Eat);
                                let r = host.rand();
                                host.say(line(baked::LINES_SNACK, r, &owner), "", 2.5);
                                sound::play("chomp", vol(&prefs));
                            }
                            502 => {
                                host.set(State::Dance);
                                host.say("💃 Dance party! 🕺", "", 3.0);
                                host.burst();
                                sound::play("tune", vol(&prefs));
                            }
                            503 => {
                                let r = host.rand();
                                let joke = line(baked::LINES_JOKES, r, &owner);
                                let secs = 2.5 + joke.chars().count() as f32 * 0.055;
                                host.say(joke, "😂 Joke time", secs);
                                sound::play("giggle", vol(&prefs));
                            }
                            504 => {
                                let r = host.rand();
                                host.say(line(baked::LINES_TIPS, r, &owner), "💡 Tip", 6.0);
                                sound::play("ping", vol(&prefs));
                            }
                            505 => {
                                let r = host.rand();
                                host.say(line(baked::LINES_QUOTES, r, &owner), "💪 Motivation", 7.0);
                            }
                            506 => {
                                host.set(State::Done);
                                let r = host.rand();
                                host.say(line(baked::LINES_DONE, r, &owner), "", 5.0);
                                host.burst();
                                sound::play("chime", vol(&prefs));
                            }
                            507 => host.set(State::Sleep),
                            801 => {
                                let on = !prefs.flag("sound", true);
                                prefs.set("sound", json!(on));
                                sound::play("pop", vol(&prefs));
                            }
                            802 => {
                                let on = !prefs.flag("roam", false);
                                prefs.set("roam", json!(on));
                            }
                            804 => {
                                let on = !prefs.flag("snowfall", true);
                                prefs.set("snowfall", json!(on));
                            }
                            803 => {
                                let on = !prefs.flag("media", true);
                                prefs.set("media", json!(on));
                                if on && monitor.is_none() {
                                    monitor = start_monitor(mon_tx.clone());
                                } else if !on {
                                    if let Some(mut m) = monitor.take() {
                                        let _ = m.kill();
                                    }
                                    if matches!(host.state, State::Music | State::Call) {
                                        host.set(State::Idle);
                                    }
                                }
                            }
                            id @ (901 | 900) => {
                                // guests go home before we quit, so their owners get them back
                                for g in guests.iter_mut() {
                                    if let Some(t) = &team {
                                        t.send(&g.from, "return", json!({ "byName": t.cfg.owner_name }));
                                    }
                                }
                                let at = if away.is_none() { host.pos } else { launch };
                                prefs.set("position", json!({ "x": at.0 as i32, "y": at.1 as i32 }));
                                if let Some(mut m) = monitor.take() {
                                    let _ = m.kill();
                                }
                                std::thread::sleep(Duration::from_millis(300)); // let the worker send them
                                std::process::exit(if id == 901 { 3 } else { 0 }); // 3: the supervisor starts us again
                            }
                            _ => {}
                        }
                }

                // ----- team events -----
                if let Some(t) = &team {
                    while let Ok(ev) = t.rx.try_recv() {
                        match ev {
                            TeamEvent::Inbox(m) => {
                                if std::env::var("GIGGLES_DEBUG").is_ok() {
                                    eprintln!("[inbox] {} from {} | away to: {:?}", m.kind, m.from, away.as_ref().map(|a| a.to.clone()));
                                }
                                let p = m.payload;
                                let by = s(&p, "byName", 40);
                                match m.kind.as_str() {
                                    "visit" | "flyby" => {
                                        let delay = p["delay"].as_u64().unwrap_or(0).min(8000);
                                        pending.push((now + Duration::from_millis(delay), m.from, p, m.kind == "flyby"));
                                    }
                                    "recall" => guests.iter_mut().filter(|g| g.from == m.from).for_each(send_home),
                                    "return" if away.as_ref().is_some_and(|a| a.to == m.from) => {
                                        let a = away.take().unwrap();
                                        return_home(&mut host, a.side, &by);
                                        returning = true;
                                        if p["reflected"].as_bool() == Some(true) {
                                            reflected_by = Some(if by.is_empty() { "Your teammate".into() } else { by.clone() }); // bonk ourselves on landing
                                        }
                                    }
                                    "poke" => host.say(format!("{} tickled me!", if by.is_empty() { "Someone".into() } else { by }), "On my visit", 3.5),
                                    "thanks" => {
                                        host.say(format!("{by} loved your gift!"), s(&p, "gift", 60), 5.0);
                                        host.burst();
                                    }
                                    "msg" => match team::open_chat(&team::chat_secret(&t.cfg), &p) {
                                        Some(body) => {
                                            let from_name = { let n = s(&p, "fromName", 40); if n.is_empty() { t.name(&m.from) } else { n } };
                                            team::store_chat(&m.from, &from_name, &body);
                                            let text = match (body["text"].as_str().unwrap_or(""), body["file"]["name"].as_str()) {
                                                ("", Some(name)) => format!("📎 {name}"),
                                                (t, Some(name)) => format!("{t}\n📎 {name}"),
                                                (t, None) => t.to_string(),
                                            };
                                            if away.is_none() {
                                                host.set(State::Hello);
                                            }
                                            host.say(text, format!("Message from {from_name}"), 12.0);
                                        }
                                        None => eprintln!("[team] message from {} sealed with another team code", m.from),
                                    },
                                    _ => {}
                                }
                            }
                            TeamEvent::Rank(msg, big) => {
                                host.say(msg, "Team leaderboard", 6.0);
                                if big {
                                    host.burst();
                                }
                            }
                            TeamEvent::HighFive(name) => {
                                if away.is_none() && matches!(host.state, State::Idle | State::Sleep) {
                                    host.set(State::Done);
                                }
                                host.say(format!("High-five! {name} is today's #1"), "Team leaderboard", 5.0);
                                host.burst();
                            }
                        }
                    }
                    // arrivals whose zoom past the desks in between is over
                    let mut i = 0;
                    while i < pending.len() {
                        if pending[i].0 > now {
                            i += 1;
                            continue;
                        }
                        let (_, from, p, flyby) = pending.remove(i);
                        if !flyby && guests.iter().filter(|g| !g.flyby).count() >= 3 {
                            t.send(&from, "return", json!({ "byName": t.cfg.owner_name })); // full house
                            continue;
                        }
                        let area = home_area(if away.is_some() { launch } else { host.pos }, host.w, host.h);
                        guests.push(spawn_guest(target, prefs.scale(), area, &from, &p, flyby));
                        if !flyby {
                            sound::play("whee", vol(&prefs));
                        }
                    }
                }

                // ----- frame pacing -----
                if now < next_frame {
                    control_flow.set_wait_until(next_frame);
                    return;
                }
                next_frame = now + Duration::from_millis(16); // steady 60 fps
                control_flow.set_wait_until(next_frame);
                // physics runs in "60 fps frames" of real elapsed time, so speed doesn't depend on the frame rate
                let fdt = (now.duration_since(last_tick).as_secs_f32() * 1000.0 / actor::FRAME).min(4.0);
                last_tick = now;
                let t = now.duration_since(t0).as_secs_f32();
                let st = now.duration_since(host.state_at).as_secs_f32();

                // ----- host timeouts -----
                match host.state {
                    State::Hello if st > 1.6 => host.set(State::Idle),
                    State::Tickle if st > 0.9 => host.set(State::Idle),
                    State::Dizzy if st > 2.2 => host.set(State::Idle),
                    State::Done if st > 4.6 => host.set(State::Idle),
                    State::Dance if st > 5.5 => host.set(State::Idle),
                    State::Eat if st > 2.4 => host.set(State::Idle),
                    State::Attention if st > 30.0 => host.set(State::Idle),
                    State::Working if now.duration_since(last_work).as_secs() > 300 => host.set(State::Idle),
                    State::Idle if now.duration_since(last_event).as_secs() > 240 && away.is_none() => host.set(State::Sleep),
                    _ => {}
                }
                // music & calls: the pet puts its headphones on
                let mut media: Option<(f32, bool)> = None;
                while let Ok(m) = mon_rx.try_recv() {
                    media = Some(m);
                }
                if let Some((peak, mic)) = media {
                    // same rules as the Electron pet: start after 2 loud ticks, stop after 4 quiet
                    // ones (music has short gaps), and ignore our own sound effects
                    let own = sound::last_played().is_some_and(|t| t.elapsed() < Duration::from_secs(4));
                    if peak > 0.015 && !own { (loud, quiet) = (loud + 1, 0) } else { (loud, quiet) = (0, quiet + 1) }
                    let calm = matches!(host.state, State::Idle | State::Sleep | State::Music | State::Call) && away.is_none();
                    if mic && calm && host.state != State::Call {
                        host.set(State::Call);
                        host.say("📞 On a call… I'll be quiet", "", 3.0);
                    } else if !mic && loud >= 2 && calm && host.state != State::Music && host.state != State::Call {
                        host.set(State::Music);
                    } else if (host.state == State::Call && !mic) || (host.state == State::Music && quiet >= 4) {
                        host.set(State::Idle);
                    }
                }
                // walk around now and then
                if now >= next_roam {
                    next_roam = now + Duration::from_secs(25);
                    if prefs.flag("roam", false) && host.state == State::Idle && host.drag.is_none() && away.is_none() && host.rand() < 0.4 {
                        let wa = home_area(host.pos, host.w, host.h);
                        let dx = (if host.rand() < 0.5 { -1.0 } else { 1.0 }) * (90.0 + host.rand() * 220.0);
                        let to = (host.pos.0 + dx).clamp(wa.left as f32, (wa.right - host.w) as f32);
                        if (to - host.pos.0).abs() > 20.0 {
                            host.walk_to = Some(to);
                            host.face_left = to < host.pos.0;
                            host.set(State::Walk);
                        }
                    }
                }
                // the Electron Settings / Wardrobe windows changed something
                if prefs_checked.elapsed() > Duration::from_secs(1) {
                    prefs_checked = Instant::now();
                    host.snow = december() && prefs.flag("snowfall", true);
                    if prefs.changed_on_disk() {
                        if prefs.team_key() != team_key {
                            team_key = prefs.team_key();
                            crash_log("team settings changed; restarting to reconnect");
                            std::process::exit(3);
                        }
                        host.set_look(&prefs.species(), &prefs.doc["equipped"]);
                        if (host.scale - prefs.scale()).abs() > 0.001 {
                            host.resize(prefs.scale());
                        }
                    }
                }
                if away.as_ref().is_some_and(|a| now >= a.until) {
                    let a = away.take().unwrap();
                    { return_home(&mut host, a.side, ""); returning = true; }
                }

                // ----- host flight (may leave the screen to visit a teammate) -----
                let mut plan: Option<(String, Vec<String>)> = None;
                let mut offline: Option<String> = None;
                let flight = {
                    let team = &team;
                    let away_now = away.is_some() || returning;
                    let plan = &mut plan;
                    let offline = &mut offline;
                    let mut may_exit = |side: Side, speed: f32| -> bool {
                        let Some(t) = team else { return false };
                        if away_now {
                            return false;
                        }
                        match plan_visit(t, side, speed) {
                            Ok(p) => {
                                *plan = Some(p);
                                true
                            }
                            Err(Some(name)) => {
                                *offline = Some(name);
                                false
                            }
                            Err(None) => false,
                        }
                    };
                    host.physics(fdt, &mut may_exit)
                };
                if let Some(name) = offline.filter(|_| offline_note.elapsed().as_secs() > 15) {
                    offline_note = now;
                    host.say(format!("{name} isn't online"), "Can't visit right now", 2.5);
                }
                match flight {
                    Flight::Exited(side, vx, vy, yfrac) => {
                        if let (Some(t), Some((to, via))) = (&team, plan.take().or_else(|| host_plan(&team, side, vx.abs()))) {
                            let look = json!({ "petName": t.cfg.pet_name, "ownerName": t.cfg.owner_name, "species": t.shared.lock().unwrap().species, "equipped": t.cfg.equipped });
                            let side_s = if side == Side::Left { "left" } else { "right" };
                            let mut payload = json!({ "side": side_s, "vx": vx, "vy": vy, "yFrac": yfrac });
                            merge(&mut payload, &look);
                            for (i, id) in via.iter().enumerate() {
                                let mut p = payload.clone();
                                p["delay"] = json!(i as u64 * HOP_DELAY_MS);
                                t.send(id, "flyby", p);
                            }
                            let mut p = payload.clone();
                            p["delay"] = json!(via.len() as u64 * HOP_DELAY_MS);
                            let gift = prefs.str("visitGift");
                            p["gift"] = match gift.split_once(':') { Some((kind, id)) => json!({ "kind": kind, "id": id }), None => Value::Null };
                            p["fight"] = json!(prefs.flag("fightMode", false));
                            t.send(&to, "visit", p);
                            if !gift.is_empty() {
                                prefs.set("visitGift", json!("")); // the gift is delivered once
                            }
                            let to_name = t.name(&to);
                            host.hidden = true;
                            host.pos = launch;
                            host.say(format!("Visiting {to_name}..."), "Click me to call back", 60.0);
                            away = Some(Away { to, to_name, side, until: now + Duration::from_secs(60) });
                        } else {
                            return_home(&mut host, side, "");
                            returning = true;
                        }
                    }
                    Flight::Landed => {
                        returning = false;
                        if let Some(by) = reflected_by.take() {
                            host.swollen_until = now + Duration::from_secs(45);
                            host.set(State::Dizzy);
                            host.say(format!("🤕 Ouch! {by}'s pet had a shield and used a reverse spell, so I bonked myself!"), "🛡️🔄 Reverse spell", 6.0);
                            sound::play("boing", vol(&prefs));
                        }
                        if host.state == State::Dizzy {
                            let r = host.rand();
                            host.say(line(baked::LINES_DIZZY, r, &prefs.owner()), "", 2.0);
                            sound::play("boing", vol(&prefs));
                        }
                        prefs.set("position", json!({ "x": host.pos.0 as i32, "y": host.pos.1 as i32 }));
                    }
                    Flight::None => {}
                }
                if let Some(a) = &away {
                    if host.bubble.until <= now + Duration::from_secs(1) {
                        let secs = a.until.saturating_duration_since(now).as_secs_f32();
                        host.say(format!("Visiting {}...", a.to_name), "Click me to call back", secs.max(1.0));
                    }
                }

                // ----- guests -----
                for g in guests.iter_mut() {
                    let gst = now.duration_since(g.a.state_at).as_secs_f32();
                    match g.a.state {
                        State::Hello if gst > 1.6 => g.a.set(State::Idle),
                        State::Tickle if gst > 0.9 => g.a.set(State::Idle),
                        State::Done if gst > 2.5 => g.a.set(State::Idle),
                        State::Dizzy if gst > 2.2 => g.a.set(State::Idle),
                        _ => {}
                    }
                    match g.a.physics(fdt, &mut |_, _| false) {
                        Flight::Landed if !g.leaving => {
                            g.a.set(State::Hello);
                            let host_name = team.as_ref().map(|t| t.cfg.owner_name.clone()).unwrap_or_default();
                            match &g.gift {
                                Some(gift) => {
                                    g.a.say(format!("Hi {host_name}! I brought you a gift: {gift}"), format!("A gift from {}", g.owner), 6.0);
                                    if let Some(t) = &team {
                                        t.send(&g.from, "thanks", json!({ "byName": t.cfg.owner_name, "gift": gift }));
                                    }
                                }
                                None => g.a.say(format!("Hi {host_name}! I'm {}", g.pet), format!("{}'s pet came to visit", g.owner), 5.0),
                            }
                            if g.stay_until.is_none() {
                                g.stay_until = Some(now + Duration::from_secs(30));
                                if !g.weapon.is_empty() {
                                    g.fight = Fight::Wait(now + Duration::from_secs(1));
                                }
                            }
                        }
                        Flight::Exited(..) => {
                            // a visitor going home tells its owner; a fly-by just passes through
                            if g.leaving {
                                if let Some(t) = &team {
                                    t.send(&g.from, "return", json!({ "byName": t.cfg.owner_name, "reflected": g.reflected }));
                                }
                            }
                            g.gone = true;
                        }
                        _ => {}
                    }
                    // ----- fight: hop next to our pet, dust cloud, then ours is bonked -----
                    match g.fight {
                        Fight::Wait(at) if now >= at => {
                            if away.is_some() || host.drag.is_some() || host.state == State::Fly {
                                g.fight = Fight::Cloud(now); // our pet is busy: skip straight to the bonk
                            } else {
                                let from_left = g.a.pos.0 + g.a.w as f32 / 2.0 < host.pos.0 + host.w as f32 / 2.0;
                                let gap = if prefs.shield_up() { 0.62 } else { 0.45 }; // stops at the shield
                                let x = if from_left { host.pos.0 - g.a.w as f32 * gap } else { host.pos.0 + host.w as f32 * gap };
                                g.fight = Fight::Hop { from: g.a.pos, to: (x, host.pos.1 + (host.h - g.a.h) as f32), start: now };
                            }
                        }
                        Fight::Hop { from, to, start } => {
                            let k = (now.duration_since(start).as_secs_f32() / 0.45).min(1.0);
                            let e = 1.0 - (1.0 - k).powi(3);
                            g.a.pos = (from.0 + (to.0 - from.0) * e, from.1 + (to.1 - from.1) * e - (k * std::f32::consts::PI).sin() * 60.0);
                            if k >= 1.0 && prefs.shield_up() {
                                // each blocked fight breaks one shield
                                let used = prefs.doc["shieldsUsed"].as_i64().unwrap_or(0) + 1;
                                prefs.set("shieldsUsed", json!(used));
                                let left = prefs.shields_left();
                                if left == 0 {
                                    prefs.set("shield", json!(false));
                                }
                                let sub = if left > 0 { format!("🔄 Reverse spell · 🛡️ {left} left") } else { format!("🔄 Reverse spell · Shield broke! Next in {} tasks", prefs.next_shield_in()) };
                                host.shield_until = now + Duration::from_millis(1600);
                                host.set(State::Hello);
                                host.say(format!("🛡️ Shield up! {}'s {} bounced right off!", g.owner, g.pet), sub, 4.0);
                                g.a.set(State::Dizzy);
                                g.a.say("Boing?! A shield! 😵", format!("{}'s {}", g.owner, g.pet), 1.6);
                                sound::play("boing", vol(&prefs));
                                g.fight = Fight::Shield(now + Duration::from_millis(1600));
                            } else if k >= 1.0 {
                                host.cloud_until = now + Duration::from_millis(2400);
                                host.cloud_side = if g.a.pos.0 < host.pos.0 { -1.0 } else { 1.0 };
                                host.bubble.until = now;
                                g.a.hidden = true; // both pets are "inside" the cloud
                                g.a.bubble.until = now;
                                g.fight = Fight::Cloud(now + Duration::from_millis(2400));
                            }
                        }
                        Fight::Shield(until) if now >= until => {
                            g.fight = Fight::None;
                            g.reflected = true;
                            send_home(g);
                        }
                        Fight::Cloud(until) if now >= until => {
                            g.fight = Fight::None;
                            g.a.hidden = false;
                            g.a.set(State::Done); // the winner cheers; the story is in our pet's bubble
                            host.swollen_until = now + Duration::from_secs(45);
                            host.set(State::Dizzy);
                            sound::play("boing", vol(&prefs));
                            let article = if g.weapon == "punch" { "a" } else { "the" };
                            host.say(format!("Ouch! {}'s {} bonked me with {article} {}!", g.owner, g.pet, g.weapon), "BONK!", 5.0);
                        }
                        _ => {}
                    }
                    if !g.leaving && g.stay_until.is_some_and(|u| now >= u) && matches!(g.fight, Fight::None) {
                        send_home(g);
                    }
                }
                guests.retain(|g| !g.gone);

                // ----- render -----
                let p0 = Instant::now();
                let cur = layered::cursor();
                host.frame(t, cur);
                for g in guests.iter_mut() {
                    g.a.frame(t + 1.7, cur);
                }
                if profile {
                    prof_ms += p0.elapsed().as_secs_f64() * 1e3;
                    prof_n += 1;
                    if prof_at.elapsed().as_secs() >= 2 {
                        eprintln!("[prof] {:.0} fps, {:.2} ms/frame render, {} guest(s)", prof_n as f64 / prof_at.elapsed().as_secs_f64(), prof_ms / prof_n as f64, guests.len());
                        (prof_n, prof_ms, prof_at) = (0, 0.0, Instant::now());
                    }
                }
            }
            _ => {}
        }
    });
}

fn chrono_hour() -> u16 {
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    let t: windows_sys::Win32::Foundation::SYSTEMTIME = t;
    t.wHour
}

fn tickle_guest(g: &mut Guest, team: &Option<Team>) {
    g.a.set(State::Tickle);
    g.a.say("hehe! that tickles!", format!("{}'s {}", g.owner, g.pet), 1.5);
    if !g.poked {
        g.poked = true; // one "tickled" message per visit
        if let Some(t) = team {
            t.send(&g.from, "poke", json!({ "byName": t.cfg.owner_name }));
        }
    }
}

fn host_plan(team: &Option<Team>, side: Side, speed: f32) -> Option<(String, Vec<String>)> {
    team.as_ref().and_then(|t| plan_visit(t, side, speed.max(VISIT_SPEED)).ok())
}

fn merge(a: &mut Value, b: &Value) {
    if let (Some(a), Some(b)) = (a.as_object_mut(), b.as_object()) {
        for (k, v) in b {
            a.insert(k.clone(), v.clone());
        }
    }
}

/// Our pet flies back in from the edge it left through.
fn return_home(host: &mut Actor, side: Side, by: &str) {
    let e = home_area(host.pos, host.w, host.h); // host.pos is still the launch spot
    host.hidden = false;
    host.drag = None;
    host.exit = None;
    host.pos = (if side == Side::Left { e.left as f32 - host.w as f32 * 0.2 + 1.0 } else { e.right as f32 - host.w as f32 * 0.8 - 1.0 }, e.top as f32 + (e.bottom - e.top) as f32 * 0.25);
    host.vel = (if side == Side::Left { 18.0 } else { -18.0 }, -14.0); // gentle: lands near the edge it came from
    host.set(State::Fly);
    host.say("I'm back!", if by.is_empty() { String::new() } else { format!("{by} sent me home") }, 3.0);
}

fn december() -> bool {
    team::today_str().get(5..7) == Some("12")
}

/// December: collect the Christmas outfit for good and wear it (main.js checkFestival does the same).
/// shortcut: only Christmas, checked at start; the Electron app also handles Diwali, Holi, New Year and Independence Day.
fn christmas(prefs: &mut Prefs, host: &mut Actor) {
    const ITEMS: [(&str, &str); 4] = [("santa", "head"), ("gift", "prop"), ("sweater", "body"), ("bells", "neck")];
    if !december() {
        return;
    }
    let mut collected: Vec<Value> = prefs.doc["collected"].as_array().cloned().unwrap_or_default();
    let fresh: Vec<&(&str, &str)> = ITEMS.iter().filter(|(id, _)| !collected.iter().any(|c| c.as_str() == Some(id))).collect();
    if fresh.is_empty() {
        return;
    }
    let mut eq = if prefs.doc["equipped"].is_object() { prefs.doc["equipped"].clone() } else { json!({}) };
    for (id, slot) in ITEMS {
        eq[slot] = json!(id);
    }
    collected.extend(fresh.iter().map(|(id, _)| json!(id)));
    prefs.set("collected", Value::Array(collected));
    prefs.set("equipped", eq);
    host.set_look(&prefs.species(), &prefs.doc["equipped"]);
    host.say(format!("Merry Christmas, {}! 🎄", prefs.owner()), "🎁 Santa hat + gift + sweater + jingle bells", 6.0);
}

/// One more Claude task done today (shared with the team leaderboard).
fn bump(stats: &mut (String, i64, i64), prefs: &mut Prefs, team: &Option<Team>) {
    let today = team::today_str();
    *stats = if stats.0 == today { (today, stats.1 + 1, stats.2 + 1) } else { (today, 1, stats.2 + 1) };
    prefs.set("stats", json!({ "date": stats.0, "today": stats.1, "total": stats.2 }));
    if let Some(t) = team {
        t.shared.lock().unwrap().stats = stats.clone();
    }
}
