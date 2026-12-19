// Giggles Pet — Cyborg ERP dev buddy. Developed by Jai Panwar.
// Main process: transparent pet window, settings window, local event server,
// system monitor (music / mic / foreground app) and persisted settings.

const { app, BrowserWindow, ipcMain, screen, Menu, Notification, nativeImage, dialog, shell, clipboard, nativeTheme } = require('electron');
const http = require('http');
const fs = require('fs');
const path = require('path');
const readline = require('readline');
const { spawn } = require('child_process');

const SPECIES = require('./renderer/species.js');
const { ACCESSORIES, activeFestival, isUnlocked, giftInfo } = require('./renderer/accessories.js');
const updater = require('./lib/updater.js');
const { Vault, generatePassword } = require('./lib/vault.js');
const hooks = require('./scripts/install-hooks.js');
const { createSharePackage } = require('./scripts/share.js');
const team = require('./lib/team.js');
const teamcloud = require('./lib/teamcloud.js');
const ACH = require('./renderer/achievements.js');
const weather = require('./lib/weather.js');
const chat = require('./lib/chat.js');
const crypto = require('crypto');

// The installed app ships a small native hook (no Node.js needed on the machine).
const HOOK_COMMAND = app.isPackaged
  ? `"${path.join(process.resourcesPath, 'pet-hook.exe').replace(/\\/g, '/')}"`
  : undefined;

// The uninstaller calls us with this flag to clean up ~/.claude/settings.json.
if (process.argv.includes('--uninstall-hooks')) {
  try { hooks.remove(HOOK_COMMAND); } catch { /* nothing to clean */ }
  process.exit(0);
}

// Never show the "JavaScript error occurred in the main process" dialog to users:
// log the error (to %APPDATA%\Giggles Pet\error.log) and keep the pet running.
function logError(err) {
  try {
    const file = path.join(app.getPath('userData'), 'error.log');
    if (fs.existsSync(file) && fs.statSync(file).size > 512 * 1024) fs.renameSync(file, `${file}.old`);
    fs.appendFileSync(file, `[${new Date().toISOString()}] v${app.getVersion()} ${(err && err.stack) || err}\n`);
  } catch {
    // nothing else we can do
  }
}
process.on('uncaughtException', logError);
process.on('unhandledRejection', logError);

const PORT = Number(process.env.GIGGLES_PORT) || 47321;
const ICON = nativeImage.createFromPath(path.join(__dirname, 'assets', 'cyborg-erp-logo.jpg'));
const SIZES = [
  { label: 'Tiny', scale: 0.5 },
  { label: 'Small', scale: 0.65 },
  { label: 'Medium', scale: 0.8 },
  { label: 'Large', scale: 1 },
  { label: 'Extra large', scale: 1.25 },
];

// Transparent windows on Windows often stop repainting with GPU compositing.
app.disableHardwareAcceleration();
// Chromium pauses painting for windows it thinks are covered; a tiny always-on-top
// transparent window is often misjudged, which freezes the pet mid-animation.
app.commandLine.appendSwitch('disable-features', 'CalculateNativeWinOcclusion');
app.commandLine.appendSwitch('disable-backgrounding-occluded-windows');
app.commandLine.appendSwitch('disable-renderer-backgrounding');

// Native pet mode: `--ui=settings|wardrobe|team|vault|chat` opens just that window, with no pet,
// no Claude Code server and no team inbox (the native Rust pet draws the pet and owns the inbox).
const uiArg = (argv) => (argv.find((a) => a.startsWith('--ui=')) || '').slice(5);
const UI_ONLY = uiArg(process.argv);

if (!app.requestSingleInstanceLock()) {
  app.quit();
  process.exit(0);
}

let win = null;
let settingsWin = null;

// ---------- settings ----------
const DEFAULTS = {
  ownerName: '',
  petName: 'Giggles',
  species: 'cat',
  scale: 1,
  sound: true,
  volume: 0.7,
  notifications: false,
  roam: false,
  media: true,
  tipsEvery: 30,
  startWithWindows: false,
  position: null,
  stats: { date: '', today: 0, total: 0 },
  equipped: { head: '', face: '', neck: '', body: '', prop: '' },
  collected: [],
  teamFolder: '',
  teamMode: '', // '' | 'cloud' (Supabase) | 'folder'
  cloudUrl: '',
  cloudKey: '',
  teamCode: '',
  // Teammates sitting to your left / right, nearest first. A harder slingshot reaches further down the row.
  neighborsLeft: [],
  neighborsRight: [],
  visitGift: '', // "treat:flowers" / "acc:crown": carried on the next visit, then cleared
  fightMode: false, // thrown pet picks a (cartoon) fight with the teammate's pet
  snowfall: true, // December: snow falls around the pet
  shieldsUsed: 0, // shields broken by blocked fights
  shieldBase: null, // task total when shields arrived; 1 free + 1 per 50 tasks after it
  shield: false, // fights bounce off and the attacker bonks itself back home ("reverse spell")
  badges: [],
  memberId: '',
  hooksWanted: true,
  loginItemInit: false,
  updateSource: '',
  autoUpdate: true,
  codeHelper: true,
  vaultAutoLock: 'manual', // 'manual' | 'winlock' | '5' | '15' | '60'
  vaultHints: true, // show saved logins when their site is open in Chrome/Edge
  weatherCity: '', // e.g. "Jaipur"; empty = no weather
  dayNight: true, // moon & stars at night, chai in the morning
  achStats: {}, // counters for achievements (see renderer/achievements.js)
};
const VAULT_LOCK_OPTIONS = ['manual', 'winlock', '5', '15', '60'];
const EDITABLE = ['ownerName', 'petName', 'species', 'scale', 'sound', 'volume', 'notifications', 'roam', 'media', 'tipsEvery', 'startWithWindows', 'teamFolder', 'updateSource', 'autoUpdate', 'codeHelper', 'vaultAutoLock', 'vaultHints',
  'teamMode', 'cloudUrl', 'cloudKey', 'teamCode', 'weatherCity', 'dayNight', 'visitGift', 'fightMode', 'shield', 'snowfall'];
const PUBLIC_KEYS = ['ownerName', 'petName', 'species', 'equipped', 'teamFolder', 'teamMode', 'teamCode'];
const LONG_TEXT = { teamFolder: 500, updateSource: 500, cloudUrl: 300, cloudKey: 2000, teamCode: 120, weatherCity: 80 };

let settings = { ...DEFAULTS };
const settingsFile = () => path.join(app.getPath('userData'), 'settings.json');

function loadSettings() {
  let raw = null;
  try {
    raw = fs.readFileSync(settingsFile(), 'utf8');
  } catch {
    // first run
  }
  try {
    settings = { ...DEFAULTS, ...(raw ? JSON.parse(raw.replace(/^﻿/, '')) : {}) };
  } catch {
    // Unreadable file: keep a copy instead of silently losing the user's pet.
    try { fs.copyFileSync(settingsFile(), `${settingsFile()}.broken-${Date.now()}`); } catch { /* ignore */ }
    settings = { ...DEFAULTS };
  }
  settings.stats = { ...DEFAULTS.stats, ...settings.stats };
  settings.equipped = { ...DEFAULTS.equipped, ...settings.equipped };
  settings.collected = Array.isArray(settings.collected) ? settings.collected : [];
  settings.badges = Array.isArray(settings.badges) ? settings.badges : [];
  if (!settings.teamMode && settings.teamFolder) settings.teamMode = 'folder'; // pre-3.7 shared-folder teams
  // pre-3.11: one neighbor per side
  for (const [oldKey, newKey] of [['neighborLeft', 'neighborsLeft'], ['neighborRight', 'neighborsRight']]) {
    if (!Array.isArray(settings[newKey])) settings[newKey] = [];
    if (settings[oldKey]) {
      if (!settings[newKey].length) settings[newKey] = [settings[oldKey]];
      delete settings[oldKey];
    }
  }
  // An update we tried to install is now running: forget the attempt.
  if (settings.updateAttempt && updater.compare(app.getVersion(), settings.updateAttempt.version) >= 0) {
    delete settings.updateAttempt;
  }
  if (!settings.memberId) {
    settings.memberId = require('crypto').randomUUID();
    saveSettings();
  }
}

let saveTimer = null;
let loadedSettings = {}; // UI-only mode: what we read, so we only write back what the user changed
function saveSettings(now) {
  clearTimeout(saveTimer);
  const write = () => {
    fs.mkdirSync(path.dirname(settingsFile()), { recursive: true });
    let out = settings;
    if (UI_ONLY) {
      // the native pet writes this file too (position, task counts, menu ticks): merge, don't clobber
      let disk = {};
      try { disk = JSON.parse(fs.readFileSync(settingsFile(), 'utf8').replace(/^\uFEFF/, '')); } catch { /* use ours */ }
      out = { ...disk };
      for (const k of Object.keys(settings)) {
        if (JSON.stringify(settings[k]) !== JSON.stringify(loadedSettings[k])) out[k] = settings[k];
      }
      loadedSettings = JSON.parse(JSON.stringify(settings));
    }
    fs.writeFileSync(settingsFile(), JSON.stringify(out, null, 2));
  };
  if (now) write();
  else saveTimer = setTimeout(write, 300);
}

function sanitize(patch) {
  const out = {};
  for (const key of EDITABLE) {
    if (!(key in patch)) continue;
    let v = patch[key];
    if (typeof DEFAULTS[key] === 'boolean') v = !!v;
    else if (typeof DEFAULTS[key] === 'number') v = Number(v) || 0;
    else v = String(v).trim().slice(0, LONG_TEXT[key] || 40);
    out[key] = v;
  }
  if (patch.equipped && typeof patch.equipped === 'object') {
    const eq = { ...settings.equipped };
    for (const slot of Object.keys(DEFAULTS.equipped)) {
      if (!(slot in patch.equipped)) continue;
      const id = patch.equipped[slot];
      const item = ACCESSORIES.find((a) => a.id === id && a.slot === slot);
      if (!id) eq[slot] = '';
      else if (item && isUnlocked(item, settings.stats.total, settings.collected)) eq[slot] = id;
    }
    out.equipped = eq;
  }
  if ('vaultAutoLock' in out && !VAULT_LOCK_OPTIONS.includes(out.vaultAutoLock)) delete out.vaultAutoLock;
  for (const k of ['neighborsLeft', 'neighborsRight']) {
    if (!(k in patch)) continue;
    const ids = (Array.isArray(patch[k]) ? patch[k] : []).map(String).filter((id) => /^[0-9a-f-]{36}$/i.test(id));
    out[k] = [...new Set(ids)].filter((id) => id !== settings.memberId).slice(0, 5);
  }
  if ('visitGift' in out) {
    const g = giftInfo(out.visitGift);
    // you can only give accessories you own
    const owned = g && (g.kind === 'treat' || isUnlocked(ACCESSORIES.find((a) => a.id === g.id), settings.stats.total, settings.collected));
    out.visitGift = owned ? out.visitGift : '';
  }
  if ('scale' in out) out.scale = Math.min(1.5, Math.max(0.45, out.scale));
  if ('volume' in out) out.volume = Math.min(1, Math.max(0, out.volume));
  if ('species' in out && !SPECIES.some((s) => s.id === out.species)) delete out.species;
  if ('petName' in out && !out.petName.trim()) out.petName = DEFAULTS.petName;
  return out;
}

function updateSettings(patch) {
  const clean = sanitize(patch);
  const prev = { ...settings };
  settings = { ...settings, ...clean };
  if (settings.scale !== prev.scale) applyScale();
  if (settings.startWithWindows !== prev.startWithWindows) applyLoginItem();
  if (settings.media !== prev.media || settings.codeHelper !== prev.codeHelper) {
    settings.media || settings.codeHelper ? startMonitor() : stopMonitor();
  }
  if (settings.vaultHints !== prev.vaultHints) restartMonitorForUrl();
  if (settings.vaultAutoLock !== prev.vaultAutoLock) touchVault();
  if (settings.weatherCity !== prev.weatherCity) refreshWeather();
  saveSettings();
  broadcast('settings', clean);
  if (settingsWin && !settingsWin.isDestroyed()) settingsWin.webContents.send('settings', settings);
  if (PUBLIC_KEYS.some((k) => k in clean)) publishTeam();
}

