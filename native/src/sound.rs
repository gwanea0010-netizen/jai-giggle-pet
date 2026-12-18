// The Electron pet's sound effects (renderer/sound.js), synthesized into small in-memory WAVs and
// played with PlaySoundW (one at a time, asynchronously). Each sound is built once per volume.
use std::collections::HashMap;
use std::f32::consts::TAU;
use std::sync::Mutex;

const RATE: usize = 22050;

/// One voice: frequency glides from f0 to f1, with an attack/decay envelope.
struct Voice {
    at: f32,  // start, seconds
    dur: f32, // seconds
    f0: f32,
    f1: f32,
    peak: f32,
    wave: fn(f32) -> f32, // phase 0..1 -> -1..1
    lfo: Option<(f32, f32)>, // vibrato (Hz, depth Hz)
}

fn sine(p: f32) -> f32 {
    (p * TAU).sin()
}
fn tri(p: f32) -> f32 {
    1.0 - 4.0 * (p - 0.5).abs()
}
fn saw(p: f32) -> f32 {
    2.0 * p - 1.0
}
fn noise(_: f32) -> f32 {
    // cheap deterministic noise; good enough for a chomp
    thread_local!(static S: std::cell::Cell<u32> = const { std::cell::Cell::new(0x1234_5678) });
    S.with(|s| {
        let mut x = s.get();
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        s.set(x);
        x as f32 / u32::MAX as f32 * 2.0 - 1.0
    })
}

fn v(at: f32, dur: f32, f0: f32, f1: f32, peak: f32, wave: fn(f32) -> f32) -> Voice {
    Voice { at, dur, f0, f1, peak, wave, lfo: None }
}

fn voices(name: &str, seed: u32) -> Vec<Voice> {
    let r = |i: u32| ((seed.wrapping_mul(2654435761).wrapping_add(i * 40503)) % 1000) as f32 / 1000.0;
    match name {
        "chime" => [523.25, 659.25, 783.99, 1046.5].iter().enumerate().flat_map(|(i, &f)| {
            let t = i as f32 * 0.09;
            [v(t, 0.7, f, f, 0.35, sine), v(t, 0.42, f * 2.0, f * 2.0, 0.09, tri)]
        }).collect(),
        "ping" => vec![v(0.0, 0.25, 880.0, 880.0, 0.35, sine), v(0.16, 0.35, 1174.66, 1174.66, 0.35, sine)],
        "pop" => vec![v(0.0, 0.1, 400.0, 900.0, 0.3, sine)],
        "chomp" => vec![v(0.0, 0.07, 0.0, 0.0, 0.25, noise), v(0.12, 0.07, 0.0, 0.0, 0.25, noise)],
        "purr" => vec![Voice { lfo: Some((24.0, 30.0)), ..v(0.0, 1.3, 85.0, 85.0, 0.35, tri) }],
        "tune" => {
            let melody = [523.25, 659.25, 783.99, 659.25, 698.46, 880.0, 783.99, 1046.5, 783.99, 880.0, 698.46, 783.99];
            let bass = [130.81, 130.81, 174.61, 196.0];
            let mut out: Vec<Voice> = melody.iter().enumerate().map(|(i, &f)| v(i as f32 * 0.18, 0.16, f, f, 0.18, tri)).collect();
            out.extend(bass.iter().enumerate().map(|(i, &f)| v(i as f32 * 0.54, 0.45, f, f, 0.22, sine)));
            out
        }
        "whee" => vec![v(0.0, 0.35, 500.0, 1300.0, 0.25, saw), v(0.35, 0.6, 1300.0, 700.0, 0.25, saw)],
        "boing" => vec![Voice { lfo: Some((28.0, 40.0)), ..v(0.0, 0.08, 180.0, 520.0, 0.4, sine) }, Voice { lfo: Some((28.0, 40.0)), ..v(0.08, 0.27, 520.0, 220.0, 0.4, sine) }],
        // "giggle": a run of falling "he" syllables
        _ => {
            let n = 5 + (r(0) * 3.0) as u32;
            let base = 680.0 + r(1) * 140.0;
            let mut t = 0.0;
            let mut out = Vec::new();
            for i in 0..n {
                let dur = 0.065 + r(2 + i) * 0.03;
                let f = base * (1.0 - i as f32 * 0.04);
                out.push(v(t, dur, f * 1.18, f * 0.82, 0.32, saw));
                out.push(v(t, dur, f * 1.18, f * 0.82, 0.25, sine));
                t += dur + 0.05 + r(9 + i) * 0.02;
            }
            out
        }
    }
}

