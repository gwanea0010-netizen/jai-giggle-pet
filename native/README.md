# Giggles Pet: native (Rust)

The Electron pet's look in a tiny native app: one ~2 MB exe, one process, no browser engine and
no GPU needed. Steady 60 fps at ~5% of one CPU core and ~16 MB of memory.

- The same 8 pets and wardrobe as the Electron pet (cat, Cyborg AI, Cyborg Bot, bunny, panda, dino, fox, koala); your outfit is read from the Electron pet's settings
- Same Claude Code hook endpoint (`POST 127.0.0.1:47321/event`, or `GIGGLES_PORT`), so `pet-hook.exe` works unchanged
- Working (laptop), done (jump, sparkles, confetti), attention (!), sleep (Zzz), drag, throw, tickle
- Right-click: pick a pet, size, **cannon / rocket launch** (left or right: with desk neighbours set it flies to them), fight mode, quit
- Settings: `%APPDATA%\Giggles Native\settings.json`

## How it draws

`tools/bake.js` renders the Electron pet's own SVG (`renderer/pet-svg.js` + `pet.css`) offscreen and
saves each part as a transparent PNG layer in `assets/<species>/` (body, eyes and mouth variants,
arms, outfit items, props), plus `src/baked.rs`, which embeds them in the exe. At run time the layers
are animated like a 2D sprite rig and composited on the CPU with tiny-skia into a Win32 layered
window (`UpdateLayeredWindow`); transparent pixels pass clicks through to the window below.

Changed the pet art in `renderer/`? Re-bake from the repo root, then rebuild:

```
npx electron native/tools/bake.js
cargo build --release   (in native/)
```

Needs Rust (the `stable-x86_64-pc-windows-gnu` toolchain is enough; no Visual Studio).
Run only one pet per port: if the Electron pet is running, start this one with `GIGGLES_PORT=47399`.

## Team: visits and fights

Same protocol as the Electron pet (Supabase functions or shared folder, same message kinds, same
AES-256-GCM chat sealing), so native and Electron pets visit each other.

- Team setup (code, desk neighbors, your name) is read from the Electron pet's settings; join or change a team there.
- Throw your pet off the left/right edge (or use the cannon / rocket) to visit a neighbor. While it's away, its spot shows "Visiting ..."; click it to call the pet back.
- Fight mode, or the bat / boxing gloves from the wardrobe: the visitor hops next to the other pet, a dust cloud hides both, and the other pet comes out puffed up with a lump and a bandage.
- Visitors: click to tickle (their owner gets a "tickled me" note), drag to park them, right-click for Send home / Tickle / Shake.
- Chat messages from teammates pop up in a bubble and are saved to the Electron pet's chat history.
- Team features only run when this app owns port 47321, i.e. the Electron pet is closed: both apps would read (and so delete) the same inbox.

Testing without the real team: `GIGGLES_PORT=47399 GIGGLES_TEAM_FOLDER=<scratch folder> GIGGLES_MEMBER=native-test GIGGLES_TEST_NEIGHBOR=<id>`
(in this mode `debug-throw` / `debug-launch` events throw or launch the pet). `cargo test -- --ignored` reads the real board (read-only).

Not ported yet (still in the Electron app): leaderboard window, sending chat, gifts, vault, settings window, auto-update, music/weather moods.