function broadcast(channel, data) {
  if (win && !win.isDestroyed()) win.webContents.send(channel, data);
}

// 1 free shield, +1 for every 50 tasks done since shields arrived, minus the ones used up.
const SHIELD_EVERY = 50;
function shieldsLeft() {
  const t = settings.stats.total, base = settings.shieldBase ?? t;
  return Math.max(0, 1 + Math.floor(Math.max(0, t - base) / SHIELD_EVERY) - (settings.shieldsUsed || 0));
}
const nextShieldIn = () => SHIELD_EVERY - (Math.max(0, settings.stats.total - (settings.shieldBase ?? settings.stats.total)) % SHIELD_EVERY);

function bumpStats(project = '') {
  const shieldsBefore = shieldsLeft();
  const now = new Date();
  const today = now.toLocaleDateString('en-CA');
  if (settings.stats.date !== today) settings.stats = { ...settings.stats, date: today, today: 0 };
  settings.stats.today += 1;
  settings.stats.total += 1;

  // Counters for achievements.
  const a = { ...settings.achStats };
  const yesterday = new Date(now.getTime() - 864e5).toLocaleDateString('en-CA');
  if (a.lastDay !== today) a.streak = a.lastDay === yesterday ? (a.streak || 0) + 1 : 1;
  a.lastDay = today;
  a.bestDay = Math.max(a.bestDay || 0, settings.stats.today);
  const h = now.getHours();
  if (h >= 22 || h < 5) a.night = (a.night || 0) + 1;
  if (h >= 5 && h < 8) a.early = (a.early || 0) + 1;
  if (now.getDay() === 0 || now.getDay() === 6) a.weekend = (a.weekend || 0) + 1;
  if (a.projDay !== today) { a.projDay = today; a.projects = []; }
  if (project && !a.projects.includes(project)) a.projects = [...a.projects, project].slice(-20);
  settings.achStats = a;
  checkAchievements();

  // Wardrobe unlocks: auto-wear the new item.
  const unlocked = ACCESSORIES.find((a) => !a.festival && a.unlock === settings.stats.total);
  if (unlocked) {
    settings.equipped = { ...settings.equipped, [unlocked.slot]: unlocked.id };
    broadcast('settings', { equipped: settings.equipped });
    broadcast('pet-event', { state: 'unlock', detail: `${unlocked.emoji} ${unlocked.name}` });
  }

  if (shieldsLeft() > shieldsBefore) broadcast('pet-event', { state: 'badge', detail: `🛡️ New shield! You have ${shieldsLeft()}`, sub: `+1 every ${SHIELD_EVERY} tasks` });

  saveSettings();
  if (settingsWin && !settingsWin.isDestroyed()) settingsWin.webContents.send('settings', settings);
  publishTeam();
  checkRank();
  return settings.stats.today;
}

// ---------- weather (Open-Meteo, city from Settings) ----------
let weatherGeo = null; // { city, lat, lon, place }
let lastWeather = null;

async function refreshWeather() {
  const city = (settings.weatherCity || '').trim();
  if (!city) {
    lastWeather = null;
    broadcast('weather', null);
    return { ok: true, weather: null };
  }
  try {
    if (!weatherGeo || weatherGeo.city !== city.toLowerCase()) {
      weatherGeo = { city: city.toLowerCase(), ...(await weather.geocode(city)) };
    }
    lastWeather = await weather.current(weatherGeo);
    broadcast('weather', lastWeather);
    return { ok: true, weather: lastWeather };
  } catch (err) {
    return { ok: false, error: err.message };
  }
}
ipcMain.handle('weather:refresh', () => refreshWeather());
ipcMain.handle('weather:get', () => lastWeather);

// ---------- achievements ----------
function checkAchievements() {
  const ctx = ACH.context(settings.stats, settings.achStats, settings.collected);
  const fresh = ACH.unlocked(ctx).filter((id) => !settings.badges.includes(id));
  if (!fresh.length) return;
  settings.badges = [...settings.badges, ...fresh];
  saveSettings();
  broadcast('settings', { badges: settings.badges });
  if (settingsWin && !settingsWin.isDestroyed()) settingsWin.webContents.send('settings', settings);
  const list = fresh.map((id) => ACH.ACHIEVEMENTS.find((x) => x.id === id));
  // Celebrate one at a time, after any "done" party.
  list.forEach((b, i) => setTimeout(() => broadcast('pet-event', { state: 'badge', detail: `${b.emoji} ${b.name}`, sub: b.desc }), 5200 + i * 6000));
  publishTeam();
}

// Fun counters reported by the pet window (slingshot, snacks, pats, code checks).
const FUN_STATS = ['flings', 'snacks', 'pats', 'codeChecks'];
ipcMain.on('stat', (_e, key) => {
  if (!FUN_STATS.includes(key)) return;
  settings.achStats = { ...settings.achStats, [key]: (settings.achStats[key] || 0) + 1 };
  saveSettings();
  checkAchievements();
});

// ---------- festivals ----------
// While a festival is on, the pet collects its outfit for good and wears it.
function checkFestival() {
  const fest = activeFestival();
  if (!fest) return;
  const items = ACCESSORIES.filter((a) => a.festival === fest.id);
  const fresh = items.filter((a) => !settings.collected.includes(a.id));
  if (!fresh.length) return;
  settings.collected = [...settings.collected, ...fresh.map((a) => a.id)];
  const eq = { ...settings.equipped };
  for (const a of items) eq[a.slot] = a.id;
  settings.equipped = eq;
  saveSettings();
  broadcast('settings', { equipped: eq, collected: settings.collected });
  if (settingsWin && !settingsWin.isDestroyed()) settingsWin.webContents.send('settings', settings);
  publishTeam();
  checkAchievements();
  const owner = settings.ownerName || 'friend';
  setTimeout(() => broadcast('pet-event', {
    state: 'festival',
    detail: `${fest.greet}, ${owner}! ${fest.emoji}`,
    sub: `🎁 Collected: ${fresh.map((a) => `${a.emoji} ${a.name}`).join(' + ')}`,
  }), 4000);
}

// ---------- auto-update ----------
let pendingUpdate = null; // { version, file, notes }
let updateState = { status: 'idle' };
let lastHookEvent = Date.now();
let installing = false;

// Custom source from Settings, else the GitHub releases of this repo (package.json "updateUrl").
const DEFAULT_UPDATE_URL = require('./package.json').updateUrl || '';
function updateSource() {
  return settings.updateSource || DEFAULT_UPDATE_URL;
}

function setUpdateState(s) {
  updateState = { ...s, current: app.getVersion(), source: updateSource() };
  if (settingsWin && !settingsWin.isDestroyed()) settingsWin.webContents.send('update-state', updateState);
  return updateState;
}

async function checkForUpdates() {
  const source = updateSource();
  if (!source) return setUpdateState({ status: 'no-source' });
  setUpdateState({ status: 'checking' });
  try {
    const { manifest, newer } = await updater.check(source, app.getVersion());
    if (!newer) return setUpdateState({ status: 'latest' });
    if (!app.isPackaged) return setUpdateState({ status: 'dev', version: manifest.version });
    if (updateKeepsFailing(manifest.version)) {
      return setUpdateState({ status: 'failed', version: manifest.version, download: manualDownloadUrl() });
    }
    if (!pendingUpdate || pendingUpdate.version !== manifest.version) {
      setUpdateState({ status: 'downloading', version: manifest.version });
      const file = await updater.fetchInstaller(source, manifest);
      pendingUpdate = { version: manifest.version, file, notes: manifest.notes || '' };
      broadcast('pet-event', { state: 'update', detail: manifest.version });
    }
    return setUpdateState({ status: 'ready', version: pendingUpdate.version, notes: pendingUpdate.notes });
  } catch (err) {
    return setUpdateState({ status: 'error', error: err.message });
  }
}

// Remember install attempts so a broken update can't loop (restart → retry → restart…).
function updateKeepsFailing(version) {
  const a = settings.updateAttempt;
  return !!a && a.version === version && a.count >= 2;
}

function recordUpdateAttempt(version) {
  const a = settings.updateAttempt && settings.updateAttempt.version === version ? settings.updateAttempt : { version, count: 0 };
  settings.updateAttempt = { version, count: a.count + 1, at: Date.now() };
  saveSettings(true); // we're about to quit
}

function manualDownloadUrl() {
  const src = updateSource();
  return updater.isUrl(src) ? `${src.replace(/\/?$/, '/')}Giggles-Pet-Setup.exe` : src;
}

function installUpdate() {
  if (!pendingUpdate || installing) return false;
  installing = true;
  recordUpdateAttempt(pendingUpdate.version);
  broadcast('pet-event', { state: 'updating', detail: pendingUpdate.version });
  setTimeout(() => {
    try {
      updater.runInstaller(pendingUpdate.file, true);
    } catch (err) {
      installing = false;
      setUpdateState({ status: 'error', error: `couldn't start the installer: ${err.message}` });
      return;
    }
    app.quit();
  }, 2500);
  return true;
}

// Auto-install once Claude has been quiet for a few minutes.
setInterval(() => {
  if (UI_ONLY) return;
  if (pendingUpdate && settings.autoUpdate && !installing && !updateKeepsFailing(pendingUpdate.version)
    && Date.now() - lastHookEvent > 3 * 60 * 1000) installUpdate();
}, 30 * 1000);

// ---------- team leaderboard (Supabase cloud or a shared folder) ----------
const TEAM_CLOUD_DEFAULTS = require('./package.json').teamCloud || {};
let lastTeamError = '';

function teamBackend() {
  if (settings.teamMode === 'cloud') {
    const cfg = {
      url: settings.cloudUrl || TEAM_CLOUD_DEFAULTS.url,
      key: settings.cloudKey || TEAM_CLOUD_DEFAULTS.key,
      code: settings.teamCode,
    };
    return cfg.url && cfg.key && cfg.code ? { kind: 'cloud', cfg } : null;
  }
  if (settings.teamMode === 'folder' && settings.teamFolder) return { kind: 'folder', folder: settings.teamFolder };
  return null;
}

function teamMember() {
  return {
    id: settings.memberId,
    ownerName: settings.ownerName || 'Anonymous',
    petName: settings.petName,
    species: settings.species,
    equipped: settings.equipped,
    badges: settings.badges || [],
    date: settings.stats.date,
    today: settings.stats.today,
    total: settings.stats.total,
  };
}

async function publishTeam() {
  const be = teamBackend();
  if (!be) return;
  try {
    if (be.kind === 'cloud') await teamcloud.publish(be.cfg, teamMember());
    else team.publish(be.folder, teamMember());
    lastTeamError = '';
  } catch (err) {
    lastTeamError = err.message;
  }
}

async function readBoard() {
  const be = teamBackend();
  if (!be) return [];
  const board = be.kind === 'cloud' ? await teamcloud.read(be.cfg) : team.read(be.folder);
  boardCache = board; // also tells visits who's online
  return board;
}

// Keep "who's online" fresh while desk neighbors are set (visits only go to online pets).
setInterval(() => {
  if (teamBackend() && (settings.neighborsLeft.length || settings.neighborsRight.length)) readBoard().catch(() => {});
}, 60 * 1000);