/// 16-bit mono WAV file bytes.
fn render(name: &str, volume: f32, seed: u32) -> Vec<u8> {
    let vs = voices(name, seed);
    let len = vs.iter().map(|v| v.at + v.dur).fold(0.0, f32::max) + 0.05;
    let n = (len * RATE as f32) as usize;
    let mut buf = vec![0f32; n];
    for v in &vs {
        let (s0, s1) = ((v.at * RATE as f32) as usize, ((v.at + v.dur) * RATE as f32) as usize);
        let mut phase = 0.0f32;
        for (k, i) in (s0..s1.min(n)).enumerate() {
            let x = k as f32 / (s1 - s0) as f32; // 0..1 through the voice
            let mut f = v.f0 * (v.f1 / v.f0.max(1.0)).powf(x).max(0.0);
            if v.f0 == 0.0 {
                f = 0.0;
            }
            if let Some((hz, depth)) = v.lfo {
                f += (k as f32 / RATE as f32 * hz * TAU).sin() * depth;
            }
            phase = (phase + f / RATE as f32).fract();
            let env = (x / 0.04).min(1.0) * (1.0 - x).powf(2.0); // quick attack, soft decay
            buf[i] += (v.wave)(phase) * v.peak * env;
        }
    }
    let gain = volume * 0.65 * 32767.0;
    let data: Vec<u8> = buf.iter().flat_map(|s| ((s * gain).clamp(-32767.0, 32767.0) as i16).to_le_bytes()).collect();
    let mut wav = Vec::with_capacity(44 + data.len());
    let u32le = |x: u32| x.to_le_bytes();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&u32le(36 + data.len() as u32));
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&u32le(16));
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&u32le(RATE as u32));
    wav.extend_from_slice(&u32le(RATE as u32 * 2));
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&u32le(data.len() as u32));
    wav.extend_from_slice(&data);
    wav
}

// PlaySoundW reads the buffer while it plays, so every buffer lives for the whole run.
static CACHE: Mutex<Option<HashMap<(String, u32), &'static [u8]>>> = Mutex::new(None);

static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// When the pet last made a sound (so the music detector can ignore our own effects).
pub fn last_played() -> Option<std::time::Instant> {
    *LAST.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn play(name: &str, volume: f32) {
    let vol = (volume.clamp(0.0, 1.0) * 100.0) as u32;
    if vol == 0 {
        return;
    }
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
    // giggles come in a few variants so they don't all sound the same
    let variant = if name == "giggle" { (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0) / 7) % 4 } else { 0 };
    let key = (format!("{name}{variant}"), vol);
    let wav: &'static [u8] = {
        let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let map = c.get_or_insert_with(HashMap::new);
        *map.entry(key).or_insert_with(|| Box::leak(render(name, vol as f32 / 100.0, variant + 1).into_boxed_slice()))
    };
    use windows_sys::Win32::Media::Audio::*;
    unsafe { PlaySoundW(wav.as_ptr() as _, 0, SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_sound_renders_a_valid_wav() {
        for n in ["giggle", "chime", "ping", "pop", "chomp", "purr", "tune", "whee", "boing"] {
            let w = super::render(n, 0.7, 1);
            assert_eq!(&w[0..4], b"RIFF", "{n}");
            assert!(w.len() > 1000, "{n} is too short");
            assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize, w.len() - 44, "{n} data size");
        }
    }
}
