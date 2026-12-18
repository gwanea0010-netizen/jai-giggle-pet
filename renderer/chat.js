(() => {
  const $ = (id) => document.getElementById(id);
  const C = window.pet.chat;
  const esc = (s) => String(s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  let state = { members: [] };
  let current = location.hash.slice(1) || '';

  function dress(svg, m) {
    svg.dataset.species = m.species || 'cat';
    const eq = m.equipped || {};
    for (const slot of ['head', 'face', 'neck', 'body', 'prop']) svg.dataset[slot] = eq[slot] || '';
  }

  async function loadPeople() {
    state = await C.state();
    const list = $('people');
    list.innerHTML = '';
    $('people-empty').hidden = state.members.length > 0;
    if (!state.team) $('people-empty').textContent = 'Join a team first: right-click the pet → Team leaderboard.';
    if (!current && state.members[0]) current = state.members[0].id;
    state.members.forEach((m, i) => {
      const li = document.createElement('li');
      li.dataset.id = m.id;
      if (m.id === current) li.className = 'active';
      li.innerHTML = `<span class="avatar">${PetSVG('c' + i)}<span class="dot${m.online ? ' on' : ''}"></span></span>
        <span class="pname"><b>${esc(m.ownerName)}</b><small>${esc(m.petName)} · ${m.online ? 'online' : 'offline'}</small></span>
        ${m.unread ? `<span class="unread">${m.unread}</span>` : '<span></span>'}`;
      dress(li.querySelector('.pet'), m);
      li.addEventListener('click', () => select(m.id));
      list.appendChild(li);
    });
    renderHead();
  }

  function renderHead() {
    const m = state.members.find((x) => x.id === current);
    $('thread-head').innerHTML = m
      ? `💬 ${esc(m.ownerName)} <small>${m.online ? '🟢 online' : '⚪ offline · they get it when their pet starts'}</small>`
      : '<span class="muted">Pick a teammate</span>';
    for (const el of [$('text'), $('send'), $('attach'), ...document.querySelectorAll('[data-q]')]) el.disabled = !m;
  }

  const fmtTime = (t) => new Date(t).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  const fmtDay = (t) => new Date(t).toLocaleDateString([], { weekday: 'short', day: 'numeric', month: 'short' });

  async function loadThread() {
    const box = $('messages');
    if (!current) { box.innerHTML = ''; return; }
    const msgs = await C.thread(current);
    if (!msgs.length) {
      box.innerHTML = '<div class="empty-thread">No messages yet.<br>Say hi! 👋</div>';
      return;
    }
    let lastDay = '';
    box.innerHTML = msgs.map((m) => {
      const day = fmtDay(m.at);
      const sep = day !== lastDay ? `<div class="day">${day}</div>` : '';
      lastDay = day;
      return `${sep}<div class="msg ${m.dir}">${m.file ? fileHtml(m) : ''}${esc(m.text)}<time>${fmtTime(m.at)}</time></div>`;
    }).join('');
    box.scrollTop = box.scrollHeight;
    // photos load in the background (fetched and decrypted on first view)
    box.querySelectorAll('img[data-file]').forEach(async (img) => {
      const r = await C.file(img.dataset.file, 'url');
      if (r.ok) { img.src = r.url; img.onload = () => (box.scrollTop = box.scrollHeight); } else img.replaceWith(Object.assign(document.createElement('span'), { className: 'file-gone', textContent: `🕒 ${r.error}` }));
    });
  }

  const FILE_TTL = 12 * 60 * 60 * 1000;
  const fmtSize = (n) => (n > 1048576 ? `${(n / 1048576).toFixed(1)} MB` : `${Math.max(1, Math.round(n / 1024))} KB`);
  function fileHtml(m) {
    const f = m.file;
    if (Date.now() - m.at > FILE_TTL) return `<div class="file-gone">🕒 ${esc(f.name)} expired</div>`;
    const icon = /pdf/.test(f.type) ? '📕' : /image/.test(f.type) ? '🖼️' : /sheet|excel|csv/.test(f.type) ? '📊' : /word|document|text/.test(f.type) ? '📄' : '📎';
    const photo = /^image\//.test(f.type) ? `<img class="file-img" data-file="${esc(f.id)}" alt="${esc(f.name)}" title="Click to open" data-open="${esc(f.id)}" />` : '';
    return `${photo}<div class="file-chip">${icon} <b>${esc(f.name)}</b> <small>${fmtSize(f.size)}</small>
      <button type="button" data-open="${esc(f.id)}">Open</button><button type="button" data-save="${esc(f.id)}">Save</button></div>`;
  }
  $('messages').addEventListener('click', async (e) => {
    const b = e.target.closest('[data-open],[data-save]');
    if (!b) return;
    const r = await C.file(b.dataset.open || b.dataset.save, b.dataset.open ? 'open' : 'save');
    if (!r.ok) $('error').textContent = `❌ ${r.error}`;
  });

  async function sendFile(file) {
    if (!current || !file) return;
    $('error').textContent = '';
    if (file.size > 10 * 1024 * 1024) return ($('error').textContent = '❌ Files can be up to 10 MB');
    $('send').disabled = true;
    $('attach').disabled = true;
    $('error').textContent = `⏳ Sending ${file.name}…`;
    const data = new Uint8Array(await file.arrayBuffer());
    const r = await C.sendFile(current, { name: file.name, type: file.type, data, caption: $('text').value });
    $('send').disabled = false;
    $('attach').disabled = false;
    if (!r.ok) return ($('error').textContent = `❌ ${r.error}`);
    $('error').textContent = '';
    $('text').value = '';
    loadThread();
  }
  $('attach').addEventListener('click', () => $('file').click());
  $('file').addEventListener('change', () => { sendFile($('file').files[0]); $('file').value = ''; });
  // a screenshot (Win+Shift+S, PrtScn) pasted straight into the chat
  $('text').addEventListener('paste', (e) => {
    const item = [...(e.clipboardData?.items || [])].find((i) => i.kind === 'file');
    if (!item) return;
    e.preventDefault();
    const f = item.getAsFile();
    const name = f.name && f.name !== 'image.png' ? f.name : `screenshot-${new Date().toISOString().slice(0, 19).replace(/[:T]/g, '-')}.png`;
    sendFile(new File([f], name, { type: f.type || 'image/png' }));
  });
  document.addEventListener('dragover', (e) => e.preventDefault());
  document.addEventListener('drop', (e) => {
    e.preventDefault();
    if (e.dataTransfer.files[0]) sendFile(e.dataTransfer.files[0]);
  });

  async function select(id) {
    current = id;
    document.querySelectorAll('#people li').forEach((li) => li.classList.toggle('active', li.dataset.id === id));
    renderHead();
    await loadThread();
    loadPeople(); // refresh unread badges
    $('text').focus();
  }

  async function send(text) {
    if (!current || !String(text).trim()) return;
    $('send').disabled = true;
    $('error').textContent = '';
    const r = await C.send(current, text);
    $('send').disabled = false;
    if (!r.ok) return ($('error').textContent = `❌ ${r.error}`);
    $('text').value = '';
    loadThread();
  }

  $('composer').addEventListener('submit', (e) => { e.preventDefault(); send($('text').value); });
  $('text').addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); send($('text').value); }
  });
  document.querySelectorAll('[data-q]').forEach((b) => b.addEventListener('click', () => send(b.dataset.q)));

  C.onUpdate((withId) => {
    if (withId === current || withId === '') loadThread(); // '' = old messages were cleaned up
    loadPeople();
  });
  C.onSelect((id) => select(id));
  setInterval(loadPeople, 30000);

  loadPeople().then(loadThread);
})();
