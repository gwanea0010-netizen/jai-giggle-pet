// One pet in one layered window: our own pet, or a teammate's pet visiting this screen.
// The art is the Electron pet's own SVG, baked into layers by tools/bake.js; here the layers
// are animated like a 2D sprite rig (body, arms, eyes, mouth, props) and composited on the CPU.
use crate::baked;
use crate::layered::{self, Layered, Mi};
use serde_json::Value;
use std::collections::VecDeque;
use std::f32::consts::PI;
use std::time::{Duration, Instant};
use tiny_skia::{Color, FillRule, FilterQuality, Paint, PathBuilder, Pixmap, PixmapPaint, Rect, Stroke, Transform};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event_loop::EventLoopWindowTarget;
use winit::platform::windows::{WindowBuilderExtWindows, WindowExtWindows};
use winit::window::{Window, WindowBuilder, WindowLevel};

pub const FRAME: f32 = 1000.0 / 60.0;
/// Display size: SVG units -> px at scale 1 (the Electron pet's own size), and the window in SVG units.
const PX_PER_UNIT: f32 = 1.3; // so Electron's "Small" (0.65) is the same ~130 px pet
const WIN_W: f32 = 250.0;
const WIN_H: f32 = 300.0;
const GROUND: f32 = 186.0; // SVG y that sits on the window's bottom edge (the taskbar)

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Idle,
    Hello,
    Working,
    Done,
    Attention,
    Sleep,
    Tickle,
    Dizzy,
    Fly,
    Drag,
    Launch, // climbing into the cannon / onto the rocket
    Walk,   // strolling along the taskbar (walk_to)
    Dance,
    Eat,
    Music, // music is playing on the PC
    Call,  // the microphone is in use
}

pub struct Bubble {
    pub text: String,
    pub sub: String,
    pub until: Instant,
}

struct Particle {
    pos: (f32, f32), // window px
    vel: (f32, f32),
    rot: f32,
    spin: f32,
    life: f32,
    color: u32,
}

pub struct Drag {
    pub off: (i32, i32),
    pub start: (i32, i32),
    pub moved: bool,
    pub hist: VecDeque<(Instant, f32, f32)>,
}

