// Same local endpoint as the Electron pet (POST /event on 127.0.0.1:47321, or GIGGLES_PORT),
// so the existing Claude Code hook (pet-hook.exe / hooks/pet-hook.js) works unchanged.
use std::io::Read;
use std::sync::mpsc::Sender;

#[derive(Debug, Clone)]
pub enum PetEvent {
    Hello,
    Working(String),
    Done(String),
    Attention(String),
    Oops(String),
    Bye,
    Sleep,
    Throw(f32), // test mode only: throw the pet sideways at this speed
    Launch(bool, f32), // test mode only: rocket?, direction
    Menu(u32),         // test mode only: pick this right-click menu item
}

fn tool_text(tool: &str) -> String {
    match tool {
        "Bash" | "PowerShell" => "Running a command...",
        "Edit" | "MultiEdit" => "Editing code...",
        "Write" => "Writing a file...",
        "Read" => "Reading files...",
        "Grep" | "Glob" => "Searching...",
        "WebFetch" | "WebSearch" => "Browsing the web...",
        "" => "Working...",
        _ => "Working...",
    }
    .to_string()
}

pub fn map(v: &serde_json::Value) -> Option<PetEvent> {
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let project = s("cwd").replace('\\', "/").rsplit('/').next().unwrap_or("").to_string();
    let name = { let n = s("hook_event_name"); if n.is_empty() { s("event") } else { n } };
    Some(match name.as_str() {
        "SessionStart" | "hello" => PetEvent::Hello,
        "UserPromptSubmit" => PetEvent::Working("Thinking...".into()),
        "PreToolUse" | "working" => PetEvent::Working(tool_text(&s("tool_name"))),
        "Stop" | "done" => PetEvent::Done(project),
        "Notification" | "attention" => {
            let m = s("message");
            PetEvent::Attention(if m.is_empty() { "Claude needs you!".into() } else { m })
        }
        "PostToolUseFailure" => PetEvent::Oops(s("tool_name")),
        "SessionEnd" => PetEvent::Bye,
        "sleep" => PetEvent::Sleep,
        "debug-launch" if std::env::var("GIGGLES_TEAM_FOLDER").is_ok() || std::env::var("GIGGLES_DEBUG_THROW").is_ok() => {
            PetEvent::Launch(s("kind") == "rocket", if v["speed"].as_f64().unwrap_or(-1.0) < 0.0 { -1.0 } else { 1.0 })
        }
        "debug-menu" if std::env::var("GIGGLES_TEAM_FOLDER").is_ok() || std::env::var("GIGGLES_DEBUG_THROW").is_ok() => PetEvent::Menu(v["id"].as_u64().unwrap_or(0) as u32),
        "debug-throw" if std::env::var("GIGGLES_TEAM_FOLDER").is_ok() || std::env::var("GIGGLES_DEBUG_THROW").is_ok() => PetEvent::Throw(v["speed"].as_f64().unwrap_or(40.0) as f32),
        _ => return None,
    })
}

/// Returns false when the port is taken (usually: the Electron pet is running).
pub fn start(port: u16, tx: Sender<PetEvent>, wake: impl Fn() + Send + 'static) -> bool {
    let server = match tiny_http::Server::http(("127.0.0.1", port)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[giggles] port {port} busy ({e}); Claude events disabled");
            return false;
        }
    };
    std::thread::spawn(move || {
        for mut req in server.incoming_requests() {
            let mut body = String::new();
            if req.url() == "/event" {
                let _ = req.as_reader().take(64 * 1024).read_to_string(&mut body);
                if let Some(ev) = serde_json::from_str::<serde_json::Value>(&body).ok().as_ref().and_then(map) {
                    if tx.send(ev).is_err() {
                        return;
                    }
                    wake();
                }
            }
            let _ = req.respond(tiny_http::Response::empty(204));
        }
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn maps_hook_events() {
        let v = serde_json::json!({ "hook_event_name": "Stop", "cwd": "D:\\work\\demo" });
        assert!(matches!(map(&v), Some(PetEvent::Done(p)) if p == "demo"));
        let v = serde_json::json!({ "hook_event_name": "PreToolUse", "tool_name": "Edit" });
        assert!(matches!(map(&v), Some(PetEvent::Working(t)) if t == "Editing code..."));
        assert!(map(&serde_json::json!({ "hook_event_name": "Nope" })).is_none());
    }
}
