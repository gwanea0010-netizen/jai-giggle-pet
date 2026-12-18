// Bakes the Electron pet's SVG art (renderer/pet-svg.js + pet.css) into transparent PNG layers
// that the native pet animates, so it looks exactly like the original.
//   npx electron native/tools/bake.js        (from the repo root)
// Writes native/assets/<species>/<layer>.png and native/src/baked.rs.
// Canvas: 390x390 px, SVG unit (x, y) is at pixel (45 + 1.5x, 45 + 1.5y).
const { app, BrowserWindow } = require('electron');
const fs = require('fs');
const path = require('path');

const ROOT = path.resolve(__dirname, '..');
const OUT = path.join(ROOT, 'assets');
const SPECIES = require('../../renderer/species.js');
const { ACCESSORIES, TREATS } = require('../../renderer/accessories.js');

const show = (sel) => `${sel} { visibility: visible !important; }`;
const hide = (sel) => `${sel} { visibility: hidden !important; }`;
// everything that is drawn as its own layer, so the "body" layer leaves it out
const NOT_BODY = [
  '.p-back', '.p-arm-l', '.p-arm-r', '.p-eyes-open', '.p-eyes-happy', '.p-eyes-closed', '.p-eyes-dizzy',
  '.p-mouth', '.acc', '.p-laptop', '.p-phones', '.p-scarf', '.p-cookie', '.p-lump', '.p-umbrella',
  '.p-arm-r ~ .sp-cyborgai', '.p-exclaim', '.p-zzz', '.p-sparkles', '.p-notes', '.p-hearts', '.p-msg',
].join(', ');

function layers() {
  const L = [
    { name: 'shadow', css: show('.p-shadow') },
    { name: 'back', css: show('.p-back') + hide('.p-back .acc') },
    { name: 'body', css: show('.p-body-group') + hide(NOT_BODY) },
    { name: 'eyes_open', css: show('.p-eyes-open') + hide('.p-pupil') },
    { name: 'pupils', css: show('.p-pupil') },
    ...['happy', 'closed', 'dizzy'].map((e) => ({ name: `eyes_${e}`, attrs: { eyes: e }, css: show(`.p-eyes-${e}`) })),
    ...['smile', 'grin', 'o', 'flat'].map((m) => ({ name: `mouth_${m}`, attrs: { mouth: m }, css: show('.p-mouth') })),
    { name: 'arm_l', css: show('.p-arm-l') + hide('.p-arm-l .acc') },
    { name: 'arm_r', css: show('.p-arm-r') + hide('.p-arm-r .acc') },
    { name: 'arm_l_gloves', attrs: { prop: 'gloves' }, css: show('.p-arm-l') },
    { name: 'arm_r_gloves', attrs: { prop: 'gloves' }, css: show('.p-arm-r') },
    { name: 'arm_r_bat', attrs: { prop: 'bat' }, css: show('.p-arm-r') },
    { name: 'front', css: show('.p-arm-r ~ .sp-cyborgai') },
    { name: 'laptop', css: show('.p-laptop') + '.p-laptop { opacity: 1 !important; transform: none !important; }' },
    { name: 'zzz', css: show('.p-zzz') + '.p-zzz text { opacity: 1 !important; }' },
    { name: 'exclaim', css: show('.p-exclaim') + '.p-exclaim { opacity: 1 !important; transform: none !important; }' },
    { name: 'lump', classes: ['swollen'], css: show('.p-lump') },
    { name: 'sparkles', css: show('.p-sparkles') + '.p-spark { opacity: 1 !important; }' },
    { name: 'phones', css: show('.p-phones') + hide('.p-mic') + '.p-phones { opacity: 1 !important; transform: none !important; }' },
    { name: 'mic', css: show('.p-mic') + '.p-phones { opacity: 1 !important; transform: none !important; }' },
    { name: 'notes', css: show('.p-notes') + '.p-note { opacity: 1 !important; }' },
    { name: 'cookie', css: show('.p-cookie') + '.p-cookie { opacity: 1 !important; transform: none !important; }' },
  ];
  for (const a of ACCESSORIES) {
    if (a.id === 'bat' || a.id === 'gloves') continue; // part of the arm layers
    L.push({ name: `acc_${a.id}`, attrs: { [a.slot]: a.id }, css: show(`.acc-${a.id}`) + hide(`.p-back .acc-${a.id}`) });
    L.push({ name: `acc_${a.id}_back`, attrs: { [a.slot]: a.id }, css: show(`.p-back .acc-${a.id}`) });
  }
  return L;
}