/// What a frame of flight produced.
pub enum Flight {
    None,
    Landed,
    Exited(Side, f32, f32, f32), // side, vx, vy, y as a fraction of the work-area height
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Side {
    Left,
    Right,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Launcher {
    Cannon,
    Rocket,
}
const LAUNCH_SECS: f32 = 1.2;

pub fn window_size(scale: f32, dpi: f32) -> (i32, i32) {
    let k = PX_PER_UNIT * scale * dpi;
    ((WIN_W * k).round() as i32, (WIN_H * k).round() as i32)
}

/// A baked layer, pre-scaled to the display size and cropped to its visible pixels.
struct Layer {
    pix: Pixmap,
    at: (f32, f32), // top-left in SVG units
}

/// Loads one baked layer at `k` px per SVG unit.
fn load(species: &str, name: &str, k: f32) -> Option<Layer> {
    let src = Pixmap::decode_png(baked::layer(species, name)?).ok()?;
    // visible bounds
    let (w, h) = (src.width() as usize, src.height() as usize);
    let data = src.data();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if data[(y * w + x) * 4 + 3] != 0 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    if x1 < x0 {
        return None;
    }
    let f = k / baked::PX_PER_UNIT;
    let (cw, ch) = (((x1 - x0 + 3) as f32 * f).ceil() as u32, ((y1 - y0 + 3) as f32 * f).ceil() as u32);
    let mut pix = Pixmap::new(cw.max(1), ch.max(1))?;
    let paint = PixmapPaint { quality: FilterQuality::Bicubic, ..Default::default() };
    pix.draw_pixmap(0, 0, src.as_ref(), &paint, Transform::from_translate(-(x0 as f32) + 1.0, -(y0 as f32) + 1.0).post_scale(f, f), None);
    let unit = |p: usize| (p as f32 - 1.0 - baked::ORIGIN) / baked::PX_PER_UNIT;
    Some(Layer { pix, at: (unit(x0), unit(y0)) })
}

/// All layers for one look. Missing ones (other species' parts, unequipped items) are None.
struct Rig {
    k: f32,
    shadow: Option<Layer>,
    back: Option<Layer>,
    body: Option<Layer>,
    eyes: [Option<Layer>; 4], // open, happy, closed, dizzy
    pupils: Option<Layer>,
    mouths: [Option<Layer>; 4], // smile, grin, o, flat
    arm_l: Option<Layer>,
    arm_r: Option<Layer>,
    front: Option<Layer>,
    laptop: Option<Layer>,
    zzz: Option<Layer>,
    exclaim: Option<Layer>,
    lump: Option<Layer>,
    sparkles: Option<Layer>,
    phones: Option<Layer>,
    mic: Option<Layer>,
    notes: Option<Layer>,
    cookie: Option<Layer>,
    acc_back: Vec<Layer>,  // behind the body (cape)
    acc_body: Vec<Layer>,  // outfit, neck
    acc_head: Vec<Layer>,  // face and head items
    acc_ground: Vec<Layer>, // props that stand next to the pet
}

impl Rig {
    fn new(species: &str, equipped: &Value, k: f32) -> Rig {
        let sp = if baked::SPECIES.iter().any(|(id, _)| *id == species) { species } else { "cat" };
        let l = |n: &str| load(sp, n, k);
        let eq = |slot: &str| equipped[slot].as_str().unwrap_or("").to_string();
        let prop = eq("prop");
        let arm = |side: &str| match prop.as_str() {
            "gloves" => l(&format!("arm_{side}_gloves")),
            "bat" if side == "r" => l("arm_r_bat"),
            _ => l(&format!("arm_{side}")),
        };
        let accs = |slots: &[&str], back: bool| -> Vec<Layer> {
            slots.iter().filter_map(|s| { let id = eq(s); (!id.is_empty()).then(|| l(&format!("acc_{id}{}", if back { "_back" } else { "" }))).flatten() }).collect()
        };
        Rig {
            k,
            shadow: l("shadow"),
            back: l("back"),
            body: l("body"),
            eyes: [l("eyes_open"), l("eyes_happy"), l("eyes_closed"), l("eyes_dizzy")],
            pupils: l("pupils"),
            mouths: [l("mouth_smile"), l("mouth_grin"), l("mouth_o"), l("mouth_flat")],
            arm_l: arm("l"),
            arm_r: arm("r"),
            front: l("front"),
            laptop: l("laptop"),
            zzz: l("zzz"),
            exclaim: l("exclaim"),
            lump: l("lump"),
            sparkles: l("sparkles"),
            phones: l("phones"),
            mic: l("mic"),
            notes: l("notes"),
            cookie: l("cookie"),
            acc_back: accs(&["neck", "head", "body"], true),
            acc_body: accs(&["body", "neck"], false),
            acc_head: accs(&["face", "head"], false),
            acc_ground: ["diya", "gift", "flag"].iter().filter(|p| **p == prop).filter_map(|p| l(&format!("acc_{p}"))).collect(),
        }
    }
}

fn rgba(c: u32, a: u8) -> Color {
    Color::from_rgba8((c >> 16) as u8, (c >> 8) as u8, c as u8, a)
}

/// Rotation by `deg` around (cx, cy), in SVG units (y down: positive = clockwise on screen).
fn rot(deg: f32, cx: f32, cy: f32) -> Transform {
    Transform::from_rotate_at(deg, cx, cy)
}

pub struct Actor {
    pub win: Window,
    lw: Layered,
    canvas: Pixmap,
    rig: Rig,
    species: String,
    equipped: Value,
    confetti: Vec<Particle>,
    pub launch: Option<(Launcher, f32, Instant)>, // kind, direction (-1 left, +1 right), started
    pub rocket: Option<f32>,                       // riding the rocket in this direction
    pub scale: f32,
    pub dpi: f32,
    pub w: i32,
    pub h: i32,
    pub pos: (f32, f32),
    pub vel: (f32, f32),
    pub state: State,
    pub state_at: Instant,
    pub bubble: Bubble,
    pub drag: Option<Drag>,
    pub hidden: bool,           // pet not drawn (away on a visit, or inside a fight cloud)
    pub swollen_until: Instant, // puffed up after a fight
    pub shield_until: Instant,  // glowing shield (a fight bounced off)
    pub snow: bool,             // December snowfall around the pet
    pub cloud_until: Instant,   // fight dust cloud
    pub cloud_side: f32,        // -1: the attacker is on our left, +1: on our right
    pub exit: Option<Side>,     // flying off-screen through this side
    pub exit_x: f32,            // ...past this screen x (the monitor edge it left through)
    pub walk_to: Option<f32>,   // walking to this screen x
    pub face_left: bool,
    tilt: f32,
    look: (f32, f32),
    next_blink: Instant,
    blink_until: Instant,
    last_frame: Instant,
    shown: bool,
    rng: u32,
}

impl Actor {
    pub fn new(target: &EventLoopWindowTarget<()>, species: &str, equipped: &Value, scale: f32, pos: Option<(f32, f32)>) -> Actor {
        let win = WindowBuilder::new()
            .with_title("Giggles")
            .with_decorations(false)
            .with_resizable(false)
            .with_visible(false)
            .with_skip_taskbar(true)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_inner_size(PhysicalSize::new(200, 260))
            .build(target)
            .expect("pet window");
        let hwnd = win.hwnd() as isize;
        let dpi = layered::dpi_scale(hwnd);
        let (w, h) = window_size(scale, dpi);
        let wa = layered::work_area(0, 0);
        let pos = pos.unwrap_or(((wa.right - w - 40) as f32, (wa.bottom - h) as f32));
        win.set_outer_position(PhysicalPosition::new(pos.0 as i32, pos.1 as i32));
        let now = Instant::now();
        Actor {
            lw: Layered::new(hwnd, w, h, dpi),
            canvas: Pixmap::new(w as u32, h as u32).expect("canvas"),
            rig: Rig::new(species, equipped, PX_PER_UNIT * scale * dpi),
            species: species.to_string(),
            equipped: equipped.clone(),
            win,
            confetti: Vec::new(),
            launch: None,
            rocket: None,
            scale,
            dpi,
            w,
            h,
            pos,
            vel: (0.0, 0.0),
            state: State::Hello,
            state_at: now,
            bubble: Bubble { text: String::new(), sub: String::new(), until: now },
            drag: None,
            hidden: false,
            snow: false,
            swollen_until: now,
            shield_until: now,
            cloud_until: now,
            cloud_side: 1.0,
            exit: None,
            exit_x: 0.0,
            walk_to: None,
            face_left: false,
            tilt: 0.0,
            look: (0.0, 0.0),
            next_blink: now + Duration::from_millis(2500),
            blink_until: now,
            last_frame: now,
            shown: false,
            rng: (hwnd as u32) | 1,
        }
    }

    pub fn rand(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        self.rng as f32 / u32::MAX as f32
    }

    pub fn set(&mut self, s: State) {
        self.state = s;
        self.state_at = Instant::now();
    }

    pub fn say(&mut self, text: impl Into<String>, sub: impl Into<String>, secs: f32) {
        self.bubble = Bubble { text: text.into(), sub: sub.into(), until: Instant::now() + Duration::from_secs_f32(secs) };
    }

    pub fn set_look(&mut self, species: &str, equipped: &Value) {
        self.species = species.to_string();
        self.equipped = equipped.clone();
        self.rig = Rig::new(species, equipped, self.rig.k);
    }

    pub fn resize(&mut self, scale: f32) {
        self.scale = scale;
        let (nw, nh) = window_size(scale, self.dpi);
        self.pos = (self.pos.0 + ((self.w - nw) / 2) as f32, self.pos.1 + (self.h - nh) as f32); // keep the feet in place
        (self.w, self.h) = (nw, nh);
        self.lw.resize(nw, nh);
        self.canvas = Pixmap::new(nw as u32, nh as u32).expect("canvas");
        self.rig = Rig::new(&self.species, &self.equipped, PX_PER_UNIT * scale * self.dpi);
    }

    pub fn set_dpi(&mut self, dpi: f32) {
        self.dpi = dpi;
        let s = self.scale;
        self.resize(s);
    }

    pub fn burst(&mut self) {
        let palette = [0xff5e7eu32, 0xffd23f, 0x4ff3ff, 0x3ddc84, 0xa78bfa, 0xff9f43];
        let (cx, cy) = (self.w as f32 / 2.0, self.h as f32 * 0.62);
        let k = self.rig.k;
        self.confetti = (0..36)
            .map(|i| {
                let (a, b, c) = (self.rand(), self.rand(), self.rand());
                Particle { pos: (cx, cy), vel: ((a - 0.5) * 9.0 * k, -(4.0 + b * 6.0) * k), rot: c * 6.0, spin: (a - 0.5) * 0.4, life: 1.0, color: palette[i % palette.len()] }
            })
            .collect();
    }

    pub fn swollen(&self) -> bool {
        self.swollen_until > Instant::now()
    }

    /// The pet climbs into a cannon or onto a rocket, then blasts off sideways.
    pub fn start_launch(&mut self, kind: Launcher, dir: f32) {
        self.drag = None;
        self.exit = None;
        self.rocket = None;
        self.launch = Some((kind, dir, Instant::now()));
        self.set(State::Launch);
    }

    /// Mouse down on the pet.
    pub fn press(&mut self) {
        if self.launch.is_some() {
            return;
        }
        let c = layered::cursor();
        self.drag = Some(Drag { off: (c.0 - self.pos.0 as i32, c.1 - self.pos.1 as i32), start: c, moved: false, hist: VecDeque::new() });
    }

    /// Mouse up. Returns true for a plain click (no drag); after a drag the pet is thrown.
    pub fn release(&mut self) -> bool {
        let Some(d) = self.drag.take() else { return false };
        if !d.moved {
            return true;
        }
        // throw: velocity from the last ~90 ms of the drag, in px per 60 fps frame
        let now = Instant::now();
        let recent: Vec<_> = d.hist.iter().filter(|(t, _, _)| now.duration_since(*t).as_millis() < 90).collect();
        self.vel = match (recent.first(), recent.last()) {
            (Some((ta, xa, ya)), Some((tb, xb, yb))) if recent.len() >= 2 => {
                let ms = tb.duration_since(*ta).as_secs_f32() * 1000.0;
                if ms > 1.0 { (((xb - xa) / ms * FRAME).clamp(-130.0, 130.0), ((yb - ya) / ms * FRAME).clamp(-130.0, 130.0)) } else { (0.0, 0.0) }
            }
            _ => (0.0, 0.0),
        };
        self.exit = None;
        self.rocket = None;
        self.set(State::Fly);
        false
    }

    /// Drag and flight for one frame. `may_exit(side, speed)` lets the pet leave through the
    /// outer left/right edge instead of bouncing (visits).
    pub fn physics(&mut self, dt: f32, may_exit: &mut dyn FnMut(Side, f32) -> bool) -> Flight {
        let now = Instant::now();
        let cur = layered::cursor();
        if let Some((kind, dir, at)) = self.launch {
            if now.duration_since(at).as_secs_f32() < LAUNCH_SECS {
                return Flight::None;
            }
            // blast off: fast enough to reach the farthest desk in the row
            self.launch = None;
            self.vel = if kind == Launcher::Cannon { (dir * 105.0, -34.0) } else { (dir * 88.0, -10.0) };
            self.rocket = (kind == Launcher::Rocket).then_some(dir);
            self.burst();
            self.set(State::Fly);
        }
        if let Some(d) = self.drag.as_mut() {
            if !d.moved && ((cur.0 - d.start.0).abs() + (cur.1 - d.start.1).abs()) > 5 {
                d.moved = true;
                self.state = State::Drag;
                self.state_at = now;
            }
            if d.moved {
                self.pos = ((cur.0 - d.off.0) as f32, (cur.1 - d.off.1) as f32);
                d.hist.push_back((now, self.pos.0, self.pos.1));
                while d.hist.len() > 12 {
                    d.hist.pop_front();
                }
            }
            return Flight::None;
        }
        if let (State::Walk, Some(to)) = (self.state, self.walk_to) {
            let step = 2.0 * dt * (to - self.pos.0).signum();
            if (to - self.pos.0).abs() <= step.abs() {
                self.pos.0 = to;
                self.walk_to = None;
                self.face_left = false;
                self.set(State::Idle);
            } else {
                self.pos.0 += step;
            }
            return Flight::None;
        }
        if self.state != State::Fly {
            return Flight::None;
        }
        // Flights stay on the monitor the pet is on: crossing to a monitor with different
        // scaling resizes the window under us (and visits leave through this monitor's edge).
        let (fw, fh) = (self.w as f32, self.h as f32);
        let home = layered::work_area((self.pos.0 + fw / 2.0) as i32, (self.pos.1 + fh / 2.0) as i32);
        let (left, right, top) = (home.left as f32, home.right as f32, home.top as f32);
        self.vel.1 += if self.rocket.is_some() { 0.12 } else { 0.9 } * dt; // the rocket carries it almost level
        self.pos.0 += self.vel.0 * dt;
        self.pos.1 += self.vel.1 * dt;
        if let Some(side) = self.exit {
            // keep flying until fully past the outer edge
            if (side == Side::Left && self.pos.0 < self.exit_x - fw) || (side == Side::Right && self.pos.0 > self.exit_x) {
                let wa = layered::work_area(self.exit_x as i32 + if side == Side::Left { 1 } else { -1 }, (self.pos.1 + fh / 2.0) as i32);
                let yfrac = ((self.pos.1 - wa.top as f32) / (wa.bottom - wa.top) as f32).clamp(0.0, 0.9);
                self.exit = None;
                self.set(State::Idle);
                return Flight::Exited(side, self.vel.0, self.vel.1, yfrac);
            }
            self.pos.1 = self.pos.1.min(top + 4000.0);
            return Flight::None;
        }
        for (side, hit) in [(Side::Left, self.pos.0 < left - fw * 0.2), (Side::Right, self.pos.0 > right - fw * 0.8)] {
            if !hit {
                continue;
            }
            if may_exit(side, self.vel.0.abs()) {
                self.exit = Some(side);
                self.exit_x = if side == Side::Left { left } else { right };
                return Flight::None;
            }
            self.pos.0 = if side == Side::Left { left - fw * 0.2 } else { right - fw * 0.8 };
            self.vel.0 = -self.vel.0 * 0.72;
            if self.rocket.take().is_some() {
                self.burst(); // the rocket pops against the wall
            }
        }
        if self.pos.1 < top - fh * 0.35 {
            self.pos.1 = top - fh * 0.35;
            self.vel.1 = self.vel.1.abs() * 0.4;
        }
        let wa = layered::work_area((self.pos.0 + fw / 2.0) as i32, (self.pos.1 + fh / 2.0) as i32);
        let floor = (wa.bottom - self.h) as f32;
        if self.pos.1 >= floor {
            self.pos.1 = floor;
            if self.vel.1 > 7.0 {
                self.vel.1 = -self.vel.1 * 0.5;
            } else {
                self.vel.1 = 0.0;
            }
            self.vel.0 *= 0.82f32.powf(dt);
            if self.vel.1 == 0.0 && self.vel.0.abs() < 0.6 {
                let spun = now.duration_since(self.state_at).as_secs_f32() > 0.6;
                self.rocket = None;
                self.set(if spun { State::Dizzy } else { State::Idle });
                return Flight::Landed;
            }
        }
        Flight::None
    }

    /// Animates, draws and shows one frame.
    pub fn frame(&mut self, t: f32, cur: (i32, i32)) {
        let now = Instant::now();
        let dt = (now.duration_since(self.last_frame).as_secs_f32() * 1000.0 / FRAME).min(4.0);
        self.last_frame = now;
        let st = now.duration_since(self.state_at).as_secs_f32();
        let state = self.state;
        let k = self.rig.k;
        let (w, h) = (self.w as f32, self.h as f32);

        // lean and look toward the cursor (like the Electron pet's 2D "3D turn")
        let cx = self.pos.0 + w / 2.0;
        let cy = self.pos.1 + h * 0.6;
        let nx = ((cur.0 as f32 - cx) / 400.0).clamp(-1.0, 1.0);
        let ny = ((cur.1 as f32 - cy) / 400.0).clamp(-1.0, 1.0);
        let calm = matches!(state, State::Sleep | State::Working | State::Fly | State::Drag | State::Launch);
        let (want_tilt, want_look) = if calm { (0.0, (0.0, if state == State::Working { 2.0 } else { 0.0 })) } else { (nx * 3.0, (nx * 4.5, ny * 4.0)) };
        let ease = (0.12 * dt).min(1.0);
        self.tilt += (want_tilt - self.tilt) * ease;
        self.look = (self.look.0 + (want_look.0 - self.look.0) * ease, self.look.1 + (want_look.1 - self.look.1) * ease);

        if now >= self.next_blink {
            self.blink_until = now + Duration::from_millis(130);
            self.next_blink = now + Duration::from_millis(2200 + (self.rand() * 3800.0) as u64);
        }
        // 0 open, 1 happy, 2 closed, 3 dizzy
        let eyes = match state {
            State::Sleep => 2,
            State::Dizzy | State::Fly if self.rocket.is_none() => 3,
            State::Tickle | State::Done | State::Hello | State::Dance | State::Music => 1,
            State::Eat if st > 0.7 => 1,
            _ if self.swollen() => 3,
            _ if now < self.blink_until => 2,
            _ => 0,
        };
        // 0 smile, 1 grin, 2 o, 3 flat
        let mouth = match state {
            State::Done | State::Tickle | State::Hello | State::Launch | State::Dance => 1,
            State::Eat => if st > 0.7 && (st * 8.0) as i32 % 2 == 0 { 2 } else { 1 }, // chomp chomp
            State::Call => if (t * 6.0) as i32 % 3 == 0 { 2 } else { 0 },          // talking
            State::Attention | State::Fly | State::Drag | State::Dizzy => 2,
            State::Sleep => 3,
            _ => 0,
        };

        // per-state pose, in SVG units and degrees (y down)
        let (mut jump, mut sx, mut sy, mut spin, mut arm_l, mut arm_r) = (0.0f32, 1.0f32, 1.0f32, 0.0f32, 0.0f32, 0.0f32);
        let breathe = (t * 2.0).sin();
        match state {
            State::Idle => {
                sy = 1.0 + breathe * 0.02;
                sx = 1.0 - breathe * 0.01;
                arm_l = (t * 2.0).sin() * 5.0;
                arm_r = -(t * 2.0).sin() * 5.0;
            }
            State::Hello => {
                jump = ((st * PI / 0.6).sin()).abs() * 16.0 * (st < 1.2) as i32 as f32;
                arm_r = -140.0 - (t * 14.0).sin() * 25.0;
            }
            State::Working => {
                jump = (t * 9.0).sin().abs() * 1.5;
                arm_l = -20.0 + (t * 22.0).sin() * 12.0;
                arm_r = 20.0 - (t * 22.0).sin() * 12.0;
            }
            State::Done => {
                jump = if st < 2.1 { ((st * PI / 0.7).sin()).abs() * 30.0 } else { 0.0 };
                arm_l = 150.0 - (t * 20.0).sin() * 20.0;
                arm_r = -150.0 + (t * 20.0).sin() * 20.0;
                let land = (st * PI / 0.7).sin().abs();
                sy = 1.0 + (land - 0.5) * 0.08;
                sx = 1.0 - (land - 0.5) * 0.05;
            }
            State::Attention => {
                jump = ((t * PI / 0.65).sin()).abs() * 6.0;
                arm_r = -140.0 - (t * 14.0).sin() * 25.0;
            }
            State::Sleep => {
                let b = (t * 1.3).sin();
                sy = 1.0 + b * 0.03;
                sx = 1.0 - b * 0.02;
            }
            State::Tickle => {
                let q = (st * 25.0).sin().abs();
                sy = 1.0 - q * 0.09;
                sx = 1.0 + q * 0.06;
                arm_l = 25.0;
                arm_r = -25.0;
            }
            State::Dizzy => spin = (st * 9.0).sin() * 12.0 * (1.0 - st / 2.2).max(0.0),
            State::Walk => {
                jump = (t * PI / 0.3).sin().abs() * 3.0;
                arm_l = (t * PI / 0.3).sin() * 18.0;
                arm_r = (t * PI / 0.3).sin() * 18.0;
            }
            State::Dance | State::Music => {
                let fast = if state == State::Dance { 2.0 } else { 1.0 };
                spin = (t * PI * fast).sin() * 8.0;
                jump = (t * PI * 2.0 * fast).sin().abs() * 5.0;
                arm_l = 120.0 + (t * PI * 4.0 * fast).sin() * 25.0;
                arm_r = -120.0 - (t * PI * 4.0 * fast).sin() * 25.0;
            }
            State::Eat => {
                if st > 0.7 {
                    let q = (st * 16.0).sin().abs();
                    sy = 1.0 - q * 0.05;
                    sx = 1.0 + q * 0.03;
                }
                arm_l = 40.0;
                arm_r = -40.0;
            }
            State::Call => {
                arm_r = -40.0; // holding the mic
                sy = 1.0 + breathe * 0.015;
            }
            State::Launch => {
                arm_l = 150.0 + (t * 30.0).sin() * 10.0;
                arm_r = -150.0 - (t * 30.0).sin() * 10.0;
            }
            State::Fly if self.rocket.is_some() => {
                spin = 15.0 * self.vel.0.signum(); // leaning into the ride, no tumbling
                arm_l = 150.0;
                arm_r = -150.0;
            }
            State::Fly => {
                spin = st * 630.0 * self.vel.0.signum();
                arm_l = 150.0;
                arm_r = -150.0;
            }
            State::Drag => {
                let sway = self.drag.as_ref().and_then(|d| d.hist.back().zip(d.hist.front())).map(|(b, a)| (b.1 - a.1) / 200.0).unwrap_or(0.0);
                spin = (sway * 30.0).clamp(-28.0, 28.0);
                arm_l = 150.0;
                arm_r = -150.0;
                sy = 1.06;
                sx = 0.96;
            }
        }
        if self.swollen() {
            sx *= 1.2; // puffed up after the fight
            sy *= 1.08;
        }

        // launchers: cannon swallows the pet into its barrel, rocket lifts it a little
        let lk = self.launch.map(|(_, _, at)| (now.duration_since(at).as_secs_f32() / LAUNCH_SECS).min(1.0)).unwrap_or(0.0);
        let e = (lk * 1.8).min(1.0);
        let e = e * e * (3.0 - 2.0 * e);
        let shake = if lk > 0.6 { (t * 70.0).sin() * 1.5 } else { 0.0 };

        // body transform (SVG units): squash at the feet, lean, spin around the middle, jump
        let mut body = Transform::from_translate(100.0 * (1.0 - sx), 176.0 * (1.0 - sy)).pre_scale(sx, sy);
        if self.face_left {
            body = body.pre_concat(Transform::from_translate(200.0, 0.0).pre_scale(-1.0, 1.0));
        }
        body = body.post_concat(rot(self.tilt + spin, 100.0, 120.0)).post_translate(shake, -jump);
        match (self.launch, self.rocket) {
            (Some((Launcher::Cannon, dir, _)), _) => {
                let s = 1.0 - 0.6 * e;
                body = body.post_concat(Transform::from_translate(100.0 * (1.0 - s), 176.0 * (1.0 - s)).pre_scale(s, s)).post_translate(dir * 45.0 * e, -48.0 * e);
            }
            (Some((Launcher::Rocket, dir, _)), _) => body = body.post_concat(rot(dir * 8.0 * e, 100.0, 176.0)).post_translate(0.0, -16.0 * e),
            (None, Some(_)) => body = body.post_translate(0.0, -16.0),
            _ => {}
        }
        // SVG units -> window px
        let view = Transform::from_translate(w / 2.0 - 100.0 * k, h - GROUND * k).pre_scale(k, k);

        let swollen = self.swollen();
        let canvas = &mut self.canvas;
        canvas.fill(Color::TRANSPARENT);
        let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() };
        // layer px -> SVG units -> pose -> window px
        let draw_l = |canvas: &mut Pixmap, l: &Layer, m: Transform| {
            let tr = Transform::from_translate(l.at.0, l.at.1).pre_scale(1.0 / k, 1.0 / k).post_concat(m).post_concat(view);
            canvas.draw_pixmap(0, 0, l.pix.as_ref(), &paint, tr, None);
        };
        let draw = |canvas: &mut Pixmap, l: &Option<Layer>, m: Transform| {
            if let Some(l) = l {
                draw_l(canvas, l, m);
            }
        };
        let fighting = self.cloud_until > now;
        let show_pet = !self.hidden && !fighting;
        let gear = self.launch.map(|(kind, dir, _)| (kind, dir)).or(self.rocket.map(|dir| (Launcher::Rocket, dir)));
        if show_pet {
            let r = &self.rig;
            if !matches!(state, State::Fly | State::Drag) && self.rocket.is_none() {
                // the shadow shrinks while the pet is in the air
                let s = 1.0 / (1.0 + jump / 40.0);
                draw(canvas, &r.shadow, Transform::from_translate(100.0 * (1.0 - s), 183.0 * (1.0 - s)).pre_scale(s, s));
            }
            if let Some((Launcher::Rocket, dir)) = gear {
                rocket(canvas, view, dir, t, shake, self.launch.is_some());
            }
            for l in &r.acc_back {
                draw_l(canvas, l, body);
            }
            draw(canvas, &r.back, body);
            draw(canvas, &r.body, body);
            for l in &r.acc_body {
                draw_l(canvas, l, body);
            }
            draw(canvas, &r.eyes[eyes], body);
            if eyes == 0 {
                draw(canvas, &r.pupils, Transform::from_translate(self.look.0, self.look.1).post_concat(body));
            }
            draw(canvas, &r.mouths[mouth], body);
            for l in &r.acc_head {
                draw_l(canvas, l, body);
            }
            if state == State::Working {
                draw(canvas, &r.laptop, body);
            }
            if matches!(state, State::Music | State::Call) {
                draw(canvas, &r.phones, body);
            }
            if state == State::Call {
                draw(canvas, &r.mic, body);
            }
            if state == State::Eat {
                // the cookie drops into the hands, then gets smaller bite by bite
                let drop = (1.0 - st / 0.7).max(0.0) * -40.0;
                let bite = if st > 0.7 { (1.0 - (st - 0.7) / 1.6).max(0.2) } else { 1.0 };
                draw(canvas, &r.cookie, Transform::from_translate(100.0 * (1.0 - bite), 150.0 * (1.0 - bite)).pre_scale(bite, bite).post_translate(0.0, drop).post_concat(body));
            }
            if swollen {
                draw(canvas, &r.lump, body);
            }
            draw(canvas, &r.arm_l, rot(arm_l, 47.0, 121.0).post_concat(body));
            draw(canvas, &r.arm_r, rot(arm_r, 153.0, 121.0).post_concat(body));
            draw(canvas, &r.front, body);
            for l in &r.acc_ground {
                draw_l(canvas, l, Transform::identity());
            }
            match state {
                State::Sleep => draw(canvas, &r.zzz, Transform::from_translate(0.0, -((t * 0.8) % 1.0) * 6.0)),
                State::Attention => draw(canvas, &r.exclaim, body),
                State::Done if st < 3.0 => draw(canvas, &r.sparkles, body),
                State::Dance | State::Music => draw(canvas, &r.notes, Transform::from_translate(0.0, -((t * 0.5) % 1.0) * 10.0).post_concat(body)),
                _ => {}
            }
            if let Some((Launcher::Cannon, dir)) = gear {
                cannon(canvas, view, dir, shake);
            }
        }
        if fighting {
            cloud(canvas, view, self.cloud_side, t);
        }
        if self.snow && !self.hidden {
            snow(canvas, view, t);
        }
        if self.shield_until > now {
            // pops up, wobbles, then fades
            let k = 1.0 - (self.shield_until - now).as_secs_f32() / 1.6;
            let s = if k < 0.15 { 0.4 + k / 0.15 * 0.68 } else { 1.0 + (k * 25.0).sin() * 0.04 * (1.0 - k) };
            let a = if k > 0.8 { (1.0 - k) / 0.2 } else { 1.0 };
            shield(canvas, view, s, a);
        }
        for p in self.confetti.iter_mut() {
            p.vel.1 += 0.3 * k * dt;
            p.pos = (p.pos.0 + p.vel.0 * dt, p.pos.1 + p.vel.1 * dt);
            p.rot += p.spin * dt;
            p.life -= 0.006 * dt;
            if p.life > 0.0 {
                let s = 3.0 * k;
                let mut pb = PathBuilder::new();
                pb.push_rect(Rect::from_xywh(-s, -s * 0.6, 2.0 * s, 1.2 * s).unwrap());
                let mut paint = Paint::default();
                paint.set_color(rgba(p.color, 255));
                paint.anti_alias = true;
                canvas.fill_path(&pb.finish().unwrap(), &paint, FillRule::Winding, Transform::from_rotate(p.rot.to_degrees()).post_translate(p.pos.0, p.pos.1), None);
            }
        }
        self.confetti.retain(|p| p.life > 0.0);

        // tiny-skia RGBA (premultiplied, top-down) -> window BGRA (premultiplied, bottom-up)
        let (iw, ih) = (self.w as usize, self.h as usize);
        let src = self.canvas.data();
        let out = self.lw.pixels();
        for y in 0..ih {
            let s = &src[y * iw * 4..(y + 1) * iw * 4];
            let d = &mut out[(ih - 1 - y) * iw * 4..(ih - y) * iw * 4];
            for (o, i) in d.chunks_exact_mut(4).zip(s.chunks_exact(4)) {
                o[0] = i[2];
                o[1] = i[1];
                o[2] = i[0];
                o[3] = i[3];
            }
        }
        if self.bubble.until > now {
            let (text, sub) = (self.bubble.text.clone(), self.bubble.sub.clone());
            self.lw.draw_bubble(&text, &sub, self.scale * self.dpi);
        }
        self.lw.present(self.pos.0.round() as i32, self.pos.1.round() as i32);
        if !self.shown {
            self.lw.show();
            self.shown = true;
        }
    }

    pub fn menu(&self, items: &[Mi]) -> u32 {
        self.lw.menu(items)
    }
}

fn fill(canvas: &mut Pixmap, pb: PathBuilder, color: u32, outline: Option<f32>, m: Transform) {
    let Some(path) = pb.finish() else { return };
    let mut paint = Paint::default();
    paint.anti_alias = true;
    paint.set_color(rgba(color, 255));
    canvas.fill_path(&path, &paint, FillRule::Winding, m, None);
    if let Some(width) = outline {
        paint.set_color(rgba(0x2b2238, 255));
        canvas.stroke_path(&path, &paint, &Stroke { width, ..Default::default() }, m, None);
    }
}

fn rrect(x: f32, y: f32, w: f32, h: f32, r: f32) -> PathBuilder {
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb
}

fn circle(cx: f32, cy: f32, r: f32) -> PathBuilder {
    let mut pb = PathBuilder::new();
    pb.push_circle(cx, cy, r);
    pb
}

/// Launch cannon in SVG units: barrel tilted toward `dir`, the pet sinks into its mouth.
fn cannon(canvas: &mut Pixmap, view: Transform, dir: f32, shake: f32) {
    let m = rot(dir * 45.0, 100.0, 160.0).post_translate(shake, 0.0).post_concat(view);
    fill(canvas, rrect(78.0, 92.0, 44.0, 70.0, 10.0), 0x4c566a, Some(2.5), m); // barrel
    fill(canvas, rrect(74.0, 88.0, 52.0, 12.0, 5.0), 0x2e3440, Some(2.5), m); // muzzle
    fill(canvas, rrect(78.0, 128.0, 44.0, 7.0, 2.0), 0xffd23f, None, m); // gold band
    let base = Transform::from_translate(shake, 0.0).post_concat(view);
    fill(canvas, circle(100.0, 168.0, 17.0), 0x8a5a2b, Some(2.5), base); // wheel
    fill(canvas, circle(100.0, 168.0, 6.0), 0xd9a066, None, base);
}

/// Ride-on rocket in SVG units, lying along the flight direction under the pet.
fn rocket(canvas: &mut Pixmap, view: Transform, dir: f32, t: f32, shake: f32, loading: bool) {
    // drawn pointing right, mirrored for left
    let m = Transform::from_translate(-100.0, 0.0).post_scale(dir, 1.0).post_translate(100.0 + shake, 0.0).post_concat(view);
    let flick = 0.75 + 0.35 * (t * 45.0).sin().abs() * if loading { 0.6 } else { 1.0 };
    let mut fl = PathBuilder::new(); // flame out of the back
    fl.move_to(52.0, 168.0);
    fl.line_to(52.0 - 34.0 * flick, 175.0);
    fl.line_to(52.0, 182.0);
    fl.close();
    fill(canvas, fl, 0xff9f43, None, m);
    let mut fl2 = PathBuilder::new();
    fl2.move_to(52.0, 171.0);
    fl2.line_to(52.0 - 18.0 * flick, 175.0);
    fl2.line_to(52.0, 179.0);
    fl2.close();
    fill(canvas, fl2, 0xffe066, None, m);
    let mut fin = PathBuilder::new();
    fin.move_to(58.0, 164.0);
    fin.line_to(46.0, 156.0);
    fin.line_to(66.0, 166.0);
    fin.close();
    fill(canvas, fin, 0xe5484d, Some(2.0), m);
    fill(canvas, rrect(52.0, 164.0, 104.0, 22.0, 10.0), 0xf5f5f5, Some(2.5), m); // body
    let mut nose = PathBuilder::new();
    nose.move_to(152.0, 164.0);
    nose.quad_to(176.0, 175.0, 152.0, 186.0);
    nose.close();
    fill(canvas, nose, 0xe5484d, Some(2.5), m);
    fill(canvas, rrect(80.0, 164.0, 10.0, 22.0, 2.0), 0xe5484d, None, m); // stripe
    fill(canvas, circle(128.0, 175.0, 5.0), 0x4ff3ff, Some(2.0), m); // window
}

/// Falling snowflakes in SVG units (the window's 200x190 area), each on its own loop.
fn snow(canvas: &mut Pixmap, view: Transform, t: f32) {
    let mut paint = Paint::default();
    paint.anti_alias = true;
    for i in 0..14 {
        let f = i as f32;
        let y = (t * (14.0 + (i % 4) as f32 * 3.0) + f * 29.0) % 200.0 - 8.0;
        let x = (f * 37.0) % 196.0 + 2.0 + (t * 0.9 + f).sin() * 6.0;
        let fade = if y > 160.0 { ((190.0 - y) / 30.0).max(0.0) } else { 1.0 };
        if let Some(p) = circle(x, y, 1.6 + (i % 3) as f32 * 0.8).finish() {
            paint.set_color(rgba(0xffffff, (235.0 * fade) as u8));
            canvas.fill_path(&p, &paint, FillRule::Winding, view, None);
            paint.set_color(rgba(0x9cc4e8, (200.0 * fade) as u8)); // thin edge so flakes show on white windows too
            canvas.stroke_path(&p, &paint, &Stroke { width: 0.6, ..Default::default() }, view, None);
        }
    }
}

/// The shield bubble around the pet, in SVG units.
fn shield(canvas: &mut Pixmap, view: Transform, scale: f32, alpha: f32) {
    let m = Transform::from_translate(100.0 * (1.0 - scale), 118.0 * (1.0 - scale)).pre_scale(scale, scale).post_concat(view);
    let a = |v: f32| (v * alpha * 255.0) as u8;
    let mut paint = Paint::default();
    paint.anti_alias = true;
    if let Some(p) = circle(100.0, 118.0, 82.0).finish() {
        paint.set_color(rgba(0x4ff3ff, a(0.22)));
        canvas.fill_path(&p, &paint, FillRule::Winding, m, None);
        paint.set_color(rgba(0x4ff3ff, a(0.9)));
        canvas.stroke_path(&p, &paint, &Stroke { width: 3.5, ..Default::default() }, m, None);
    }
    if let Some(p) = circle(76.0, 88.0, 16.0).finish() {
        paint.set_color(rgba(0xffffff, a(0.45))); // shine
        canvas.fill_path(&p, &paint, FillRule::Winding, m, None);
    }
}

/// Fight dust cloud in SVG units, shifted toward the attacker, with pow stars.
fn cloud(canvas: &mut Pixmap, view: Transform, side: f32, t: f32) {
    let cx = 100.0 + side * 35.0;
    for i in 0..9 {
        let a = i as f32 * 2.4 + t * 9.0;
        let r = 30.0 + (i % 3) as f32 * 7.0 + (t * 20.0 + i as f32).sin() * 3.0;
        let c = [0xeef1f6u32, 0xdfe4ec, 0xc9d0db][i % 3];
        fill(canvas, circle(cx + a.cos() * 32.0, 130.0 + (a * 1.3).sin() * 20.0, r), c, Some(2.0), view);
    }
    for i in 0..6 {
        let a = i as f32 * 1.7 + t * 6.0;
        let s = 6.0 + ((t * 3.0 + i as f32 * 0.37) % 1.0) * 8.0;
        let (x, y) = (cx + (a * 0.7).cos() * 55.0, 120.0 + (a * 0.9).sin() * 40.0);
        let mut star = PathBuilder::new();
        for j in 0..10 {
            let ang = j as f32 * PI / 5.0 + a;
            let rr = if j % 2 == 0 { s } else { s * 0.45 };
            let (px, py) = (x + ang.cos() * rr, y + ang.sin() * rr);
            if j == 0 { star.move_to(px, py) } else { star.line_to(px, py) }
        }
        star.close();
        fill(canvas, star, [0xffd23f, 0xff5e7e, 0xffffff, 0xff9f43, 0x4ff3ff, 0xa78bfa][i], Some(1.5), view);
    }
}