let lastRank = null;
let lastLeader = null; // today's #1; when it changes every pet cheers
// Fun nudges: tell the owner when they take #1 today, or when someone passes them.
async function checkRank() {
  let board;
  try {
    board = (await readBoard()).filter((m) => m.today > 0);
  } catch {
    return;
  }
  const leader = board[0];
  if (leader && lastLeader && leader.id !== lastLeader && leader.id !== settings.memberId) {
    broadcast('pet-event', { state: 'highfive', detail: leader.ownerName });
  }
  if (leader) lastLeader = leader.id;
  const idx = board.findIndex((m) => m.id === settings.memberId);
  if (idx < 0 || board.length < 2) return;
  const rank = idx + 1;
  const owner = settings.ownerName || 'friend';
  if (rank === 1 && lastRank !== 1) {
    broadcast('pet-event', { state: 'rank', detail: `🏆 You're #1 on the team today, ${owner}!` });
  } else if (lastRank !== null && rank > lastRank) {
    const passer = board[idx - 1];
    broadcast('pet-event', { state: 'rank', detail: `😮 ${passer.ownerName} just passed you! (${passer.today} vs ${board[idx].today})` });
  }
  lastRank = rank;
}

function applyLoginItem() {
  app.setLoginItemSettings({
    openAtLogin: settings.startWithWindows,
    path: process.execPath,
    args: app.isPackaged ? [] : [path.resolve(__dirname)],
  });
}

// ---------- pet window ----------
function petSize(scale) {
  return { w: Math.round(Math.max(270, 300 * scale)), h: Math.round(150 + 200 * scale) };
}

function onSomeDisplay(x, y) {
  return screen.getAllDisplays().some(({ workArea: a }) => x >= a.x - 50 && y >= a.y - 50 && x < a.x + a.width && y < a.y + a.height);
}

function createPetWindow() {
  const { w, h } = petSize(settings.scale);
  const { workArea } = screen.getPrimaryDisplay();
  let x = workArea.x + workArea.width - w - 20;
  let y = workArea.y + workArea.height - h;
  if (settings.position && onSomeDisplay(settings.position.x, settings.position.y)) {
    ({ x, y } = settings.position);
  }

  win = new BrowserWindow({
    width: w,
    height: h,
    x,
    y,
    transparent: true,
    frame: false,
    resizable: false,
    skipTaskbar: true,
    alwaysOnTop: true,
    hasShadow: false,
    icon: ICON,
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      contextIsolation: true,
      nodeIntegration: false,
      backgroundThrottling: false,
      autoplayPolicy: 'no-user-gesture-required',
    },
  });
  win.setAlwaysOnTop(true, 'screen-saver');
  win.setVisibleOnAllWorkspaces(true);
  // Transparent areas pass clicks through; the renderer turns this off while hovering the pet.
  win.setIgnoreMouseEvents(true, { forward: true });
  win.loadFile(path.join(__dirname, 'renderer', 'index.html'));

  if (process.env.GIGGLES_DEBUG) {
    win.webContents.on('console-message', (e) => console.log('[pet]', e.message));
  }
  win.webContents.on('render-process-gone', (_e, details) => {
    console.error('[pet] renderer gone:', details.reason);
    setTimeout(() => win && !win.isDestroyed() && win.reload(), 500);
  });
}

// Resize around the pet's feet so it doesn't jump around on screen.
function applyScale() {
  if (!win) return;
  const b = win.getBounds();
  const { w, h } = petSize(settings.scale);
  win.setBounds({ x: Math.round(b.x + (b.width - w) / 2), y: b.y + b.height - h, width: w, height: h });
  ensureOnScreen();
  savePosition();
}

// Keep the whole pet inside the work area of the monitor it's on (it may peek a little past
// the sides), so a resolution / scaling / monitor change can't leave it under the taskbar.
function ensureOnScreen() {
  if (!win || win.isDestroyed() || dragTimer || flyTimer || walkTimer || away) return;
  const b = win.getBounds();
  const wa = screen.getDisplayMatching(b).workArea;
  const { w, h } = petSize(settings.scale);
  const x = Math.round(Math.min(Math.max(b.x, wa.x - w * 0.25), wa.x + wa.width - w * 0.75));
  const y = Math.round(Math.min(Math.max(b.y, wa.y - h * 0.3), wa.y + wa.height - h));
  if (x !== b.x || y !== b.y || b.width !== w || b.height !== h) {
    win.setBounds({ x, y, width: w, height: h });
    savePosition();
  }
}

let screenFixTimer = null;
function scheduleEnsureOnScreen() {
  clearTimeout(screenFixTimer);
  screenFixTimer = setTimeout(ensureOnScreen, 600); // let Windows finish re-laying out displays
}

function savePosition() {
  if (!win) return;
  const [x, y] = win.getPosition();
  settings.position = { x, y };
  saveSettings();
}

function openSettings(tab) {
  tab = typeof tab === 'string' ? tab : '';
  if (settingsWin && !settingsWin.isDestroyed()) {
    if (tab) settingsWin.webContents.send('open-tab', tab);
    settingsWin.show();
    settingsWin.focus();
    return;
  }
  settingsWin = new BrowserWindow({
    width: 620,
    height: 820,
    minWidth: 480,
    minHeight: 560,
    title: `${settings.petName} · Settings`,
    icon: ICON,
    autoHideMenuBar: true,
    backgroundColor: '#f4f7fc',
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      contextIsolation: true,
      nodeIntegration: false,
      spellcheck: false, // the spellchecker loads dictionaries we don't need
    },
  });
  settingsWin.loadFile(path.join(__dirname, 'renderer', 'settings.html'), { hash: tab });
  settingsWin.on('closed', () => (settingsWin = null));
}

// ---------- notifications ----------
function notify(title, body) {
  if (!settings.notifications || !Notification.isSupported()) return;
  new Notification({ title, body, icon: ICON, silent: true }).show();
}

// ---------- Claude Code hook events ----------
function handleHookEvent(evt) {
  const name = evt.hook_event_name || evt.event || '';
  const project = evt.cwd ? path.basename(evt.cwd) : '';
  const session = evt.session_id || 'default';
  const pet = settings.petName;
  if (evt.session_id) lastHookEvent = Date.now();

  switch (name) {
    case 'SessionStart':
      broadcast('pet-event', { state: 'hello', project, session });
      break;
    case 'UserPromptSubmit':
      taskStart.set(session, Date.now());
      broadcast('pet-event', { state: 'working', project, session, detail: 'Thinking…' });
      break;
    case 'PostToolUseFailure':
      broadcast('pet-event', { state: 'oops', project, session, detail: evt.tool_name || '' });
      break;
    case 'PreToolUse':
      broadcast('pet-event', { state: 'working', project, session, detail: describeTool(evt.tool_name) });
      break;
    case 'Stop': {
      const count = bumpStats(project);
      const took = taskStart.has(session) ? Date.now() - taskStart.get(session) : 0;
      taskStart.delete(session);
      broadcast('pet-event', { state: 'done', project, session, count, took });
      notify(`${pet} 🎉`, project ? `Claude finished in ${project}!` : 'Claude finished the task!');
      break;
    }
    case 'Notification':
      broadcast('pet-event', { state: 'attention', project, session, detail: evt.message || 'Claude needs you!' });
      notify(`${pet} 👋`, evt.message || 'Claude needs your attention');
      break;
    case 'SessionEnd':
      broadcast('pet-event', { state: 'bye', project, session });
      break;
    case 'settings':
      openSettings();
      break;
    case 'restart':
      restartPet();
      break;
    case 'vault':
      openVault();
      break;
    case 'site-test': // debug builds only: simulate the browser being on a URL
      if (process.env.GIGGLES_DEBUG) matchVaultSite(evt.detail);
      break;
    default:
      // manual / test states (scripts/send.js)
      if (['done', 'working', 'attention', 'hello', 'sleep', 'snack', 'dance', 'joke', 'tip', 'quote', 'codetest', 'music', 'call', 'preview', 'festival'].includes(name)) {
        broadcast('pet-event', { state: name, project, session, detail: evt.detail, sub: evt.sub });
      }
  }
}

const taskStart = new Map(); // session -> when the prompt was sent, for "took 7 min" on done

function describeTool(tool) {
  if (!tool) return 'Working…';
  const map = {
    Bash: 'Running a command…',
    PowerShell: 'Running a command…',
    Edit: 'Editing code…',
    MultiEdit: 'Editing code…',
    Write: 'Writing a file…',
    Read: 'Reading files…',
    Grep: 'Searching…',
    Glob: 'Looking for files…',
    WebFetch: 'Browsing the web…',
    WebSearch: 'Searching the web…',
    Agent: 'Calling helpers…',
    Task: 'Calling helpers…',
    TodoWrite: 'Making a plan…',
  };
  if (map[tool]) return map[tool];
  if (tool.startsWith('mcp__')) return 'Using a tool…';
  return `Using ${tool}…`;
}

function startServer() {
  const server = http.createServer((req, res) => {
    if (req.method === 'GET' && req.url === '/ping') {
      res.writeHead(200, { 'Content-Type': 'text/plain' });
      return res.end('giggles');
    }
    if (req.method !== 'POST' || req.url !== '/event') {
      res.writeHead(404);
      return res.end();
    }
    let body = '';
    req.on('data', (chunk) => {
      body += chunk;
      if (body.length > 1e6) req.destroy();
    });
    req.on('end', () => {
      try {
        handleHookEvent(JSON.parse(body || '{}'));
        res.writeHead(204);
      } catch {
        res.writeHead(400);
      }
      res.end();
    });
  });
  server.on('error', (err) => console.error('[pet] server error:', err.message));
  server.listen(PORT, '127.0.0.1');
}

// ---------- system monitor (music, mic, foreground app) ----------
let monitor = null;
let monitorRestart = null;

// Code editors / SQL tools where the pet reviews what you copy.
const CODE_APPS = ['ssms', 'devenv', 'azuredatastudio', 'code', 'dbeaver', 'datagrip64', 'rider64'];
let lastClip = null;

function watchClipboard(proc) {
  if (!settings.codeHelper || !CODE_APPS.includes(proc)) return;
  let text = '';
  try {
    text = clipboard.readText();
  } catch {
    return;
  }
  if (lastClip === null) lastClip = text; // ignore whatever was copied before we started watching
  if (!text || text === lastClip) return;
  lastClip = text;
  if (text.length >= 12 && text.length <= 20000) broadcast('code-clip', { text, app: proc });
}

// The browser address bar is only read while the vault is unlocked (to show saved logins).
const urlWanted = () => !!(vault && vault.isUnlocked() && settings.vaultHints);
const needMonitor = () => settings.media || settings.codeHelper || urlWanted();
let monitorWantsUrl = false;

function restartMonitorForUrl() {
  if (monitor && monitorWantsUrl === urlWanted()) return;
  stopMonitor();
  startMonitor();
  if (!urlWanted()) broadcast('vault-match', { items: [] });
}