// The pet's lines (renderer/pet.js `const L = {...}`), accessories and treats, as Rust consts.
// "{owner}" stands for the owner's name.
function rustLists() {
  const src = fs.readFileSync(path.join(ROOT, '..', 'renderer', 'pet.js'), 'utf8');
  const start = src.indexOf('const L = {');
  const end = src.indexOf('\n  };\n', start);
  const L = new Function('owner', `${src.slice(start, end + 4)}; return L;`)(() => '{owner}');
  const str = (v) => JSON.stringify(String(v));
  const list = (name, arr) => `pub const ${name}: &[&str] = &[${arr.map(str).join(', ')}];\n`;
  const val = (v) => (typeof v === 'function' ? v() : v);
  let out = '\n// Lines from renderer/pet.js\n';
  for (const [k, v] of Object.entries(L)) out += list(`LINES_${k.toUpperCase()}`, val(v));
  out += `\n// (id, slot, name, emoji, unlock at total tasks; -1 = festival item)\npub const ACCESSORIES: &[(&str, &str, &str, &str, i64)] = &[${ACCESSORIES.map((a) => `(${str(a.id)}, ${str(a.slot)}, ${str(a.name)}, ${str(a.emoji)}, ${a.festival ? -1 : a.unlock})`).join(', ')}];\n`;
  out += `pub const TREATS: &[(&str, &str, &str)] = &[${TREATS.map((t) => `(${str(t.id)}, ${str(t.name)}, ${str(t.emoji)})`).join(', ')}];\n`;
  return out;
}

app.disableHardwareAcceleration();
app.whenReady().then(async () => {
  const win = new BrowserWindow({ show: false, width: 390, height: 390, transparent: true, frame: false, webPreferences: { offscreen: true } });
  win.webContents.setFrameRate(60);
  await win.loadFile(path.join(__dirname, 'bake.html'));
  const written = {}; // species -> [layer names]
  for (const sp of SPECIES) {
    fs.mkdirSync(path.join(OUT, sp.id), { recursive: true });
    written[sp.id] = [];
    for (const l of layers()) {
      await win.webContents.executeJavaScript(`setup(${JSON.stringify({ species: sp.id, ...l })})`);
      const img = await win.webContents.capturePage({ x: 0, y: 0, width: 390, height: 390 });
      const bmp = img.toBitmap();
      let any = false;
      for (let i = 3; i < bmp.length; i += 4) if (bmp[i]) { any = true; break; }
      if (!any) continue; // nothing to draw for this species
      fs.writeFileSync(path.join(OUT, sp.id, `${l.name}.png`), img.toPNG());
      written[sp.id].push(l.name);
    }
    console.log(`${sp.id}: ${written[sp.id].length} layers`);
  }
  // Rust index of the baked layers
  const arms = Object.entries(written).flatMap(([sp, names]) => names.map((n) => `        ("${sp}", "${n}") => Some(include_bytes!("../assets/${sp}/${n}.png")),`));
  fs.writeFileSync(path.join(ROOT, 'src', 'baked.rs'), `// Generated by tools/bake.js from renderer/pet-svg.js + pet.css. Do not edit; re-run the bake.
// Layers are 390x390 px PNGs; SVG unit (x, y) is at pixel (ORIGIN + PX_PER_UNIT * (x, y)).
#![allow(dead_code)] // not every line list is used yet
pub const ORIGIN: f32 = 45.0;
pub const PX_PER_UNIT: f32 = 1.5;
pub const SPECIES: [(&str, &str); ${SPECIES.length}] = [${SPECIES.map((s) => `("${s.id}", "${s.name}")`).join(', ')}];

pub fn layer(species: &str, name: &str) -> Option<&'static [u8]> {
    match (species, name) {
${arms.join('\n')}
        _ => None,
    }
}
`);
  fs.appendFileSync(path.join(ROOT, 'src', 'baked.rs'), rustLists());
  console.log('wrote src/baked.rs');
  app.quit();
});