function startMonitor() {
  if (process.platform !== 'win32' || monitor || !needMonitor()) return;
  lastClip = null;
  // Compiled monitor (npm run build-hook) uses ~25 MB; PowerShell fallback ~85 MB.
  const exe = app.isPackaged ? path.join(process.resourcesPath, 'pet-monitor.exe') : path.join(__dirname, 'build', 'pet-monitor.exe');
  // PowerShell can't read inside app.asar, so the script is unpacked next to it.
  const script = path.join(__dirname, 'system', 'monitor.ps1').replace(`app.asar${path.sep}`, `app.asar.unpacked${path.sep}`);
  monitorWantsUrl = urlWanted();
  const [cmd, args] = fs.existsSync(exe) ? [exe, []] : ['powershell', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', script]];
  monitor = spawn(cmd, args, {
    windowsHide: true,
    env: { ...process.env, GIGGLES_WANT_URL: monitorWantsUrl ? '1' : '0' },
  });
  readline.createInterface({ input: monitor.stdout }).on('line', (line) => {
    let data;
    try {
      data = JSON.parse(line);
    } catch {
      return; // partial line
    }
    const { url, ...rest } = data;
    broadcast('system', rest); // the URL itself never goes to the pet window
    const proc = String(data.fgProc || '').toLowerCase();
    watchClipboard(proc);
    // Clicking the pet's Copy buttons makes the pet the foreground app; keep the bubble.
    if (proc !== OWN_PROCESS) matchVaultSite(url);
  });
  const me = monitor;
  monitor.on('exit', () => {
    if (monitor !== me) return; // an older monitor we replaced on purpose
    monitor = null;
    if (needMonitor() && !app.isQuitting) {
      clearTimeout(monitorRestart);
      monitorRestart = setTimeout(startMonitor, 5000);
    }
  });
}

function stopMonitor() {
  clearTimeout(monitorRestart);
  if (monitor) {
    const m = monitor;
    monitor = null; // set first so the exit handler doesn't auto-restart it
    m.kill();
  }
}

// ---------- saved logins for the open site ----------
function hostOf(u) {
  const s = String(u || '').trim();
  if (!s || /\s/.test(s)) return '';
  try {
    return new URL(/^[a-z][\w+.-]*:\/\//i.test(s) ? s : `http://${s}`).host.toLowerCase().replace(/^www\./, '');
  } catch {
    return '';
  }
}

let lastSiteHost = '';
const OWN_PROCESS = path.parse(process.execPath).name.toLowerCase(); // "electron" or "giggles pet"
function matchVaultSite(url) {
  const host = urlWanted() ? hostOf(url) : '';
  if (host === lastSiteHost) return;
  lastSiteHost = host;
  if (!host) return broadcast('vault-match', { items: [] });
  // same host, or a subdomain of the saved host (saved "cyborgerp.com" matches "workhub.cyborgerp.com")
  const items = getVault().entriesForHost((saved) => host === saved || host.endsWith(`.${saved}`), hostOf);
  broadcast('vault-match', { host, items });
}

// ---------- walking ----------
// Windows timers tick every ~15.6 ms, so setInterval(16) really fires every ~31 ms (choppy).
// Move loops run at 8 ms (= one ~15.6 ms tick) and scale each step by the real time elapsed.
const MOVE_MS = 8;
const FRAME = 1000 / 60; // physics constants below are "per 60 fps frame"
let walkTimer = null;

function stopWalk() {
  if (!walkTimer) return;
  clearInterval(walkTimer);
  walkTimer = null;
  savePosition();
}

ipcMain.on('walk', (_e, dx) => {
  if (!win) return;
  stopWalk();
  const b = win.getBounds();
  const { workArea } = screen.getDisplayMatching(b);
  const target = Math.round(Math.min(workArea.x + workArea.width - b.width * 0.8, Math.max(workArea.x - b.width * 0.2, b.x + dx)));
  const dir = Math.sign(target - b.x);
  if (!dir) return broadcast('walk-done');
  let fx = b.x; // keep the fractional position; getPosition() rounds
  let last = performance.now();
  walkTimer = setInterval(() => {
    const now = performance.now();
    const dt = Math.min(4, (now - last) / FRAME);
    last = now;
    const y = win.getPosition()[1];
    fx += dir * 2 * dt;
    const arrived = dir > 0 ? fx >= target : fx <= target;
    if (arrived) fx = target;
    safeSetPosition(win, fx, y);
    if (arrived) {
      stopWalk();
      broadcast('walk-done');
    }
  }, MOVE_MS);
});
ipcMain.on('walk-stop', stopWalk);

// ---------- slingshot flight (across all monitors) ----------
let flyTimer = null;

// The work area under x (stacked monitors: the one at this height, else the next one down).
function areaAt(areas, x, y) {
  if (!areas.length || !Number.isFinite(x)) return screen.getPrimaryDisplay().workArea;
  const col = areas.filter((a) => x >= a.x && x < a.x + a.width);
  if (!col.length) {
    // in a gap between monitors: use the horizontally nearest one
    return areas.reduce((best, a) => {
      const d = Math.min(Math.abs(x - a.x), Math.abs(x - (a.x + a.width)));
      return !best || d < best.d ? { a, d } : best;
    }, null).a;
  }
  return col.find((a) => y >= a.y && y < a.y + a.height)
    || col.filter((a) => a.y >= y).sort((p, q) => p.y - q.y)[0]
    || col[col.length - 1];
}

// setPosition throws ("conversion failure") on NaN / Infinity / huge values; never let a
// bad frame crash the app.
function safeSetPosition(target, x, y) {
  if (!Number.isFinite(x) || !Number.isFinite(y)) return false;
  const clamp = (v) => Math.round(Math.max(-100000, Math.min(100000, v)));
  try {
    // crossing onto a monitor with other scaling makes Windows resize the window (pet gets cut in half): put the size back
    const { w, h } = petSize(settings.scale);
    const [cw, ch] = target.getSize();
    if (cw !== w || ch !== h) target.setBounds({ x: clamp(x), y: clamp(y), width: w, height: h });
    else target.setPosition(clamp(x), clamp(y));
    return true;
  } catch {
    return false;
  }
}

// Flies a pet window with gravity across all monitors, bouncing off the outer edges.
// opts.exit(side, speed) -> true lets it leave through that edge instead of bouncing
// (used to visit a teammate's screen); opts.onExit(side, motion) is called once it's gone.
function flyWindow(target, vx, vy, opts = {}) {
  const areas = screen.getAllDisplays().map((d) => d.workArea);
  const [w, h] = target.getSize();
  const left = Math.min(...areas.map((a) => a.x));
  const right = Math.max(...areas.map((a) => a.x + a.width));
  const minX = left - w * 0.2;
  const maxX = right - w * 0.8;
  const minY = Math.min(...areas.map((a) => a.y)) - h * 0.35;
  const G = 0.9; // a bit floaty, for long arcs
  const WALL_KEEP = 0.72; // speed kept after hitting a side edge
  let [x, y] = target.getPosition();
  vx = Math.max(-130, Math.min(130, Number(vx) || 0));
  vy = Math.max(-130, Math.min(130, Number(vy) || 0));
  const startArea = areaAt(areas, x + w / 2, y + h / 2);
  let bounces = 0;
  let frames = 0; // in 60 fps frames, so the 900-frame (15 s) safety limit stays the same
  let exiting = null; // 'left' | 'right' once it's flying off-screen
  let last = performance.now();

  const timer = setInterval(() => {
    if (target.isDestroyed()) return clearInterval(timer);
    const now = performance.now();
    const dt = Math.min(4, (now - last) / FRAME);
    last = now;
    frames += dt;
    vy += G * dt;
    x += vx * dt;
    y += vy * dt;

    if (exiting) {
      // keep flying until it's completely off the outer edge
      safeSetPosition(target, x, Math.min(y, minY + 4000));
      if ((exiting === 'left' && x < left - w) || (exiting === 'right' && x > right) || frames > 900) {
        clearInterval(timer);
        const area = areaAt(areas, Math.min(Math.max(x, left), right - 1), y + h / 2);
        if (opts.onExit) opts.onExit(exiting, { vx, vy, yFrac: Math.min(0.9, Math.max(0, (y - area.y) / area.height)) });
      }
      return;
    }

    for (const [side, hit] of [['left', x < minX], ['right', x > maxX]]) {
      if (!hit) continue;
      if (opts.exit && opts.exit(side, Math.abs(vx))) {
        exiting = side;
        return;
      }
      x = side === 'left' ? minX : maxX;
      vx = -vx * WALL_KEEP;
      bounces++;
      if (opts.onBounce) opts.onBounce();
    }
    if (y < minY) { y = minY; vy = Math.abs(vy) * 0.4; }

    const area = areaAt(areas, x + w / 2, y + h * 0.5);
    const floor = area.y + area.height - h;
    let grounded = false;
    if (y >= floor) {
      y = floor;
      if (vy > 7) {
        vy = -vy * 0.5;
        bounces++;
        if (opts.onBounce) opts.onBounce();
      } else {
        vy = 0;
        grounded = true;
      }
      vx *= Math.pow(0.82, dt); // ground friction
    }

    if (!safeSetPosition(target, x, y)) {
      // something produced a bad position: stop this flight and land where it's safe
      frames = 10000;
      x = Number.isFinite(x) ? x : target.getPosition()[0];
      grounded = true;
    }

    if ((grounded && Math.abs(vx) < 0.6) || frames > 900) {
      clearInterval(timer);
      // Settle exactly on the landing monitor's floor, fully on screen. Crossing monitors with
      // different scaling also distorts the window size, so restore it too.
      const b = target.getBounds();
      const wa = screen.getDisplayMatching(b).workArea;
      const size = petSize(settings.scale);
      const box = {
        x: Math.round(Math.min(Math.max(b.x, wa.x), wa.x + wa.width - size.w)),
        y: Math.round(wa.y + wa.height - size.h),
        width: size.w,
        height: size.h,
      };
      target.setBounds(box);
      target.setBounds(box); // second pass: Windows applies the new monitor's DPI after the first move
      if (opts.onDone) opts.onDone({ bounces, crossed: area !== startArea && areas.length > 1 });
    }
  }, MOVE_MS);
  return timer;
}

let launchBounds = null; // where the pet was when flung (the "away" card waits there)

ipcMain.on('fling', (_e, { vx, vy }) => fling(vx, vy));
// Cannon or rocket: the pet shows the launcher for a moment, then flies off that side (a visit if a teammate sits there).
function launch(kind, side) {
  if (!win || away || flyTimer) return;
  stopWalk();
  broadcast('pet-event', { state: 'launch', detail: kind, sub: side });
  const dir = side === 'left' ? -1 : 1;
  setTimeout(() => (kind === 'rocket' ? fling(dir * 34, -30) : fling(dir * 48, -14)), 1300);
}
function fling(vx, vy) {
  if (!win || away) return;
  stopWalk();
  clearInterval(flyTimer);
  launchBounds = win.getBounds();
  win.setIgnoreMouseEvents(true, { forward: true });
  flyTimer = flyWindow(win, vx, vy, {
    onBounce: () => broadcast('fly-bounce'),
    exit: canVisit,
    onExit: (side, motion) => {
      flyTimer = null;
      startVisit(side, motion);
    },
    onDone: (info) => {
      flyTimer = null;
      savePosition();
      broadcast('fly-done', info);
    },
  });
}

// ---------- visits: fling your pet onto a teammate's screen ----------
let away = null; // { to, toName, side, timer } while our pet is visiting someone
const guests = new Map(); // webContents id -> { win, from, enteredFrom, payload, flyby }
let boardCache = [];
let lastOfflineNote = 0;
let visitPlan = null; // { to, via: [ids it zooms past on the way] }
const VISIT_SPEED = 18; // px/frame needed to leave through the edge
const HOP_DELAY = 1400; // ms per screen it zooms across before arriving

const neighborsFor = (side) => (side === 'left' ? settings.neighborsLeft : settings.neighborsRight) || [];
const memberName = (id) => (boardCache.find((m) => m.id === id) || {}).ownerName || 'your teammate';
const isOnline = (id) => boardCache.some((m) => m.id === id && Date.now() - m.updatedAt < 5 * 60 * 1000);

function sendTeamMessage(to, kind, payload) {
  const be = teamBackend();
  if (!be) return Promise.reject(new Error('no team'));
  if (be.kind === 'cloud') return teamcloud.send(be.cfg, settings.memberId, to, kind, payload);
  try {
    team.send(be.folder, settings.memberId, to, kind, payload);
    return Promise.resolve();
  } catch (err) {
    return Promise.reject(err); // never throw: callers rely on .catch()
  }
}

// Called by the flight when the pet hits the left/right outer edge.
// Harder throws reach further down the row: <45 px/frame -> 1st desk, <80 -> 2nd, else 3rd+.
function canVisit(side, speed) {
  const row = neighborsFor(side);
  if (!row.length || away || speed < VISIT_SPEED || !teamBackend()) return false;
  const reach = Math.min(speed < 45 ? 0 : speed < 80 ? 1 : 2, row.length - 1);
  let target = -1;
  for (let i = reach; i >= 0; i--) if (isOnline(row[i])) { target = i; break; } // nearest online at or before reach
  if (target < 0) {
    if (Date.now() - lastOfflineNote > 15000) {
      lastOfflineNote = Date.now();
      broadcast('pet-event', { state: 'visit-offline', detail: memberName(row[0]) });
    }
    return false;
  }
  visitPlan = { to: row[target], via: row.slice(0, target).filter(isOnline) };
  return true;
}

function petLook() {
  return {
    petName: settings.petName,
    ownerName: settings.ownerName || 'A teammate',
    species: settings.species,
    equipped: settings.equipped,
  };
}

function startVisit(side, motion) {
  const { to, via } = visitPlan || { to: neighborsFor(side)[0], via: [] };
  visitPlan = null;
  away = { to, toName: memberName(to), side };
  // The pet's window waits at its old spot as a small "away" card with a Call back button.
  if (launchBounds) win.setBounds(launchBounds);
  const gift = giftInfo(settings.visitGift);
  broadcast('pet-event', { state: 'away', detail: away.toName, sub: gift ? `${gift.emoji} ${gift.name}` : '' });

  const motionInfo = { side, vx: motion.vx, vy: motion.vy, yFrac: motion.yFrac };
  via.forEach((id, i) => {
    sendTeamMessage(id, 'flyby', { ...motionInfo, ...petLook(), delay: i * HOP_DELAY }).catch(() => {});
  });
  sendTeamMessage(to, 'visit', {
    ...motionInfo,
    ...petLook(),
    delay: via.length * HOP_DELAY,
    gift: gift ? { kind: gift.kind, id: gift.id } : null,
    fight: !!settings.fightMode,
  })
    .then(() => { if (gift) updateSettings({ visitGift: '' }); }) // the gift is delivered once
    .catch(() => returnHome(null)); // couldn't send: come straight back
  // Safety net: come home even if the other pet never answers.
  away.timer = setTimeout(() => returnHome(null), 60 * 1000);
}

// "🏠 Call back": ask the host to send our pet home now (or come back anyway in a few seconds).
ipcMain.on('visit:recall', () => {
  if (!away) return;
  clearTimeout(away.timer);
  broadcast('pet-event', { state: 'recalling', detail: away.toName });
  sendTeamMessage(away.to, 'recall', {}).catch(() => {});
  away.timer = setTimeout(() => returnHome(null), 10 * 1000);
});

// Our pet flies back in through the edge it left from.
function returnHome(byName, reflected = false) {
  if (!away || !win || win.isDestroyed()) return;
  clearTimeout(away.timer);
  const { side } = away;
  away = null;
  const areas = screen.getAllDisplays().map((d) => d.workArea);
  const edge = side === 'left'
    ? areas.reduce((a, b) => (b.x < a.x ? b : a))
    : areas.reduce((a, b) => (b.x + b.width > a.x + a.width ? b : a));
  const { w, h } = petSize(settings.scale);
  const x = side === 'left' ? edge.x - w : edge.x + edge.width;
  const y = Math.round(edge.y + edge.height * 0.25);
  broadcast('pet-event', { state: 'home', detail: byName || '' });
  win.setBounds({ x, y, width: w, height: h });
  win.showInactive();
  clearInterval(flyTimer);
  flyTimer = flyWindow(win, side === 'left' ? 30 : -30, -12, {
    onBounce: () => broadcast('fly-bounce'),
    onDone: (info) => {
      flyTimer = null;
      savePosition();
      broadcast('fly-done', { ...info, home: true });
      // their shield sent our attack back at us
      if (reflected) setTimeout(() => broadcast('pet-event', { state: 'reflected', detail: byName || 'Your teammate' }), 400);
    },
  });
}

const WEAPONS = { bat: '🏏 bat', gloves: '🥊 boxing gloves' };

// Slides a window to (x, y) with a little hop.
function hopWindow(target, x, y, ms, done) {
  const [sx, sy] = target.getPosition();
  const t0 = performance.now();
  const timer = setInterval(() => {
    if (target.isDestroyed()) return clearInterval(timer);
    const k = Math.min(1, (performance.now() - t0) / ms);
    const e = 1 - Math.pow(1 - k, 3);
    safeSetPosition(target, sx + (x - sx) * e, sy + (y - sy) * e - Math.sin(k * Math.PI) * 60);
    if (k === 1) {
      clearInterval(timer);
      done();
    }
  }, MOVE_MS);
}

// The visitor hops next to our pet, a dust cloud hides both for a moment, then ours is bonked.
function startFight(gw, who, weapon) {
  const g = [...guests.values()].find((x) => x.win === gw);
  if (settings.shield && g && shieldsLeft() > 0) {
    settings.shieldsUsed = (settings.shieldsUsed || 0) + 1; // each blocked fight breaks one shield
    if (shieldsLeft() === 0) settings.shield = false;
    saveSettings();
    return shieldBlock(g, gw, who);
  }
  const finish = () => {
    if (gw.isDestroyed()) return;
    gw.webContents.send('guest-event', 'bonk');
    broadcast('pet-event', { state: 'bonked', detail: who, sub: weapon });
  };
  if (!win || win.isDestroyed() || away || dragTimer || flyTimer) return finish(); // our pet is busy: just the bonk
  const hb = win.getBounds();
  const gb = gw.getBounds();
  const fromLeft = gb.x + gb.width / 2 < hb.x + hb.width / 2;
  const x = Math.round(fromLeft ? hb.x - gb.width * 0.45 : hb.x + hb.width * 0.45);
  hopWindow(gw, x, hb.y + hb.height - gb.height, 450, () => {
    if (gw.isDestroyed()) return;
    gw.webContents.send('guest-event', 'fight');
    broadcast('pet-event', { state: 'fight', detail: fromLeft ? 'left' : 'right' });
    setTimeout(finish, 2400);
  });
}

// Shield up: the attacker hops in, bounces off a glowing shield and is sent home "reflected",
// where it bonks itself (its owner's pet shows the reverse spell).
function shieldBlock(g, gw, who) {
  const bounce = () => {
    if (gw.isDestroyed()) return;
    gw.webContents.send('guest-event', 'shield-hit');
    broadcast('pet-event', { state: 'shield', detail: who, sub: shieldsLeft() ? `🛡️ ${shieldsLeft()} left` : `Shield broke! Next in ${nextShieldIn()} tasks` });
    setTimeout(() => sendGuestHome(g, { reflected: true }), 1600);
  };
  if (!win || win.isDestroyed() || away || dragTimer || flyTimer) return bounce();
  const hb = win.getBounds();
  const gb = gw.getBounds();
  const fromLeft = gb.x + gb.width / 2 < hb.x + hb.width / 2;
  hopWindow(gw, Math.round(fromLeft ? hb.x - gb.width * 0.55 : hb.x + hb.width * 0.55), hb.y + hb.height - gb.height, 450, bounce);
}

// A teammate's pet arrives on our screen as a guest window.
// flyby = true: it just zooms across our screen on its way to someone further down the row.
function spawnGuest(from, p, flyby = false) {
  if ([...guests.values()].filter((g) => !g.flyby).length >= 3 && !flyby) {
    sendTeamMessage(from, 'return', { byName: settings.ownerName || 'A teammate' }).catch(() => {});
    return;
  }
  const gift = !flyby && p.gift ? giftInfo(`${p.gift.kind}:${p.gift.id}`) : null;
  const who = `${String(p.ownerName || 'A teammate').slice(0, 40)}'s ${String(p.petName || 'pet').slice(0, 40)}`;
  const enteredFrom = p.side === 'right' ? 'left' : 'right'; // they threw it right -> it comes in on our left
  const areas = screen.getAllDisplays().map((d) => d.workArea);
  const edge = enteredFrom === 'left'
    ? areas.reduce((a, b) => (b.x < a.x ? b : a))
    : areas.reduce((a, b) => (b.x + b.width > a.x + a.width ? b : a));
  const { w, h } = petSize(settings.scale);
  const gw = new BrowserWindow({
    width: w,
    height: h,
    x: enteredFrom === 'left' ? edge.x - w : edge.x + edge.width,
    y: Math.round(edge.y + edge.height * Math.min(0.6, Math.max(0.05, Number(p.yFrac) || 0.3))),
    transparent: true,
    frame: false,
    resizable: false,
    skipTaskbar: true,
    alwaysOnTop: true,
    hasShadow: false,
    focusable: false,
    show: false,
    webPreferences: { preload: path.join(__dirname, 'preload.js'), contextIsolation: true, nodeIntegration: false, backgroundThrottling: false },
  });
  gw.setAlwaysOnTop(true, 'screen-saver');
  gw.setIgnoreMouseEvents(true, { forward: true });
  const id = gw.webContents.id;
  guests.set(id, { win: gw, from, enteredFrom, payload: p, flyby, gift });
  gw.on('closed', () => guests.delete(id));
  gw.loadFile(path.join(__dirname, 'renderer', 'guest.html'));
  gw.webContents.once('did-finish-load', () => {
    gw.webContents.send('guest-init', {
      petName: String(p.petName || 'Pet').slice(0, 40),
      ownerName: String(p.ownerName || 'A teammate').slice(0, 40),
      species: String(p.species || 'cat'),
      equipped: p.equipped && typeof p.equipped === 'object' ? p.equipped : {},
      hostName: settings.ownerName || 'friend',
      scale: settings.scale,
      sound: settings.sound,
      volume: settings.volume,
      flyby,
      gift,
    });
    gw.showInactive();
    const close = () => !gw.isDestroyed() && gw.close();
    if (flyby) {
      // zoom straight across and out the other side
      flyWindow(gw, enteredFrom === 'left' ? 75 : -75, -9, {
        exit: (side) => side !== enteredFrom,
        onExit: close,
        onDone: close,
      });
      return;
    }
    const speed = Math.min(60, Math.max(22, Math.abs(Number(p.vx) || 30)));
    flyWindow(gw, enteredFrom === 'left' ? speed : -speed, Math.max(-25, Math.min(5, Number(p.vy) || -8)), {
      onBounce: () => !gw.isDestroyed() && gw.webContents.send('guest-event', 'bounce'),
      onDone: () => {
        if (gw.isDestroyed()) return;
        gw.webContents.send('guest-event', 'landed');
        // fight mode, or thrown while holding a bat / gloves: it fights our pet, which puffs up for a while
        const weapon = WEAPONS[p.equipped && p.equipped.prop] || (p.fight ? '👊 punch' : '');
        if (weapon) setTimeout(() => !gw.isDestroyed() && startFight(gw, who, weapon), 1000);
      },
    });
  });
  broadcast('pet-event', flyby ? { state: 'flyby-seen', detail: who } : { state: 'guest-arrived', detail: who });
}

// The host accepts the gift a guest brought.
ipcMain.on('guest:accept', (e) => {
  const g = guestOf(e);
  if (!g || !g.gift || g.giftTaken) return;
  g.giftTaken = true;
  const gift = g.gift;
  const fromName = String(g.payload.ownerName || 'A teammate').slice(0, 40);
  if (gift.kind === 'acc') {
    // A gifted accessory is yours to keep: unlock it and put it on.
    if (!settings.collected.includes(gift.id)) settings.collected = [...settings.collected, gift.id];
    settings.equipped = { ...settings.equipped, [gift.slot]: gift.id };
    saveSettings();
    broadcast('settings', { equipped: settings.equipped, collected: settings.collected });
    if (settingsWin && !settingsWin.isDestroyed()) settingsWin.webContents.send('settings', settings);
    publishTeam();
  }
  broadcast('pet-event', { state: 'gift-received', detail: `${gift.emoji} ${gift.name}`, sub: fromName, acc: gift.kind === 'acc' });
  sendTeamMessage(g.from, 'thanks', { byName: settings.ownerName || 'A teammate', gift: `${gift.emoji} ${gift.name}` }).catch(() => {});
});

// The guest flies back out the way it came, then tells its owner to bring it home.
function sendGuestHome(g, extra = {}) {
  if (!g || g.leaving || g.win.isDestroyed()) return;
  const back = { byName: settings.ownerName || 'A teammate', ...extra };
  g.leaving = true;
  g.win.webContents.send('guest-event', 'leaving');
  flyWindow(g.win, g.enteredFrom === 'left' ? -40 : 40, -16, {
    exit: (side) => side === g.enteredFrom,
    onExit: () => {
      if (!g.win.isDestroyed()) g.win.close();
      sendTeamMessage(g.from, 'return', back).catch(() => {});
    },
    onDone: () => {
      // landed instead of leaving (shouldn't happen): just close it
      if (!g.win.isDestroyed()) g.win.close();
      sendTeamMessage(g.from, 'return', back).catch(() => {});
    },
  });
}

const guestOf = (e) => guests.get(e.sender.id);
ipcMain.on('guest:leave', (e) => sendGuestHome(guestOf(e)));
ipcMain.on('guest:poke', (e) => {
  const g = guestOf(e);
  if (g && !g.poked) {
    g.poked = true; // one "tickled" message per visit
    sendTeamMessage(g.from, 'poke', { byName: settings.ownerName || 'A teammate' }).catch(() => {});
  }
});

// ---------- chat with teammates ----------
let chatStore = null;
let chatWin = null;
const getChat = () => chatStore || (chatStore = new chat.ChatStore(path.join(app.getPath('userData'), 'messages.json')));
// The key for sealing messages: the team code (Supabase) or the shared folder path.
const chatSecret = () => (settings.teamMode === 'cloud' ? settings.teamCode : `folder:${settings.teamFolder}`);

function chatChanged(withId) {
  if (chatWin && !chatWin.isDestroyed()) chatWin.webContents.send('chat-update', withId);
}

async function sendChat(to, text) {
  const body = chat.cleanText(text);
  if (!body) throw new Error('Type a message first');
  if (!teamBackend()) throw new Error('Join a team first (Team tab)');
  await sendTeamMessage(to, 'msg', { fromName: settings.ownerName || 'A teammate', ...chat.seal(chatSecret(), { text: body, at: Date.now() }) });
  getChat().add({ with: to, withName: memberName(to), dir: 'out', text: body });
  chatChanged(to);
}

function receiveChat(from, p) {
  let body;
  try {
    body = chat.open(chatSecret(), p);
  } catch {
    return; // sealed with a different team code
  }
  const fromName = String(p.fromName || memberName(from)).slice(0, 40);
  const item = getChat().add({ with: from, withName: fromName, dir: 'in', text: body.text, file: body.file, at: Date.now() });
  const said = item.text || (item.file ? `📎 ${item.file.name}` : '');
  chatChanged(from);
  broadcast('pet-event', { state: 'chat', detail: said, sub: fromName, from });
  notify(`💬 ${fromName}`, said);
}

// ---------- chat attachments (PDFs, documents, photos, pasted screenshots) ----------
// Encrypted on this PC, uploaded in ~512 KB pieces (supabase/files.sql or the shared folder),
// fetched by the receiver when they open it. Local copies and server copies go after 12 hours.
const FILE_PART = 512 * 1024;
const chatFilesDir = () => path.join(app.getPath('userData'), 'chat-files');
const localFile = (f) => path.join(chatFilesDir(), `${f.id}__${f.name}`);

function pruneChatFiles() {
  let names = [];
  try { names = fs.readdirSync(chatFilesDir()); } catch { return; }
  for (const n of names) {
    const p = path.join(chatFilesDir(), n);
    try { if (Date.now() - fs.statSync(p).mtimeMs > chat.FILE_TTL_MS) fs.rmSync(p); } catch { /* in use */ }
  }
}

async function sendChatFile(to, { name, type, data, caption } = {}) {
  const be = teamBackend();
  if (!be) throw new Error('Join a team first (Team tab)');
  const buf = Buffer.from(data || []);
  if (!buf.length) throw new Error('That file is empty');
  if (buf.length > chat.MAX_FILE) throw new Error('Files can be up to 10 MB');
  const sealed = chat.sealBytes(chatSecret(), buf);
  const parts = Math.ceil(sealed.data.length / FILE_PART);
  const file = chat.cleanFile({ id: crypto.randomUUID(), name, size: buf.length, type, parts, iv: sealed.iv, tag: sealed.tag });
  for (let i = 0; i < parts; i++) {
    const piece = sealed.data.subarray(i * FILE_PART, (i + 1) * FILE_PART).toString('base64');
    if (be.kind === 'cloud') await teamcloud.filePut(be.cfg, file.id, i, piece);
    else team.filePut(be.folder, file.id, i, piece);
  }
  const text = chat.cleanText(caption);
  await sendTeamMessage(to, 'msg', { fromName: settings.ownerName || 'A teammate', ...chat.seal(chatSecret(), { text, file, at: Date.now() }) });
  fs.mkdirSync(chatFilesDir(), { recursive: true });
  fs.writeFileSync(localFile(file), buf); // our own copy, so we see what we sent
  getChat().add({ with: to, withName: memberName(to), dir: 'out', text, file });
  chatChanged(to);
}

// The decrypted bytes of an attachment: our local copy, or fetched and decrypted now.
async function chatFileBytes(fileId) {
  const item = getChat().items.find((m) => m.file && m.file.id === fileId);
  if (!item) throw new Error('That message is gone');
  const f = item.file;
  try { return { f, buf: fs.readFileSync(localFile(f)) }; } catch { /* not here yet */ }
  const be = teamBackend();
  if (!be) throw new Error('Join a team first (Team tab)');
  const pieces = [];
  for (let i = 0; i < f.parts; i++) {
    const b64 = be.kind === 'cloud' ? await teamcloud.fileGet(be.cfg, f.id, i) : team.fileGet(be.folder, f.id, i);
    if (!b64) throw new Error('This file has expired (files are kept for 12 hours)');
    pieces.push(Buffer.from(b64, 'base64'));
  }
  const buf = chat.openBytes(chatSecret(), f, Buffer.concat(pieces));
  fs.mkdirSync(chatFilesDir(), { recursive: true });
  fs.writeFileSync(localFile(f), buf);
  return { f, buf };
}

function openChat(withId) {
  const target = typeof withId === 'string' ? withId : '';
  if (chatWin && !chatWin.isDestroyed()) {
    if (target) chatWin.webContents.send('chat-select', target);
    chatWin.show();
    chatWin.focus();
    return;
  }
  chatWin = new BrowserWindow({
    width: 760,
    height: 560,
    minWidth: 520,
    minHeight: 420,
    title: 'Team chat',
    icon: ICON,
    autoHideMenuBar: true,
    backgroundColor: '#0f1424',
    webPreferences: { preload: path.join(__dirname, 'preload.js'), contextIsolation: true, nodeIntegration: false, spellcheck: false },
  });
  chatWin.loadFile(path.join(__dirname, 'renderer', 'chat.html'), { hash: target });
  chatWin.on('closed', () => (chatWin = null));
}

ipcMain.handle('chat:state', async () => {
  if (teamBackend()) await readBoard().catch(() => {});
  const unread = getChat().unread();
  const lastAt = getChat().lastAt();
  const members = boardCache
    .filter((m) => m.id !== settings.memberId)
    .map((m) => ({ id: m.id, ownerName: m.ownerName, petName: m.petName, species: m.species, equipped: m.equipped, online: isOnline(m.id), unread: unread[m.id] || 0, lastAt: lastAt[m.id] || 0 }))
    .sort((a, b) => b.lastAt - a.lastAt || Number(b.online) - Number(a.online) || a.ownerName.localeCompare(b.ownerName));
  return { team: !!teamBackend(), me: settings.memberId, myName: settings.ownerName, members };
});
ipcMain.handle('chat:thread', (_e, withId) => {
  getChat().markRead(String(withId));
  return getChat().thread(String(withId));
});
ipcMain.handle('chat:send', async (_e, { to, text } = {}) => {
  try {
    await sendChat(String(to), text);
    return { ok: true };
  } catch (err) {
    return { ok: false, error: err.message };
  }
});
ipcMain.on('chat:open', (_e, withId) => openChat(withId));
ipcMain.handle('chat:send-file', async (_e, { to, name, type, data, caption } = {}) => {
  try {
    await sendChatFile(String(to), { name: String(name || 'file'), type: String(type || ''), data, caption });
    return { ok: true };
  } catch (err) {
    return { ok: false, error: /pet_file_put|not found/i.test(err.message) ? 'Run supabase/files.sql in Supabase first' : err.message };
  }
});
// 'url': a data URL (to show a photo), 'open': open with the default app, 'save': save as…
ipcMain.handle('chat:file', async (e, { id, mode } = {}) => {
  try {
    const { f, buf } = await chatFileBytes(String(id));
    if (mode === 'url') return { ok: true, url: `data:${f.type};base64,${buf.toString('base64')}` };
    if (mode === 'save') {
      const r = await dialog.showSaveDialog(BrowserWindow.fromWebContents(e.sender), { defaultPath: f.name });
      if (!r.canceled && r.filePath) fs.writeFileSync(r.filePath, buf);
      return { ok: true };
    }
    const err = await shell.openPath(localFile(f));
    return err ? { ok: false, error: err } : { ok: true };
  } catch (err) {
    return { ok: false, error: err.message };
  }
});

// Chats vanish after 24 hours: clean the local history every hour (and refresh an open chat window).
setInterval(() => {
  if (getChat().prune()) chatChanged('');
  pruneChatFiles();
}, 60 * 60 * 1000);

// Check our inbox every few seconds while we're on a team.
let inboxBusy = false;
setInterval(async () => {
  const be = teamBackend();
  if (UI_ONLY || !be || inboxBusy) return; // in UI-only mode the native pet reads the inbox
  inboxBusy = true;
  try {
    const msgs = be.kind === 'cloud' ? await teamcloud.inbox(be.cfg, settings.memberId) : team.inbox(be.folder, settings.memberId);
    for (const m of msgs) {
      const p = m.payload || {};
      const delay = Math.min(8000, Math.max(0, Number(p.delay) || 0)); // after it zoomed past the desks in between
      if (m.kind === 'visit') setTimeout(() => spawnGuest(m.from, p), delay);
      else if (m.kind === 'flyby') setTimeout(() => spawnGuest(m.from, p, true), delay);
      else if (m.kind === 'recall') {
        for (const g of guests.values()) if (g.from === m.from && !g.flyby) sendGuestHome(g);
      } else if (m.kind === 'thanks') {
        broadcast('pet-event', { state: 'thanks', detail: String(p.byName || 'Your teammate').slice(0, 40), sub: String(p.gift || '').slice(0, 60) });
      }
      else if (m.kind === 'return' && away && m.from === away.to) returnHome(String(p.byName || '').slice(0, 40), p.reflected === true);
      else if (m.kind === 'poke') broadcast('pet-event', { state: 'poked', detail: String(p.byName || 'Someone').slice(0, 40) });
      else if (m.kind === 'msg') receiveChat(m.from, p);
    }
  } catch {
    // offline or not set up yet; try again next tick
  } finally {
    inboxBusy = false;
  }
}, 3000);

// ---------- IPC ----------
// Works for the pet and for guest windows (each sets its own click-through).
ipcMain.on('set-ignore-mouse', (e, ignore) => {
  const w = BrowserWindow.fromWebContents(e.sender);
  if (w && !w.isDestroyed()) w.setIgnoreMouseEvents(ignore, { forward: true });
});

ipcMain.on('move-by', (_e, { dx, dy }) => {
  if (!win) return;
  if (flyTimer) {
    // caught mid-air
    clearInterval(flyTimer);
    flyTimer = null;
    broadcast('fly-done', {});
  }
  const [x, y] = win.getPosition();
  safeSetPosition(win, x + Number(dx), y + Number(dy));
});
// Drag follows the real cursor position (no accumulated deltas), so the pet
// stays glued under the mouse even on scaled / mixed-DPI monitors.
let dragTimer = null;
// Also used by visiting pets (guest windows), so you can pick one up and park it aside.
ipcMain.on('drag-start', (e) => {
  const target = BrowserWindow.fromWebContents(e.sender);
  if (!target || target.isDestroyed()) return;
  if (target === win) {
    stopWalk();
    if (flyTimer) {
      // caught mid-air
      clearInterval(flyTimer);
      flyTimer = null;
      broadcast('fly-done', {});
    }
  }
  const c = screen.getCursorScreenPoint();
  const b = target.getBounds();
  const size = petSize(settings.scale);
  const offset = { dx: c.x - b.x, dy: c.y - b.y };
  clearInterval(dragTimer);
  dragTimer = setInterval(() => {
    if (target.isDestroyed()) return clearInterval(dragTimer);
    const p = screen.getCursorScreenPoint();
    const x = p.x - offset.dx;
    const y = p.y - offset.dy;
    const cur = target.getBounds();
    if (cur.x !== x || cur.y !== y || cur.width !== size.w || cur.height !== size.h) {
      target.setBounds({ x, y, width: size.w, height: size.h });
    }
  }, MOVE_MS); // one Windows timer tick (~15.6 ms); 16 here would mean ~31 ms
});
ipcMain.on('drag-end', (e) => {
  clearInterval(dragTimer);
  dragTimer = null;
  if (BrowserWindow.fromWebContents(e.sender) !== win) return; // a guest stays where it was dropped
  ensureOnScreen(); // dropped below the taskbar or off the edge? pop back into view
  savePosition();
});

ipcMain.handle('settings:get', () => settings);
ipcMain.handle('settings:set', (_e, patch) => {
  updateSettings(patch || {});
  return settings;
});
ipcMain.handle('hooks:status', () => hooks.status(HOOK_COMMAND));
ipcMain.handle('hooks:install', () => {
  settings.hooksWanted = true;
  saveSettings();
  return hooks.install(HOOK_COMMAND);
});
ipcMain.handle('hooks:remove', () => {
  settings.hooksWanted = false;
  saveSettings();
  return hooks.remove(HOOK_COMMAND);
});

ipcMain.handle('update:state', () => setUpdateState(updateState));
ipcMain.handle('update:check', () => checkForUpdates());
ipcMain.handle('update:install', () => installUpdate());
ipcMain.handle('update:pick', async () => {
  const res = await dialog.showOpenDialog(settingsWin || win, {
    title: 'Folder where new pet versions are published',
    properties: ['openDirectory', 'createDirectory'],
  });
  if (!res.canceled && res.filePaths[0]) updateSettings({ updateSource: res.filePaths[0] });
  return setUpdateState(updateState);
});
// Dev checkout only: bump version, build installer and publish it to the update folder.
ipcMain.handle('update:publish', (_e, { level = 'patch', notes = '' } = {}) => new Promise((resolve, reject) => {
  // A custom folder source publishes there; otherwise tag + push and GitHub builds the release.
  const source = updateSource();
  const folderArgs = source && !updater.isUrl(source) ? ['--folder', source] : [];
  const child = spawn('node', [path.join(__dirname, 'scripts', 'release.js'), level === 'minor' ? 'minor' : 'patch', ...folderArgs, '--notes', String(notes).slice(0, 200)], {
    cwd: __dirname,
    windowsHide: true,
  });
  let log = '';
  child.stdout.on('data', (d) => (log += d));
  child.stderr.on('data', (d) => (log += d));
  child.on('error', reject);
  child.on('exit', (code) => {
    const m = log.match(/Published (.+?)[.:]?\s*$/m);
    if (code === 0 && m) resolve(m[1]);
    else reject(new Error(log.split('\n').filter(Boolean).slice(-3).join(' ') || `exit code ${code}`));
  });
}));
ipcMain.handle('share:create', async () => {
  const file = await createSharePackage();
  shell.showItemInFolder(file);
  return file;
});
ipcMain.handle('app:info', () => ({ packaged: app.isPackaged, version: app.getVersion() }));

// Builds the Windows installer (dev checkout only).
ipcMain.handle('build:installer', () => new Promise((resolve, reject) => {
  const child = spawn('npm', ['run', 'dist'], { cwd: __dirname, shell: true, windowsHide: true });
  let log = '';
  child.stdout.on('data', (d) => (log += d));
  child.stderr.on('data', (d) => (log += d));
  child.on('exit', (code) => {
    const distDir = path.join(__dirname, 'dist');
    const setup = fs.existsSync(distDir)
      && fs.readdirSync(distDir).filter((f) => /^Giggles-Pet-Setup.*\.exe$/.test(f)).map((f) => path.join(distDir, f))
        .sort((a, b) => fs.statSync(b).mtimeMs - fs.statSync(a).mtimeMs)[0];
    if (code === 0 && setup) {
      shell.showItemInFolder(setup);
      resolve(setup);
    } else {
      reject(new Error(log.split('\n').filter(Boolean).slice(-4).join(' ') || `exit code ${code}`));
    }
  });
}));

ipcMain.handle('team:get', async () => {
  const be = teamBackend();
  let members = [];
  let error = lastTeamError;
  if (be) {
    try {
      members = await readBoard();
      error = '';
    } catch (err) {
      error = err.message;
    }
  }
  return {
    mode: be ? be.kind : '',
    folder: settings.teamFolder,
    cloudUrl: settings.cloudUrl || TEAM_CLOUD_DEFAULTS.url || '',
    hasDefaultCloud: !!(TEAM_CLOUD_DEFAULTS.url && TEAM_CLOUD_DEFAULTS.key),
    me: settings.memberId,
    members,
    error,
    // shown on the Team tab so you can invite people (only cloud teams have a code)
    code: be && be.kind === 'cloud' ? settings.teamCode : '',
    invite: be && be.kind === 'cloud' ? inviteText() : '',
  };
});
// Join the Supabase leaderboard: verifies the URL/key/code by publishing our row first.
ipcMain.handle('team:join-cloud', (_e, opts = {}) => joinCloud(opts));
async function joinCloud({ url, key, code } = {}) {
  const cfg = {
    url: String(url || TEAM_CLOUD_DEFAULTS.url || '').trim(),
    key: String(key || TEAM_CLOUD_DEFAULTS.key || '').trim(),
    code: String(code || '').trim(),
  };
  try {
    await teamcloud.publish(cfg, teamMember());
  } catch (err) {
    return { ok: false, error: err.message };
  }
  updateSettings({ teamMode: 'cloud', cloudUrl: url || '', cloudKey: key || '', teamCode: cfg.code });
  return { ok: true };
}

// ---------- invite links: giggles-pet://join/<code> ----------
const PROTOCOL = 'giggles-pet';
const DOWNLOAD_URL = `${require('./package.json').updateUrl}/Giggles-Pet-Setup.exe`;
function inviteLink() {
  if (settings.teamMode !== 'cloud' || !settings.teamCode) return '';
  const custom = settings.cloudUrl ? `?u=${encodeURIComponent(settings.cloudUrl)}&k=${encodeURIComponent(settings.cloudKey)}` : '';
  return `${PROTOCOL}://join/${encodeURIComponent(settings.teamCode)}${custom}`;
}
function inviteText() {
  return `Join my Giggles Pet team! 🐾
1. Install: ${DOWNLOAD_URL}
2. Click to join: ${inviteLink()}
(or Pet → Settings → Team → paste this whole message as the team code)`;
}
// Windows starts us (or pokes the running pet) with the link as an argument.
async function joinFromLink(argv) {
  const raw = argv.find((a) => a.startsWith(`${PROTOCOL}://`));
  if (!raw) return false;
  let u;
  try { u = new URL(raw); } catch { return true; }
  const code = decodeURIComponent(u.pathname.replace(/^\/+/, '')).trim();
  if (u.host !== 'join' || !code || code.length > 120) return true;
  const url = u.searchParams.get('u') || '';
  const key = u.searchParams.get('k') || '';
  // a link can come from anyone: always ask, and say where a custom server would send our pet's data
  const where = url ? `\nServer: ${url.replace(/^https?:\/\//, '').slice(0, 80)}` : '';
  const current = settings.teamMode ? '\nYour pet will leave its current team.' : '';
  const { response } = await dialog.showMessageBox({
    type: 'question', buttons: ['Join team', 'Cancel'], defaultId: 0, cancelId: 1,
    title: 'Giggles Pet', message: 'Join this Giggles Pet team?', detail: `Team code: ${code}${where}${current}`,
  });
  if (response !== 0) return true;
  const r = await joinCloud({ url, key, code });
  broadcast('pet-event', r.ok
    ? { state: 'festival', detail: `🎉 Joined the team, ${settings.ownerName || 'friend'}!`, sub: '🏆 Say hi on the leaderboard' }
    : { state: 'attention', detail: `Couldn't join: ${r.error}` });
  if (r.ok) { publishTeam(); openSettings('team'); }
  return true;
}
ipcMain.handle('team:pick', async () => {
  const res = await dialog.showOpenDialog(settingsWin || win, {
    title: 'Choose a folder your whole team can access',
    properties: ['openDirectory', 'createDirectory'],
  });
  if (res.canceled || !res.filePaths[0]) return settings.teamFolder;
  updateSettings({ teamMode: 'folder', teamFolder: res.filePaths[0] });
  publishTeam();
  return settings.teamFolder;
});
ipcMain.handle('team:leave', () => {
  updateSettings({ teamMode: '', teamFolder: '', teamCode: '' });
  return '';
});
ipcMain.handle('team:open', () => settings.teamFolder && shell.openPath(team.dirOf(settings.teamFolder)));
ipcMain.on('pet:trigger', (_e, { state, detail }) => broadcast('pet-event', { state, detail, session: 'manual' }));
ipcMain.on('open-settings', openSettings);
ipcMain.on('open-vault', () => openVault());
// Only our own download links / release folder (never arbitrary URLs from a page).
ipcMain.on('open-external', (_e, url) => {
  const allowed = manualDownloadUrl();
  if (url && url === allowed) updater.isUrl(url) ? shell.openExternal(url) : shell.openPath(url);
});

ipcMain.on('context-menu', () => {
  const trigger = (state, detail) => () => broadcast('pet-event', { state, detail, session: 'manual' });
  const menu = Menu.buildFromTemplate(cleanMenu([
    { label: `${settings.petName}${settings.ownerName ? ` · ${settings.ownerName}'s pet` : ''}`, enabled: false },
    { type: 'separator' },
    { label: 'Settings ⚙️', click: () => openSettings('pet') },
    { label: 'Wardrobe 👕', click: () => openSettings('wardrobe') },
    { label: 'Team leaderboard 🏆', click: () => openSettings('team') },
    {
      label: 'Invite to team 🔗 (copy link)',
      visible: !!inviteLink(),
      click: () => {
        clipboard.writeText(inviteText());
        broadcast('pet-event', { state: 'badge', detail: '🔗 Invite copied!', sub: 'Paste it in WhatsApp or Teams' });
      },
    },
    { label: 'Password vault 🔐', click: openVault },
    { label: 'Message a teammate 💬', click: () => openChat() },
    {
      label: `Gift for next visit 🎁${settings.visitGift ? ` (${(giftInfo(settings.visitGift) || {}).emoji || ''})` : ''}`,
      submenu: [
        { label: 'No gift', type: 'radio', checked: !settings.visitGift, click: () => updateSettings({ visitGift: '' }) },
        { type: 'separator' },
        ...require('./renderer/accessories.js').TREATS.map((t) => ({
          label: `${t.emoji} ${t.name}`,
          type: 'radio',
          checked: settings.visitGift === `treat:${t.id}`,
          click: () => updateSettings({ visitGift: `treat:${t.id}` }),
        })),
        { type: 'separator' },
        { label: 'Give one of your accessories:', enabled: false },
        ...ACCESSORIES.filter((a) => isUnlocked(a, settings.stats.total, settings.collected)).map((a) => ({
          label: `${a.emoji} ${a.name}`,
          type: 'radio',
          checked: settings.visitGift === `acc:${a.id}`,
          click: () => updateSettings({ visitGift: `acc:${a.id}` }),
        })),
      ],
    },
    {
      label: shieldsLeft() ? `Shield 🛡️ ×${shieldsLeft()} (fights bounce back)` : `Shield 🛡️ ×0 (next in ${nextShieldIn()} tasks)`,
      type: 'checkbox',
      enabled: shieldsLeft() > 0,
      checked: !!settings.shield && shieldsLeft() > 0,
      click: () => updateSettings({ shield: !settings.shield }),
    },
    {
      label: 'Snowfall ❄️ (December)',
      type: 'checkbox',
      checked: settings.snowfall !== false,
      click: () => updateSettings({ snowfall: settings.snowfall === false }),
    },
    {
      label: 'Fight mode 🥊 (thrown pet fights)',
      type: 'checkbox',
      checked: !!settings.fightMode,
      click: () => updateSettings({ fightMode: !settings.fightMode }),
    },
    {
      label: 'Size',
      submenu: SIZES.map((s) => ({
        label: s.label,
        type: 'radio',
        checked: Math.abs(settings.scale - s.scale) < 0.01,
        click: () => updateSettings({ scale: s.scale }),
      })),
    },
    {
      label: 'Change pet',
      submenu: SPECIES.map((s) => ({
        label: s.name,
        type: 'radio',
        checked: settings.species === s.id,
        click: () => updateSettings({ species: s.id }),
      })),
    },
    {
      label: 'Have fun 🎈',
      submenu: [
        { label: 'Feed a snack 🍪', click: trigger('snack') },
        { label: 'Dance party 💃', click: trigger('dance') },
        { label: 'Tell me a joke 😂', click: trigger('joke') },
        { label: 'Give me a tip 💡', click: trigger('tip') },
        { label: 'Motivate me 💪', click: trigger('quote') },
        { label: 'Celebrate 🎉', click: trigger('done') },
        { label: 'Nap time 😴', click: trigger('sleep') },
        { type: 'separator' },
        { label: 'Cannon launch ⬅ left', enabled: !away, click: () => launch('cannon', 'left') },
        { label: 'Cannon launch ➡ right', enabled: !away, click: () => launch('cannon', 'right') },
        { label: 'Rocket launch ⬅ left', enabled: !away, click: () => launch('rocket', 'left') },
        { label: 'Rocket launch ➡ right', enabled: !away, click: () => launch('rocket', 'right') },
      ],
    },
    { type: 'separator' },
    { label: 'Sound', type: 'checkbox', checked: settings.sound, click: (i) => updateSettings({ sound: i.checked }) },
    { label: 'Walk around', type: 'checkbox', checked: settings.roam, click: (i) => updateSettings({ roam: i.checked }) },
    { label: 'React to music & calls', type: 'checkbox', checked: settings.media, click: (i) => updateSettings({ media: i.checked }) },
    { type: 'separator' },
    { label: 'Restart pet 🔄', click: restartPet },
    { label: `Quit ${settings.petName}`, click: () => app.quit() },
  ]));
  menu.popup({ window: win });
});

// ---------- vault (encrypted passwords & notes, this PC only) ----------
let vault = null;
let vaultWin = null;
let vaultLockTimer = null;
let clipClearTimer = null;
const VAULT_IDLE_MS = 5 * 60 * 1000;

function getVault() {
  if (!vault) vault = new Vault(process.env.GIGGLES_VAULT_FILE || path.join(app.getPath('userData'), 'vault.json'));
  return vault;
}

// Idle auto-lock only if the user picked one; by default the vault stays open
// until the Lock button or the app/PC restarts (the key only lives in memory).
function touchVault() {
  clearTimeout(vaultLockTimer);
  const minutes = Number(settings.vaultAutoLock);
  if (getVault().isUnlocked() && minutes > 0) vaultLockTimer = setTimeout(lockVault, minutes * 60 * 1000);
}

function vaultChanged() {
  broadcast('vault-state', vaultStatus());
  restartMonitorForUrl();
}

function lockVault() {
  clearTimeout(vaultLockTimer);
  const wasUnlocked = getVault().isUnlocked();
  getVault().lock();
  if (vaultWin && !vaultWin.isDestroyed()) vaultWin.webContents.send('vault-locked');
  if (wasUnlocked && !app.isQuitting) vaultChanged();
}

function vaultStatus() {
  const v = getVault();
  return { exists: v.exists(), unlocked: v.isUnlocked() };
}

function openVault() {
  if (vaultWin && !vaultWin.isDestroyed()) {
    vaultWin.show();
    vaultWin.focus();
    return;
  }
  vaultWin = new BrowserWindow({
    width: 560,
    height: 720,
    minWidth: 420,
    minHeight: 520,
    title: 'Vault',
    icon: ICON,
    autoHideMenuBar: true,
    backgroundColor: '#0f1424',
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      contextIsolation: true,
      nodeIntegration: false,
      spellcheck: false,
    },
  });
  vaultWin.loadFile(path.join(__dirname, 'renderer', 'vault.html'));
  vaultWin.on('closed', () => {
    vaultWin = null; // stays unlocked; lock with the Lock button (or per the auto-lock setting)
  });
  broadcast('pet-event', { state: 'vault' });
}

// Wraps a vault action: refreshes the auto-lock timer and turns errors into { error }.
const vaultCall = (fn) => async (_e, ...args) => {
  try {
    const result = await fn(...args);
    touchVault();
    return { ok: true, result };
  } catch (err) {
    return { ok: false, error: err.message };
  }
};

ipcMain.handle('vault:status', () => vaultStatus());
ipcMain.on('vault:open-unlock', () => openVault());
ipcMain.handle('vault:create', vaultCall((pw) => { getVault().create(pw); vaultChanged(); return vaultStatus(); }));
ipcMain.handle('vault:unlock', vaultCall((pw) => { getVault().unlock(pw); vaultChanged(); return vaultStatus(); }));
ipcMain.handle('vault:lock', () => { lockVault(); return vaultStatus(); });
ipcMain.handle('vault:list', vaultCall(() => getVault().list()));
ipcMain.handle('vault:get', vaultCall((id) => getVault().get(id)));
// After edits, re-check the open site so a newly saved login shows up right away.
ipcMain.handle('vault:save', vaultCall((entry) => { const id = getVault().upsert(entry || {}); lastSiteHost = '\0'; return id; }));
ipcMain.handle('vault:delete', vaultCall((id) => { getVault().remove(id); lastSiteHost = '\0'; }));
ipcMain.handle('vault:change-master', vaultCall((oldPw, newPw) => getVault().changeMaster(oldPw, newPw)));
ipcMain.handle('vault:generate', (_e, len) => generatePassword(Math.min(64, Math.max(8, Number(len) || 18))));
// Copies a field to the clipboard and wipes it after 20s (if it's still there).
ipcMain.handle('vault:copy', vaultCall((id, field) => {
  const e = getVault().get(id);
  const value = String(e[field === 'username' ? 'username' : 'password'] || '');
  clipboard.writeText(value);
  lastClip = value; // the code helper must not review it
  clearTimeout(clipClearTimer);
  clipClearTimer = setTimeout(() => {
    if (clipboard.readText() === value) clipboard.writeText('');
  }, 20000);
  return true;
}));

// Relaunch with the same exe + args (installed app and source checkout alike).
// Release the single-instance lock first so the new process doesn't think we're still running.
function restartPet() {
  app.isQuitting = true;
  stopMonitor();
  saveSettings(true);
  app.releaseSingleInstanceLock();
  app.relaunch();
  app.exit(0);
}

// Windows menus draw colour emoji as broken boxes and treat '&' as a shortcut marker.
const MENU_EMOJI = /[\u{1F000}-\u{1FAFF}\u{2600}-\u{27BF}\u{2B00}-\u{2BFF}\u{FE0F}\u{200D}]/gu;
function cleanMenu(items) {
  return items.map((it) => ({
    ...it,
    ...(it.label ? { label: it.label.replace(MENU_EMOJI, '').replace(/&/g, '&&').replace(/\s+/g, ' ').trim() } : {}),
    ...(Array.isArray(it.submenu) ? { submenu: cleanMenu(it.submenu) } : {}),
  }));
}

// ---------- app lifecycle ----------
function openUi(which) {
  if (which === 'vault') openVault();
  else if (which === 'chat') openChat();
  else openSettings(which === 'settings' ? 'pet' : which); // 'wardrobe' | 'team'
}

app.on('second-instance', async (_e, argv) => {
  const ui = uiArg(argv);
  if (ui) openUi(ui); // the native pet asked for one of our windows
  else if (!(await joinFromLink(argv))) broadcast('pet-event', { state: 'hello' });
});

app.whenReady().then(() => {
  if (process.platform === 'win32') app.setAppUserModelId('Giggles Pet');
  nativeTheme.themeSource = 'dark'; // dark right-click menus (and dark Settings)
  // Locking Windows (Win+L) or sleeping locks the vault too.
  const { powerMonitor } = require('electron');
  const lockOnWindowsLock = () => vault && settings.vaultAutoLock !== 'manual' && lockVault();
  powerMonitor.on('lock-screen', lockOnWindowsLock);
  powerMonitor.on('suspend', lockOnWindowsLock);
  loadSettings();
  loadedSettings = JSON.parse(JSON.stringify(settings));
  if (settings.shieldBase == null) { settings.shieldBase = settings.stats.total; saveSettings(); }
  if (app.isPackaged && !UI_ONLY) app.setAsDefaultProtocolClient(PROTOCOL); // invite links open the pet
  pruneChatFiles(); // attachments older than 12 hours
  if (UI_ONLY) return openUi(UI_ONLY); // just the window; closing it quits (window-all-closed)
  // Installed app: start with Windows by default (first run), and keep the startup entry
  // pointing at the current exe so the pet comes back after reboots and updates.
  if (app.isPackaged) {
    if (!settings.loginItemInit) {
      settings.startWithWindows = true;
      settings.loginItemInit = true;
      saveSettings();
    }
    applyLoginItem();
  }

  // Installed app: stay connected to Claude Code unless the user disconnected on purpose
  // (also repairs the hooks if an update or another tool removed them).
  if (app.isPackaged && settings.hooksWanted && !hooks.status(HOOK_COMMAND).installed) {
    try {
      hooks.install(HOOK_COMMAND);
    } catch (err) {
      console.error('[pet] hook install failed:', err.message);
    }
  }
  createPetWindow();
  setTimeout(() => joinFromLink(process.argv), 2500); // started by clicking an invite link
  if (!app.isPackaged) global.__dev = { launch, move: (x, y) => safeSetPosition(win, x, y), bounds: () => win.getBounds(), petSize: () => petSize(settings.scale), displays: () => screen.getAllDisplays().map((d) => ({ b: d.bounds, f: d.scaleFactor })) }; // dev-only test hook
  win.once('ready-to-show', ensureOnScreen);
  setTimeout(ensureOnScreen, 1500);
  // Resolution, scaling or monitor changes: bring the pet back into view.
  screen.on('display-metrics-changed', scheduleEnsureOnScreen);
  screen.on('display-added', scheduleEnsureOnScreen);
  screen.on('display-removed', scheduleEnsureOnScreen);
  setInterval(ensureOnScreen, 30 * 1000);
  startServer();
  startMonitor();
  if (!settings.ownerName) setTimeout(() => openSettings('pet'), 1500);
  // Keep our leaderboard entry fresh and notice when teammates pass us.
  publishTeam();
  setInterval(() => {
    publishTeam();
    checkRank();
  }, 2 * 60 * 1000);
  setTimeout(checkFestival, 6000);
  setTimeout(checkAchievements, 9000); // badges for work done before this version
  setTimeout(refreshWeather, 4000);
  setInterval(refreshWeather, 30 * 60 * 1000);
  setInterval(checkFestival, 60 * 60 * 1000);
  setTimeout(checkForUpdates, 20 * 1000);
  setInterval(checkForUpdates, 3 * 60 * 60 * 1000);
});

app.on('before-quit', () => {
  app.isQuitting = true;
  if (vault) lockVault();
  // Quitting with an update waiting: install it quietly (no relaunch).
  if (pendingUpdate && settings.autoUpdate && !installing && !updateKeepsFailing(pendingUpdate.version)) {
    installing = true;
    recordUpdateAttempt(pendingUpdate.version);
    try { updater.runInstaller(pendingUpdate.file, false); } catch { /* try again next time */ }
  }
  stopMonitor();
  saveSettings(true);
});

app.on('window-all-closed', () => app.quit());
