'use strict';
// Bilderrahmen web app: plain JavaScript, no build step. Served by the rahmen binary.

const $ = (s, el = document) => el.querySelector(s);
const $$ = (s, el = document) => [...el.querySelectorAll(s)];
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const view = $('#view');

async function api(path, opts = {}) {
  const o = { ...opts, headers: { ...(opts.headers || {}) } };
  if (o.json !== undefined) { o.body = JSON.stringify(o.json); o.headers['content-type'] = 'application/json'; delete o.json; }
  const r = await fetch(path, o);
  const ct = r.headers.get('content-type') || '';
  const data = ct.includes('json') ? await r.json() : null;
  if (r.status === 401 && !path.startsWith('/api/auth')) { needLogin(); throw new Error('Bitte anmelden.'); }
  if (!r.ok) throw new Error((data && data.error) || `Fehler ${r.status}`);
  return data;
}

let toastTimer;
function toast(msg, ms = 3200) {
  const t = $('#toast');
  t.textContent = msg; t.hidden = false;
  clearTimeout(toastTimer); toastTimer = setTimeout(() => { t.hidden = true; }, ms);
}
function fail(e) { toast(e.message || String(e), 5000); }

function sheet(html, onOpen) {
  const s = $('#sheet'), card = $('.sheet-card', s);
  card.innerHTML = html; s.hidden = false;
  s.onclick = (e) => { if (e.target === s) closeSheet(); };
  onOpen && onOpen(card);
  return card;
}
function closeSheet() { $('#sheet').hidden = true; $('.sheet-card').innerHTML = ''; }

const fmtTime = (ts) => new Date(ts * 1000).toLocaleTimeString('de-DE', { hour: '2-digit', minute: '2-digit' });
const fmtDay = (ts) => {
  const d = new Date(ts * 1000), today = new Date();
  const diff = Math.round((new Date(d.toDateString()) - new Date(today.toDateString())) / 86400000);
  if (diff === 0) return 'heute';
  if (diff === 1) return 'morgen';
  if (diff === -1) return 'gestern';
  return d.toLocaleDateString('de-DE', { weekday: 'short', day: 'numeric', month: 'numeric' });
};
const when = (ts) => `${fmtDay(ts)} ${fmtTime(ts)}`;
const localDate = (d) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
function ago(ts) {
  const s = Date.now() / 1000 - ts;
  if (s < 90) return 'gerade eben';
  if (s < 3600) return `vor ${Math.round(s / 60)} Min.`;
  if (s < 86400) return `vor ${Math.round(s / 3600)} Std.`;
  return `vor ${Math.round(s / 86400)} Tagen`;
}

function batteryIcon(pct) {
  const w = Math.max(1, Math.round(12 * (pct ?? 0) / 100));
  const fill = pct == null ? '#bbb' : pct < 20 ? '#B21318' : '#1E6B2E';
  return `<svg width="20" height="12" viewBox="0 0 20 12" aria-hidden="true"><rect x=".5" y=".5" width="16" height="11" rx="2" fill="none" stroke="#1B1D1F"/><rect x="2.5" y="2.5" width="${w}" height="7" fill="${fill}"/><rect x="17.5" y="4" width="2" height="4" rx="1" fill="#1B1D1F"/></svg>`;
}

// -- upload (button, and the hidden input shared by all screens) ------------------
const uploadInput = $('#upload');
function pickFiles() { uploadInput.value = ''; uploadInput.click(); }
uploadInput.addEventListener('change', () => uploadFiles([...uploadInput.files]));

// drag and drop: any number of pictures anywhere on the page (from a computer)
{
  let depth = 0;
  const isFiles = (e) => [...(e.dataTransfer?.types || [])].includes('Files');
  const show = (on) => document.body.classList.toggle('dropping', on);
  document.addEventListener('dragenter', (e) => { if (!isFiles(e)) return; e.preventDefault(); depth++; show(true); });
  document.addEventListener('dragover', (e) => { if (isFiles(e)) e.preventDefault(); });
  document.addEventListener('dragleave', (e) => { if (!isFiles(e)) return; depth = Math.max(0, depth - 1); if (!depth) show(false); });
  document.addEventListener('drop', (e) => {
    if (!isFiles(e)) return;
    e.preventDefault(); depth = 0; show(false);
    const files = [...e.dataTransfer.files].filter((f) => f.type.startsWith('image/') || /\.(jpe?g|png|heic|heif|webp|gif|tiff?)$/i.test(f.name));
    if (files.length) uploadFiles(files); else toast('Keine Bilder dabei.');
  });
}

async function uploadFiles(files) {
  if (!files.length) return;
  // the first upload on this device asks once who is adding (shown with the pictures)
  if (localStorage.getItem('rahmen.who') === null) {
    const who = prompt('Wer bist du? Steht bei deinen Bildern (leer lassen geht auch).', '');
    localStorage.setItem('rahmen.who', (who || '').trim());
  }
  const by = localStorage.getItem('rahmen.who') || '';
  let added = [], existing = 0, errors = [];
  toast(`Lade ${files.length} ${files.length === 1 ? 'Bild' : 'Bilder'} hoch …`, 60000);
  // a few at a time: phones send big photos and the Pi is small
  for (let i = 0; i < files.length; i += 4) {
    const fd = new FormData();
    if (by) fd.append('by', by);
    files.slice(i, i + 4).forEach((f) => fd.append('photos', f, f.name));
    try {
      const r = await api('/api/photos', { method: 'POST', body: fd });
      added = added.concat(r.added); existing += (r.existing || []).length; errors = errors.concat(r.errors);
    } catch (e) { errors.push(e.message); }
    toast(`${Math.min(i + 4, files.length)} von ${files.length} hochgeladen …`, 60000);
  }
  toast(uploadSummary(added.length, existing, errors.length) + (errors.length ? `: ${errors[0]}` : ''), 5000);
  // new pictures go straight to their cutout suggestions
  if (added.length) location.hash = '#/ausschnitte?ids=' + added.join(',');
  else route();
}

/** "3 Bilder hinzugefügt, 1 schon vorhanden, 2 nicht" */
function uploadSummary(added, existing, failed) {
  const parts = [`${added} ${added === 1 ? 'Bild' : 'Bilder'} hinzugefügt`];
  if (existing) parts.push(`${existing} schon vorhanden`);
  if (failed) parts.push(`${failed} nicht`);
  return parts.join(', ');
}

// -- router -----------------------------------------------------------------------
const routes = {};
let current = '';
async function route() {
  const hash = location.hash.replace(/^#\/?/, '') || 'jetzt';
  const [pathPart, query] = hash.split('?');
  const [name, arg] = pathPart.split('/');
  const params = new URLSearchParams(query || '');
  document.body.classList.toggle('locked', name === 'anmelden');
  const tab = { bild: 'bilder', ausschnitte: 'bilder', zugang: 'einstellungen', zeitplan: 'einstellungen', rahmen: 'einstellungen', farben: 'einstellungen', app: 'einstellungen', version: 'einstellungen', protokoll: 'einstellungen' }[name] || name;
  $$('.tabs a').forEach((a) => a.classList.toggle('on', a.dataset.tab === tab));
  const fn = routes[name] || routes.jetzt;
  const key = hash;
  if (key !== current) window.scrollTo(0, 0);
  current = key;
  try { await fn(arg, params); } catch (e) { view.innerHTML = `<div class="warn">${esc(e.message)}</div>`; }
}
window.addEventListener('hashchange', route);
document.addEventListener('visibilitychange', () => { if (!document.hidden && /jetzt|programm|^$/.test(location.hash.replace('#/', ''))) route(); });

// -- Jetzt ------------------------------------------------------------------------
routes.jetzt = async () => {
  const s = await api('/api/state');
  const portrait = s.portrait;
  const panel = s.panel;
  const today = new Date().toLocaleDateString('de-DE', { weekday: 'long', day: 'numeric', month: 'long' });
  const batt = panel && panel.battery != null
    ? `<span class="pill">${batteryIcon(panel.battery)} ${Math.round(panel.battery)} %</span>` : '';

  const cur = s.current;
  const curImg = s.test_pattern ? '<img src="/test-pattern" alt="Testbild">'
    : cur && cur.preview ? `<img src="${cur.preview}" alt="Aktuelles Bild auf dem Rahmen">`
    : cur && cur.photo ? `<img src="${cur.photo.thumb}" alt="">`
    : `<div class="empty">${s.photos.pool ? 'Wird vorbereitet …' : 'Noch keine Bilder. Füge welche hinzu.'}</div>`;
  const shownSince = cur ? (cur.served ? `seit ${cur.time} · ${esc(cur.day)}` : `ab ${cur.time} · ${esc(cur.day)}`) : '';

  let pending = '';
  for (const d of s.pending) {
    pending += `<div class="warn stack"><div><b>Ein Rahmen meldet sich</b><br><span class="small">${esc(d.device_id)} · ${esc(d.mac || '')} · ${ago(d.last_seen)}</span></div>
      <div class="row"><button class="primary" data-approve="${esc(d.device_id)}">Verbinden</button></div></div>`;
  }
  let setup = '';
  if (!panel && !s.pending.length) {
    setup = `<a class="card tight" href="#/rahmen" style="text-decoration:none;color:inherit">
      <div class="spread"><div><b>Noch kein Rahmen verbunden</b><div class="small muted">So richtest du ihn ein</div></div><span aria-hidden="true">›</span></div></a>`;
  }

  const next = s.next;
  let nextCard = '';
  if (next) {
    const img = next.photo ? `<img class="thumb ${portrait ? 'tall' : ''}" src="${next.preview || next.photo.thumb}" alt="">` : '<div class="thumb"></div>';
    const what = next.occasion ? `🎉 ${esc(next.occasion.name)}` : next.pinned ? 'von Hand gewählt' : 'aus dem Mix';
    nextCard = `<section class="card tight"><div class="row">${img}
      <div class="grow stack" style="gap:8px">
        <div class="small muted">Als Nächstes · ${esc(next.day)} ${next.time}</div>
        <div><b>${next.photo ? esc(next.photo.filename) : 'kein Bild'}</b> <span class="muted small">· ${what}</span></div>
        <div class="row wrap">
          <button data-reroll="${next.key}">Anderes Bild</button>
          <a class="btn dark" href="#/programm">Wählen …</a>
        </div>
      </div></div></section>`;
  }

  let panelLine = '';
  if (panel) {
    const d = panel.device;
    if (panel.missed_wake) panelLine = `<div class="warn">Der Rahmen hat sich zur geplanten Weckzeit ${when(d.next_wake)} nicht gemeldet. Zeigt er eine Fehlermeldung, prüfe das WLAN von Rahmen und Server und drücke kurz die Taste am Rahmen.</div>`;
    panelLine += `<p class="hint">Der Rahmen schläft zwischen den Wechseln. Zuletzt gemeldet ${d.last_seen ? ago(d.last_seen) : 'noch nie'}${d.next_wake ? `, wacht ${when(d.next_wake)} wieder auf` : ''}. Änderungen erscheinen dann. Sofort geht es nur mit der Taste am Rahmen.</p>`;
  }

  view.innerHTML = `
    <div class="spread"><div><div class="small muted">${esc(today)}</div><h1>Bilderrahmen</h1></div>${batt}</div>
    ${pending}
    ${s.paused ? '<div class="warn">Der Wechsel ist pausiert. Das Bild bleibt, bis du ihn unter <a href="#/einstellungen">Einstellungen</a> wieder einschaltest.</div>' : ''}
    ${s.test_pattern ? '<div class="warn">Der Rahmen bekommt gerade das Testbild. Ausschalten unter <a href="#/rahmen">Einstellungen › Rahmen</a>.</div>' : ''}
    <section class="card" style="align-items:center">
      <div class="spread" style="align-self:stretch"><b class="small">Jetzt auf dem Rahmen</b><span class="small muted">${shownSince}</span></div>
      <div class="frame ${portrait ? 'portrait' : 'landscape'}">${curImg}</div>
      <p class="small muted" style="text-align:center">So etwa sieht er aus: gerechnet mit den echten Tintenfarben.</p>
    </section>
    ${nextCard}
    ${s.trip ? `<a class="card tight" href="#/infos/urlaube" style="text-decoration:none;color:inherit">
      <div class="spread"><b>${esc(s.trip.title)}</b><b style="color:var(--accent)">${esc(s.trip.when)}</b></div>
      ${s.trip.weather ? `<div class="small muted">${esc(s.trip.weather[1])}</div>` : ''}
      ${(s.trip.ski || []).map(([n, l]) => `<div class="small"><b>${esc(n)}</b> <span class="muted">${esc(l)}</span></div>`).join('')}</a>` : ''}
    ${setup}
    <div class="row">
      <button class="primary big" id="add">＋ Bilder hinzufügen</button>
      <a class="btn big" href="#/programm">Programm ansehen</a>
    </div>
    ${panelLine}`;
  $('#add').onclick = pickFiles;
  $$('[data-reroll]').forEach((b) => b.onclick = async () => {
    b.disabled = true;
    try { await api(`/api/slots/${b.dataset.reroll}/reroll`, { method: 'POST' }); route(); } catch (e) { fail(e); b.disabled = false; }
  });
  $$('[data-approve]').forEach((b) => b.onclick = async () => {
    try { await api(`/api/panels/${b.dataset.approve}/approve`, { method: 'POST' }); toast('Verbunden. Beim nächsten Melden holt er sein Bild.'); route(); } catch (e) { fail(e); }
  });
};

// -- Programm ---------------------------------------------------------------------
routes.programm = async () => {
  const [p, occ] = await Promise.all([api('/api/programme?days=7'), api('/api/occasions')]);
  const kinds = { weekend: 'Wochenende', holiday: 'Feiertag', vacation: 'Urlaub' };
  let html = `<div class="spread"><h1>Programm</h1></div>
    <p class="small muted">Die nächsten 7 Tage. <b>↻</b> wählt ein anderes Bild, <b>📌</b> hält eins fest. Antippen, um selbst zu wählen.</p>`;
  if (p.paused) html += '<div class="warn">Pausiert: Der Rahmen behält sein Bild.</div>';
  if (!p.days.length) html += '<div class="hint">Keine Termine. Lege unter <a href="#/zeitplan">Einstellungen › Zeitplan</a> Uhrzeiten an.</div>';
  for (const d of p.days) {
    const badge = d.kind !== 'weekday' ? `<span class="badge ${d.kind === 'weekend' ? '' : 'blue'}">${esc(d.label || kinds[d.kind])}</span>` : '';
    html += `<section class="day"><div class="row"><h2>${esc(d.day)}</h2>${badge}</div>`;
    for (const s of d.slots) {
      const ph = s.photo;
      const sub = s.occasion ? `🎉 ${esc(s.occasion.name)}` : s.pinned ? 'festgehalten' : 'Mix';
      html += `<div class="slot ${s.pinned ? 'pinned' : ''} ${s.served ? 'served' : ''}" data-slot="${s.key}">
        <span class="time">${s.time}</span>
        ${ph ? `<img class="thumb" src="${ph.thumb}" alt="">` : '<div class="thumb"></div>'}
        <div class="grow"><div class="small" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${ph ? esc(ph.filename) : 'kein Bild'}</div><div class="small muted">${sub}</div></div>
        ${s.served ? '<span class="small muted">am Rahmen</span>' : `<div class="actions">
          <button class="icon" data-act="reroll" aria-label="Anderes Bild">↻</button>
          <button class="icon ${s.pinned ? 'on' : ''}" data-act="${s.pinned ? 'unpin' : 'pin'}" aria-label="${s.pinned ? 'Loslassen' : 'Festhalten'}">📌</button></div>`}
      </div>`;
    }
    html += '</section>';
  }
  html += `<section class="stack"><div class="spread"><h2>Anlässe</h2></div>`;
  if (!occ.occasions.length) html += '<p class="small muted">Geburtstage und Jahrestage: An dem Tag kommt morgens das gewählte Bild.</p>';
  for (const o of occ.occasions) {
    html += `<div class="slot" data-occ="${o.id}">
      ${o.photo ? `<img class="thumb" src="${o.photo.thumb}" alt="">` : '<div class="thumb"></div>'}
      <div class="grow"><b>${esc(o.name)}</b><div class="small muted">${o.day}.${o.month}.${o.year ? o.year : ' · jedes Jahr'}${o.enabled ? '' : ' · aus'}</div></div>
      <span aria-hidden="true" class="muted">›</span></div>`;
  }
  html += '</section><button class="primary fab" id="newocc">＋ Anlass</button>';
  view.innerHTML = html;

  $$('[data-slot]').forEach((row) => {
    const key = row.dataset.slot;
    row.onclick = async (e) => {
      const btn = e.target.closest('[data-act]');
      if (btn) {
        e.stopPropagation(); btn.disabled = true;
        try { await api(`/api/slots/${key}/${btn.dataset.act}`, { method: 'POST' }); route(); } catch (err) { fail(err); btn.disabled = false; }
        return;
      }
      if (row.classList.contains('served')) return;
      const photo = await pickPhoto('Bild für ' + key.replace('T', ' um ').slice(5));
      if (photo == null) return;
      try { await api(`/api/slots/${key}/pin`, { method: 'POST', json: { photo_id: photo } }); toast('Festgehalten'); route(); } catch (err) { fail(err); }
    };
  });
  $$('[data-occ]').forEach((row) => row.onclick = () => occasionSheet(occ.occasions.find((o) => o.id == row.dataset.occ)));
  $('#newocc').onclick = () => occasionSheet(null);
};

/** A sheet with the photo grid; resolves to the picked photo id, or null. */
function pickPhoto(title) {
  return new Promise(async (resolve) => {
    const { photos } = await api('/api/photos?view=all');
    let done = false;
    const card = sheet(`<div class="spread"><h2>${esc(title)}</h2><button id="cl">Abbrechen</button></div>
      ${photos.length ? '' : '<p class="muted">Noch keine Bilder.</p>'}
      <div class="grid">${photos.map((p) => `<button class="cell ${p.enabled ? '' : 'off'}" data-id="${p.id}"><img loading="lazy" src="${p.thumb}" alt="${esc(p.filename)}"></button>`).join('')}</div>`);
    const finish = (v) => { if (done) return; done = true; closeSheet(); resolve(v); };
    $('#cl', card).onclick = () => finish(null);
    $$('[data-id]', card).forEach((b) => b.onclick = () => finish(Number(b.dataset.id)));
    $('#sheet').onclick = (e) => { if (e.target.id === 'sheet') finish(null); };
  });
}

function occasionSheet(o, isNew = !o) {
  const now = new Date();
  o = o || { name: '', month: now.getMonth() + 1, day: now.getDate(), year: null, photo_id: null, photo: null, text: '', enabled: true };
  const y = o.year || now.getFullYear();
  const dateVal = `${y}-${String(o.month).padStart(2, '0')}-${String(o.day).padStart(2, '0')}`;
  const card = sheet(`
    <div class="spread"><h2>${isNew ? 'Neuer Anlass' : 'Anlass'}</h2><button id="cl">Schließen</button></div>
    <label class="field">Name<input type="text" id="o-name" value="${esc(o.name)}" placeholder="z. B. Geburtstag Mia"></label>
    <label class="field">Datum<input type="date" id="o-date" value="${dateVal}"></label>
    <label class="switch"><span>Jedes Jahr</span><input type="checkbox" id="o-yearly" ${o.year ? '' : 'checked'}></label>
    <div class="row">${o.photo ? `<img class="thumb" src="${o.photo.thumb}" alt="">` : '<div class="thumb"></div>'}<button id="o-pick">${o.photo_id ? 'Anderes Bild' : 'Bild wählen'}</button></div>
    <label class="field">Textzeile (optional)<input type="text" id="o-text" maxlength="80" value="${esc(o.text)}" placeholder="Alles Gute, Mia!"></label>
    <p class="small muted">An dem Tag zeigt der Rahmen beim ersten Wechsel dieses Bild. Die Textzeile wird schon gespeichert; aufs Bild kommt sie mit den Info-Kacheln im nächsten Schritt.</p>
    <label class="switch"><span>Aktiv</span><input type="checkbox" id="o-on" ${o.enabled ? 'checked' : ''}></label>
    <div class="row">${isNew ? '' : '<button class="danger" id="o-del">Löschen</button>'}<button class="primary grow" id="o-save">Speichern</button></div>`);
  const read = () => {
    const [yy, mm, dd] = $('#o-date', card).value.split('-').map(Number);
    return { ...o, name: $('#o-name', card).value.trim(), month: mm, day: dd, year: $('#o-yearly', card).checked ? null : yy,
      text: $('#o-text', card).value, enabled: $('#o-on', card).checked };
  };
  $('#cl', card).onclick = closeSheet;
  $('#o-pick', card).onclick = async () => {
    const cur = read();
    const id = await pickPhoto('Bild für den Anlass');
    if (id != null) { cur.photo_id = id; cur.photo = { thumb: `/photos/${id}/thumb` }; }
    occasionSheet(cur, isNew);
  };
  $('#o-save', card).onclick = async () => {
    if (!/^\d{4}-\d{2}-\d{2}$/.test($('#o-date', card).value)) { toast('Bitte ein Datum angeben.'); return; }
    const b = read();
    const body = { name: b.name, month: b.month, day: b.day, year: b.year, photo_id: b.photo_id, text: b.text, enabled: b.enabled };
    try {
      await api(isNew ? '/api/occasions' : `/api/occasions/${o.id}`, { method: isNew ? 'POST' : 'PUT', json: body });
      closeSheet(); toast('Gespeichert'); route();
    } catch (e) { fail(e); }
  };
  const del = $('#o-del', card);
  if (del) del.onclick = async () => {
    if (!confirm('Anlass löschen?')) return;
    try { await api(`/api/occasions/${o.id}`, { method: 'DELETE' }); closeSheet(); route(); } catch (e) { fail(e); }
  };
}

// -- Bilder -----------------------------------------------------------------------
routes.bilder = async (_arg, params) => {
  const v = params.get('view') || 'all';
  if (params.get('added')) {
    const n = Number(params.get('added')), x = Number(params.get('existing') || 0), e = Number(params.get('errors') || 0);
    toast(uploadSummary(n, x, e));
    history.replaceState(null, '', '#/bilder');
  }
  const { photos } = await api('/api/photos?view=' + v);
  const waiting = v === 'all' ? (await api('/api/photos?view=unreviewed')).photos.length : 0;
  const chips = [['all', 'Alle'], ['favorites', 'Favoriten'], ['off', 'Pausiert'], ['trash', 'Papierkorb']]
    .map(([k, l]) => `<a class="btn chip ${k === v ? 'on' : ''}" href="#/bilder?view=${k}">${l}</a>`).join('');
  const empty = {
    all: 'Noch keine Bilder. Lade welche hoch, oder teile sie aus Google Fotos an den Rahmen.',
    favorites: 'Keine Favoriten. Favoriten kommen dreimal so oft dran.',
    off: 'Nichts pausiert.', trash: 'Der Papierkorb ist leer. Gelöschtes bleibt hier 30 Tage.',
  }[v];
  view.innerHTML = `
    <div class="spread"><h1>Bilder</h1><button class="primary" id="add">＋ Hinzufügen</button></div>
    <p class="small muted drop-hint">Oder Bilder einfach auf diese Seite ziehen, gern viele auf einmal.</p>
    <div class="chips">${chips}</div>
    ${waiting ? `<a class="hint spread" href="#/ausschnitte"><span>${waiting} ${waiting === 1 ? 'Bild wartet' : 'Bilder warten'} auf Ausschnitte</span><b>Auswählen ›</b></a>` : ''}
    ${photos.length ? `<p class="small muted">${photos.length} ${photos.length === 1 ? 'Bild' : 'Bilder'}</p>` : `<p class="hint">${empty}</p>`}
    <div class="grid">${photos.map((p) => `<a href="#/bild/${p.id}" class="${p.enabled ? '' : 'off'} ${p.favorite ? 'fav' : ''}"><img loading="lazy" src="${p.thumb}" alt="${esc(p.filename)}"></a>`).join('')}</div>`;
  $('#add').onclick = pickFiles;
};

// -- Bild (Ausschnitt-Editor) -------------------------------------------------------
routes.bild = async (id, params) => {
  const p = await api('/api/photos/' + id);
  const st = await api('/api/settings');
  let portrait = params.get('o') ? params.get('o') === 'portrait' : st.settings.display.mount.startsWith('portrait');
  const key = () => (portrait ? 'portrait' : 'landscape');
  const auto = () => p['auto_' + key()];
  let fit = p['fit_' + key()];
  let crop = { ...auto().crop };
  let dirty = false;

  const render = () => {
    const effective = fit === 'auto' ? auto().fit : fit;
    view.innerHTML = `
      <div class="spread"><a href="#/bilder" class="btn">‹ Bilder</a>
        <div class="row">
          <button class="icon ${p.favorite ? 'on' : ''}" id="fav" aria-label="Favorit">★</button>
        </div></div>
      <div class="chips">
        <button class="chip ${portrait ? 'on' : ''}" data-o="portrait">Hochkant</button>
        <button class="chip ${portrait ? '' : 'on'}" data-o="landscape">Quer</button>
        <span class="small muted" style="align-self:center">${portrait === st.settings.display.mount.startsWith('portrait') ? 'so hängt dein Rahmen' : 'falls du ihn mal drehst'}</span>
      </div>
      <div class="editor ${effective === 'whole' ? 'whole' : ''}" id="ed"><img id="edimg" src="/photos/${p.id}/image" alt=""><div class="box" id="box"></div></div>
      <div class="chips">
        <button class="chip ${fit === 'auto' ? 'on' : ''}" data-fit="auto">Automatisch</button>
        <button class="chip ${fit === 'crop' ? 'on' : ''}" data-fit="crop">Ausschnitt</button>
        <button class="chip ${fit === 'whole' ? 'on' : ''}" data-fit="whole">Ganzes Bild</button>
      </div>
      <p class="small muted">${fit === 'auto' ? `Automatisch: ${auto().fit === 'crop' ? 'füllt den Rahmen mit diesem Ausschnitt' : 'zeigt das ganze Bild mit Rand, weil sonst zu viel fehlen würde'}.` : fit === 'crop' ? 'Rahmen verschieben, mit dem Regler größer oder kleiner.' : 'Das ganze Bild, mit weißem Rand. Dort kommen später die Infos hin.'}</p>
      ${effective === 'crop' ? `<label class="field">Größe des Ausschnitts<input type="range" id="zoom" min="20" max="100" value="${Math.round(Math.max(crop.w, crop.h) * 100)}"></label>` : ''}
      <div class="row"><button class="grow" id="preview">Vorschau auf dem Rahmen</button><button class="primary grow" id="save" ${dirty ? '' : 'disabled'}>Speichern</button></div>
      <div id="pv"></div>
      <section class="card tight stack">
        <label class="switch"><span>Im Wechsel</span><input type="checkbox" id="en" ${p.enabled ? 'checked' : ''}></label>
        <div class="row wrap">
          <button id="next">Als Nächstes zeigen</button>
          ${p.deleted_at ? '<button id="restore">Wiederherstellen</button>' : '<button class="danger" id="del">In den Papierkorb</button>'}
        </div>
        <p class="small muted">${esc(p.filename)} · ${p.width}×${p.height}${p.taken_at ? ' · aufgenommen ' + new Date(p.taken_at).toLocaleDateString('de-DE') : ''}${p.added_by ? ' · von ' + esc(p.added_by) : ''} · ${p.show_count}× gezeigt</p>
      </section>
      <section class="card tight stack">
        <div class="spread"><b>Ausschnitte</b><a class="btn" href="#/ausschnitte?ids=${p.id}">Vorschläge ansehen</a></div>
        <div class="cuts" id="cuts"><span class="small muted">…</span></div>
      </section>`;
    wire();
    api(`/api/photos/${p.id}/cutouts`).then(({ formats, cutouts }) => {
      const chosen = cutouts.filter((c) => c.chosen);
      const el = $('#cuts');
      if (!el) return;
      el.innerHTML = chosen.length
        ? chosen.map((c) => { const f = formats.find((x) => x.key === c.format); return `<div class="cut" style="aspect-ratio:${f.ratio};${cutStyle(p, c.crop)}" title="${f.label}"><span class="tag">${f.label}</span></div>`; }).join('')
        : '<span class="small muted">Noch keiner gewählt: der Rahmen nimmt den automatischen Ausschnitt.</span>';
    }).catch(() => {});
  };

  const place = () => {
    const img = $('#edimg'), box = $('#box');
    if (!img || !box || !img.clientWidth) return;
    const W = img.clientWidth, H = img.clientHeight;
    Object.assign(box.style, { left: crop.x * W + 'px', top: crop.y * H + 'px', width: crop.w * W + 'px', height: crop.h * H + 'px' });
  };
  // keep the frame's aspect: w/h in shares = aspect * (photo h / photo w)
  const ratio = () => auto().aspect * (p.height / p.width);
  const setSize = (s) => {
    const cx = crop.x + crop.w / 2, cy = crop.y + crop.h / 2;
    let w, h;
    if (ratio() >= 1) { w = s; h = s / ratio(); } else { h = s; w = s * ratio(); }
    if (w > 1) { h /= w; w = 1; }
    if (h > 1) { w /= h; h = 1; }
    crop = { w, h, x: Math.min(Math.max(cx - w / 2, 0), 1 - w), y: Math.min(Math.max(cy - h / 2, 0), 1 - h) };
  };
  const markDirty = () => { dirty = true; const s = $('#save'); if (s) s.disabled = false; };

  function wire() {
    const img = $('#edimg');
    img.complete ? place() : img.addEventListener('load', place);
    const ed = $('#ed');
    let drag = null;
    ed.addEventListener('pointerdown', (e) => {
      if (fit === 'whole' || (fit === 'auto' && auto().fit === 'whole')) return;
      ed.setPointerCapture(e.pointerId);
      drag = { x: e.clientX, y: e.clientY, c: { ...crop } };
    });
    ed.addEventListener('pointermove', (e) => {
      if (!drag) return;
      const W = img.clientWidth, H = img.clientHeight;
      crop.x = Math.min(Math.max(drag.c.x + (e.clientX - drag.x) / W, 0), 1 - crop.w);
      crop.y = Math.min(Math.max(drag.c.y + (e.clientY - drag.y) / H, 0), 1 - crop.h);
      place();
      if (fit === 'auto') { fit = 'crop'; $$('[data-fit]').forEach((b) => b.classList.toggle('on', b.dataset.fit === 'crop')); }
      markDirty();
    });
    const end = () => { drag = null; };
    ed.addEventListener('pointerup', end); ed.addEventListener('pointercancel', end);
    const zoom = $('#zoom');
    if (zoom) zoom.oninput = () => { setSize(zoom.value / 100); place(); if (fit === 'auto') fit = 'crop'; markDirty(); };
    $$('[data-fit]').forEach((b) => b.onclick = () => { fit = b.dataset.fit; markDirty(); render(); });
    $$('[data-o]').forEach((b) => b.onclick = () => {
      if (dirty && !confirm('Änderungen verwerfen?')) return;
      portrait = b.dataset.o === 'portrait'; fit = p['fit_' + key()]; crop = { ...auto().crop }; dirty = false; render();
    });
    $('#save').onclick = async () => {
      const body = { ['fit_' + key()]: fit, ['crop_' + key()]: fit === 'crop' ? crop : null };
      try { Object.assign(p, await api('/api/photos/' + p.id, { method: 'PATCH', json: body })); dirty = false; toast('Gespeichert'); render(); } catch (e) { fail(e); }
    };
    $('#preview').onclick = async () => {
      if (dirty) await $('#save').onclick();
      $('#pv').innerHTML = '<div class="row small muted"><span class="spinner"></span> Wird berechnet (auf dem Pi ein paar Sekunden) …</div>';
      const url = `/photos/${p.id}/preview?orientation=${key()}&t=${Date.now()}`;
      const im = new Image();
      im.onload = () => { $('#pv').innerHTML = ''; const f = document.createElement('div'); f.className = 'frame ' + key(); f.appendChild(im); $('#pv').appendChild(f); };
      im.onerror = () => { $('#pv').innerHTML = '<p class="warn">Vorschau ging nicht.</p>'; };
      im.src = url;
    };
    $('#fav').onclick = async () => { Object.assign(p, await api('/api/photos/' + p.id, { method: 'PATCH', json: { favorite: !p.favorite } })); render(); };
    $('#en').onchange = async (e) => { Object.assign(p, await api('/api/photos/' + p.id, { method: 'PATCH', json: { enabled: e.target.checked } })); toast(p.enabled ? 'Wieder im Wechsel' : 'Pausiert'); };
    $('#next').onclick = async () => {
      try { const r = await api(`/api/photos/${p.id}/next`, { method: 'POST' }); toast(`Kommt ${r.day.toLowerCase()} um ${r.time}`); } catch (e) { fail(e); }
    };
    const del = $('#del');
    if (del) del.onclick = async () => { await api('/api/photos/' + p.id, { method: 'DELETE' }); toast('Im Papierkorb (30 Tage)'); location.hash = '#/bilder'; };
    const res = $('#restore');
    if (res) res.onclick = async () => { await api(`/api/photos/${p.id}/restore`, { method: 'POST' }); toast('Wiederhergestellt'); routes.bild(id, params); };
  }
  window.onresize = place;
  render();
};

// -- settings pages: shared frame ---------------------------------------------------
/**
 * A page that edits part of the settings: back link, title, its own Speichern.
 * `body(ctx)` returns the HTML, `wire(ctx)` sets the handlers; both run again on every
 * render, so handlers always see the current `ctx.s` (after a save it is the server's copy).
 * ctx: s (settings), data (the whole GET reply), touch() marks dirty, redraw() marks dirty
 * and draws again, draw() only draws again, status (info sources, when `status` is set).
 */
async function settingsPage({ back, backLabel, title, intro = '', body, wire = () => {}, status = false, savedMsg = 'Gespeichert.' }) {
  const [data, st] = await Promise.all([api('/api/settings'), status ? api('/api/info/status') : null]);
  const ctx = { data, s: data.settings, status: st ? st.sources : [], dirty: false };
  ctx.touch = () => { ctx.dirty = true; const b = $('#save'); if (b) b.disabled = false; };
  ctx.redraw = () => { ctx.dirty = true; draw(); };
  ctx.draw = () => draw();
  const draw = () => {
    const y = window.scrollY;
    const rows = status ? ctx.status.filter((x) => status(x, ctx)) : [];
    view.innerHTML = `
      <div class="spread"><a href="${back}" class="btn">‹ ${backLabel}</a><button class="primary" id="save" ${ctx.dirty ? '' : 'disabled'}>Speichern</button></div>
      <h1>${title}</h1>
      ${intro ? `<p class="small muted">${intro}</p>` : ''}
      ${rows.length ? `<section class="card tight list">${rows.map(srcLine).join('')}</section>` : ''}
      ${body(ctx)}`;
    wire(ctx);
    $('#save').onclick = async () => {
      const b = $('#save'); b.disabled = true;
      try {
        const r = await api('/api/settings', { method: 'PUT', json: ctx.s });
        ctx.s = r.settings; ctx.dirty = false; toast(savedMsg); draw();
        if (status) setTimeout(async () => { try { ctx.status = (await api('/api/info/status')).sources; if (!ctx.dirty) draw(); } catch (_) {} }, 4000);
      } catch (e) { fail(e); b.disabled = false; }
    };
    window.scrollTo(0, y);
  };
  draw();
}

/** One information source as a status line: name, when fetched, summary, error. */
function srcLine(x) {
  const when = x.ok_at ? `geholt ${ago(x.ok_at)}` : 'noch nicht geholt';
  return `<div><div class="spread"><b>${esc(x.label)}</b><span class="small muted">${when}</span></div>
    ${x.summary ? `<div class="small">${esc(x.summary)}</div>` : ''}
    ${x.error ? `<div class="small" style="color:var(--red)">${esc(x.error)}</div>` : ''}</div>`;
}

/** A row of a hub page: dot, title, one line of state, ›. */
function hubRow(href, title, line, state) {
  const dot = { ok: 'var(--green)', bad: 'var(--red)', off: '#C9C4B8' }[state] || 'transparent';
  return `<a href="${href}" class="hubrow"><span class="dot" style="background:${dot}"></span>
    <span class="grow"><b>${esc(title)}</b><br><span class="small ${state === 'bad' ? '' : 'muted'}" ${state === 'bad' ? 'style="color:var(--red)"' : ''}>${esc(line)}</span></span><span class="muted" aria-hidden="true">›</span></a>`;
}

// -- Einstellungen (Übersicht) -------------------------------------------------------
routes.einstellungen = async () => {
  const [st, data, log] = await Promise.all([api('/api/state'), api('/api/settings'), api('/api/log')]);
  const s = data.settings;
  const panel = st.panel;
  const mount = (data.mounts.find((m) => m.id === s.display.mount) || {}).label || s.display.mount;
  const day = Date.now() / 1000 - 86400;
  const problems = log.events.filter((e) => e.level === 'error' && e.at > day).length;
  let html = `<h1>Einstellungen</h1>`;
  for (const d of st.pending) {
    html += `<div class="warn stack"><div><b>Ein Rahmen meldet sich</b><br><span class="small">${esc(d.device_id)} · ${esc(d.mac || '')}</span></div><button class="primary" data-approve="${esc(d.device_id)}">Verbinden</button></div>`;
  }
  html += `<section class="card tight stack">`;
  if (panel) {
    const d = panel.device;
    html += `<div class="spread"><b>${esc(d.name || d.device_id)}</b>${panel.battery != null ? `<span class="pill">${batteryIcon(panel.battery)} ${Math.round(panel.battery)} %${panel.charging ? ' · lädt' : ''}</span>` : ''}</div>
      <div class="small muted">Zuletzt gemeldet ${d.last_seen ? ago(d.last_seen) : '–'}${d.next_wake ? ` · wacht ${when(d.next_wake)} auf` : ''}</div>
      ${panel.missed_wake ? `<div class="warn">Zur geplanten Weckzeit ${when(d.next_wake)} hat sich der Rahmen nicht gemeldet. Prüfe WLAN und Strom von Rahmen und Server; ein kurzer Druck auf die Taste am Rahmen weckt ihn.</div>` : ''}`;
  } else {
    html += `<a href="#/rahmen" class="spread" style="text-decoration:none;color:inherit"><span><b>Noch kein Rahmen verbunden</b><br><span class="small muted">So richtest du ihn ein</span></span><span aria-hidden="true">›</span></a>`;
  }
  html += `<label class="switch" style="border-top:1px solid var(--line);padding-top:10px"><span>Wechsel pausieren<br><span class="small muted">Das Bild bleibt, der Rahmen wacht nur einmal am Tag kurz auf.</span></span><input type="checkbox" id="pause" ${s.schedule.paused ? 'checked' : ''}></label>
    </section>`;
  const times = (l) => l.map((x) => x.time).join(', ') || 'keine';
  html += `<section class="card hub">
      ${hubRow('#/zeitplan', 'Zeitplan', `werktags ${times(s.schedule.weekday)} · Wochenende ${times(s.schedule.weekend)}`)}
      ${hubRow('#/rahmen', 'Rahmen', `${mount}${s.display.test_pattern ? ' · Testbild an' : ''}`)}
      ${hubRow('#/farben', 'Bild und Farben', `Rand ${s.display.background === 'black' ? 'schwarz' : 'weiß'} · zuschneiden bis ${Math.round(s.display.auto_crop_limit * 100)} %`)}
      ${hubRow('#/app', 'Rahmen-App', st.package ? `Version ${st.package.version}` : 'noch keine hochgeladen')}
      ${hubRow('#/zugang', 'Zugang', 'Passwort, Passkeys für unterwegs, abmelden')}
      ${hubRow('#/version', 'Version und Updates', 'installierte Version, neue Version laden')}
      ${hubRow('#/protokoll', 'Protokoll', problems ? `${problems} Fehler in den letzten 24 Stunden` : 'keine Fehler in den letzten 24 Stunden', problems ? 'bad' : '')}
    </section>
    <label class="field">Dein Name (steht bei deinen Bildern)<input type="text" id="who" value="${esc(localStorage.getItem('rahmen.who') || '')}" placeholder="z. B. Anna"></label>`;
  view.innerHTML = html;
  $('#pause').onchange = async (e) => {
    s.schedule.paused = e.target.checked;
    try { await api('/api/settings', { method: 'PUT', json: s }); toast(s.schedule.paused ? 'Pausiert' : 'Wechsel läuft wieder'); } catch (err) { fail(err); e.target.checked = !e.target.checked; }
  };
  $('#who').onchange = (e) => { localStorage.setItem('rahmen.who', e.target.value.trim()); toast('Gemerkt'); };
  $$('[data-approve]').forEach((b) => b.onclick = async () => { await api(`/api/panels/${b.dataset.approve}/approve`, { method: 'POST' }); toast('Verbunden'); route(); });
};

// -- Zeitplan ---------------------------------------------------------------------
routes.zeitplan = () => settingsPage({
  back: '#/einstellungen', backLabel: 'Einstellungen', title: 'Zeitplan', savedMsg: 'Gespeichert. Gilt ab dem nächsten Aufwachen.',
  body: ({ s, data }) => {
    const per = s.schedule.weekday.length * 5 + s.schedule.weekend.length * 2;
    const weeks = 90 / (per / 7 * 1.15 + 0.5) / 7;
    const slotRows = (which) => s.schedule[which].map((sl, i) => `
      <div class="row"><input type="time" value="${sl.time}" data-w="${which}" data-i="${i}">
        <span class="grow small muted">${i === 0 && sl.info ? 'mit Infos' : ''}</span><button class="icon" data-del="${which}" data-i="${i}" aria-label="Entfernen">✕</button></div>`).join('');
    return `
      <section class="card tight">
        <div class="spread"><b>${per} Wechsel pro Woche</b><span class="muted">≈ ${weeks.toFixed(weeks < 10 ? 1 : 0)} Wochen Akku</span></div>
        <div class="bar"><span style="width:${Math.min(100, weeks / 8 * 100)}%"></span></div>
        <p class="small muted">Jedes Aufwachen kostet gut 1 % Akku, egal wie viel sich ändert.</p>
      </section>
      <section class="card"><h2>Werktags</h2>${slotRows('weekday')}<button data-add="weekday">＋ Uhrzeit</button></section>
      <section class="card"><h2>Wochenende</h2>${slotRows('weekend')}<button data-add="weekend">＋ Uhrzeit</button></section>
      <section class="card">
        <label class="switch"><span>Feiertage wie Wochenende</span><input type="checkbox" id="hol" ${s.schedule.holidays_as_weekend ? 'checked' : ''}></label>
        <label class="field">Bundesland<select id="state">${data.states.map((x) => `<option value="${x.id}" ${x.id === s.schedule.state ? 'selected' : ''}>${x.label}</option>`).join('')}</select></label>
        <p class="small muted">Urlaubstage kommen aus <a href="#/infos/urlaube">Infos › Urlaube</a>: dort je Urlaub der Schalter „Tage wie Wochenende“.</p>
      </section>`;
  },
  wire: (ctx) => {
    const sc = ctx.s.schedule;
    $$('input[type=time]').forEach((i) => i.onchange = () => { sc[i.dataset.w][i.dataset.i].time = i.value; ctx.touch(); });
    $$('[data-del]').forEach((b) => b.onclick = () => { sc[b.dataset.del].splice(b.dataset.i, 1); ctx.redraw(); });
    $$('[data-add]').forEach((b) => b.onclick = () => {
      const list = sc[b.dataset.add];
      const last = list.length ? list[list.length - 1].time : '07:00';
      const h = Math.min(22, Number(last.split(':')[0]) + 4);
      list.push({ time: `${String(h).padStart(2, '0')}:00`, info: false }); ctx.redraw();
    });
    $('#hol').onchange = (e) => { sc.holidays_as_weekend = e.target.checked; ctx.touch(); };
    $('#state').onchange = (e) => { sc.state = e.target.value; ctx.touch(); };
  },
});

// -- Rahmen -----------------------------------------------------------------------
routes.rahmen = async () => {
  const [st, data] = await Promise.all([api('/api/state'), api('/api/settings')]);
  const s = data.settings;
  const panel = st.panel;
  let html = `<div class="spread"><a href="#/einstellungen" class="btn">‹ Einstellungen</a><button class="primary" id="save" disabled>Speichern</button></div><h1>Rahmen</h1>`;
  for (const d of st.pending) {
    html += `<div class="warn stack"><div><b>Ein Rahmen meldet sich</b><br><span class="small">${esc(d.device_id)} · ${esc(d.mac || '')}</span></div><button class="primary" data-approve="${esc(d.device_id)}">Verbinden</button></div>`;
  }
  if (panel) {
    const d = panel.device;
    html += `<section class="card"><div class="spread"><h2>${esc(d.name || d.device_id)}</h2>${panel.battery != null ? `<span class="pill">${batteryIcon(panel.battery)} ${Math.round(panel.battery)} %${panel.charging ? ' · lädt' : ''}</span>` : ''}</div>
      <div class="small muted">Zuletzt gemeldet ${d.last_seen ? ago(d.last_seen) : '–'}${d.next_wake ? ` · nächstes Aufwachen ${when(d.next_wake)}` : ''}<br>${esc(d.ip || '')} · App ${esc(d.fw_version || '?')} · ${esc(d.mac || '')}</div>
      <div class="row"><button id="rename">Umbenennen</button><button class="danger" data-forget="${esc(d.device_id)}">Entfernen</button></div></section>`;
  } else {
    html += `<div class="hint">Noch kein Rahmen verbunden. Unter <a href="#/app">Einstellungen › Rahmen-App</a> steht, was im Rahmen einzutragen ist; meldet er sich, erscheint er hier zum Verbinden.</div>`;
  }
  html += `<section class="card"><h2>Ausrichtung</h2>
      <label class="field">So hängt der Rahmen<select id="mount">${data.mounts.map((m) => `<option value="${m.id}" ${m.id === s.display.mount ? 'selected' : ''}>${m.label}</option>`).join('')}</select></label>
      <label class="switch"><span>Testbild senden<br><span class="small muted">Der Pfeil muss an der Wand nach oben zeigen.</span></span><input type="checkbox" id="test" ${s.display.test_pattern ? 'checked' : ''}></label>
      ${s.display.test_pattern ? `<div class="frame ${s.display.mount.startsWith('portrait') ? 'portrait' : 'landscape'}"><img src="/test-pattern?t=${Date.now()}" alt="Testbild"></div>` : ''}
    </section>`;
  view.innerHTML = html;
  $('#mount').onchange = (e) => { s.display.mount = e.target.value; $('#save').disabled = false; };
  $('#save').onclick = async () => { try { await api('/api/settings', { method: 'PUT', json: s }); toast('Gespeichert. Die Bilder werden neu berechnet.'); routes.rahmen(); } catch (e) { fail(e); } };
  $('#test').onchange = async (e) => { s.display.test_pattern = e.target.checked; try { await api('/api/settings', { method: 'PUT', json: s }); } catch (err) { fail(err); } routes.rahmen(); };
  $$('[data-approve]').forEach((b) => b.onclick = async () => { await api(`/api/panels/${b.dataset.approve}/approve`, { method: 'POST' }); toast('Verbunden'); routes.rahmen(); });
  $$('[data-forget]').forEach((b) => b.onclick = async () => {
    if (!confirm('Rahmen entfernen? Er muss sich danach neu verbinden.')) return;
    await api(`/api/panels/${b.dataset.forget}/forget`, { method: 'POST' }); routes.rahmen();
  });
  const rn = $('#rename');
  if (rn) rn.onclick = async () => {
    const name = prompt('Name des Rahmens', panel.device.name || '');
    if (name == null) return;
    await api(`/api/panels/${panel.device.device_id}/rename`, { method: 'POST', json: { name } }); routes.rahmen();
  };
};

// -- Bild und Farben ----------------------------------------------------------------
routes.farben = () => settingsPage({
  back: '#/einstellungen', backLabel: 'Einstellungen', title: 'Bild und Farben', savedMsg: 'Gespeichert. Die Bilder werden neu berechnet.',
  body: ({ s }) => `
    <section class="card">
      <label class="field">Rand um ganze Bilder<select id="bg"><option value="white" ${s.display.background === 'white' ? 'selected' : ''}>Weiß</option><option value="black" ${s.display.background === 'black' ? 'selected' : ''}>Schwarz</option></select></label>
      <label class="field">Automatisch zuschneiden, solange höchstens <b id="limv">${Math.round(s.display.auto_crop_limit * 100)} %</b> fehlen<input type="range" id="lim" min="0" max="60" value="${Math.round(s.display.auto_crop_limit * 100)}"></label>
    </section>
    <section class="card"><h2>Farben</h2>
      ${[['saturation', 'Sättigung', 0.5, 2.5], ['contrast', 'Kontrast', 0.5, 2], ['exposure', 'Helligkeit', 0.6, 1.6], ['scurve', 'S-Kurve', 0, 1], ['sharpen', 'Schärfe', 0, 2]]
        .map(([k, l, a, b]) => `<label class="field">${l} <b data-tv="${k}">${s.tone[k].toFixed(2)}</b><input type="range" data-tone="${k}" min="${a}" max="${b}" step="0.05" value="${s.tone[k]}"></label>`).join('')}
      <label class="switch"><span>Rastern (Dithering)</span><input type="checkbox" id="dither" ${s.tone.dither !== 'none' ? 'checked' : ''}></label>
    </section>`,
  wire: (ctx) => {
    const s = ctx.s;
    $('#bg').onchange = (e) => { s.display.background = e.target.value; ctx.touch(); };
    $('#lim').oninput = (e) => { s.display.auto_crop_limit = e.target.value / 100; $('#limv').textContent = e.target.value + ' %'; ctx.touch(); };
    $$('[data-tone]').forEach((r) => r.oninput = () => { s.tone[r.dataset.tone] = Number(r.value); $(`[data-tv=${r.dataset.tone}]`).textContent = Number(r.value).toFixed(2); ctx.touch(); });
    $('#dither').onchange = (e) => { s.tone.dither = e.target.checked ? 'floyd' : 'none'; ctx.touch(); };
  },
});

// -- Rahmen-App ---------------------------------------------------------------------
routes.app = async () => {
  const [st, fa] = await Promise.all([api('/api/state'), api('/api/frame-app')]);
  const c = fa.certificate;
  const url = fa.server_url || st.server_url;
  const serverIp = (url || '').replace(/^https?:\/\//, '').replace(/:\d+$/, '');
  const samsungBody = `
      <p class="small">Samsung stellt das Zertifikat für deinen Rahmen aus; du brauchst nur ein kostenloses Samsung-Konto. Mach das am Computer (Windows, Mac oder Linux), nicht am Handy.</p>
      <h3 class="small">1. Geräte-ID des Rahmens</h3>
      <p class="small muted">Am Rahmen den Entwicklermodus einschalten und als IP-Adresse des Entwicklungsrechners <code>${esc(serverIp || 'die Adresse dieses Servers')}</code> eintragen. Dann den Rahmen kurz wecken und hier tippen:</p>
      <div class="spread"><input type="text" id="duid" placeholder="z. B. ABCDEF1234567" autocomplete="off" spellcheck="false"><button id="duid-get">Vom Rahmen holen</button></div>
      <h3 class="small">2. Bei Samsung anmelden</h3>
      <button class="primary" id="sam-start">Weiter</button>
      <div id="sam-steps"></div>`;
  const uploadBody = `
      <p class="small">Hast du schon ein Samsung-Zertifikat aus Tizen Studio: die Dateien <b>author.p12</b> und <b>distributor.p12</b> (Stufe Partner, mit der Geräte-ID des Rahmens) und das Passwort dazu.</p>
      <form id="cert-form">
        <label class="field">author.p12<input type="file" name="author" accept=".p12" required></label>
        <label class="field">distributor.p12<input type="file" name="distributor" accept=".p12" required></label>
        <label class="field">Passwort<input type="password" name="password" autocomplete="off"></label>
        <label class="field">Passwort für distributor.p12, falls anders<input type="password" name="password2" autocomplete="off"></label>
        <button class="primary" type="submit">Hochladen und App bauen</button>
      </form>
      <p class="small muted">Das Passwort wird nicht gespeichert, nur der Schlüssel. Er bleibt auf diesem Server.</p>`;
  const certCard = c ? `
    <section class="card">
      <h2>Samsung-Zertifikat</h2>
      <p>${esc(c.author.subject || 'ohne Namen')}, gültig bis ${esc(c.distributor.not_after || '?')}<br>
      <span class="small muted">Für Rahmen mit der Geräte-ID ${c.distributor.duids.map(esc).join(', ')}</span></p>
      ${c.distributor.partner ? '' : '<div class="warn">Das Zertifikat hat nur die Stufe „Public“. Die App braucht „Partner“, sonst kann sie den Rahmen nicht schlafen legen und wecken.</div>'}
      ${c.distributor.samsung ? '' : '<div class="warn">Das ist kein Samsung-Zertifikat. Ein Tizen-Zertifikat reicht für den Rahmen nicht.</div>'}
      <p class="small muted">Der Server baut und signiert die App selbst, auch nach jedem Update von rahmen.</p>
      <button id="cert-del">Zertifikat entfernen</button>
    </section>
    <details class="card"><summary>Neues Zertifikat von Samsung holen</summary>${samsungBody}</details>
    <details class="card"><summary>Anderes Zertifikat hochladen</summary>${uploadBody}</details>` : `
    <section class="card">
      <h2>Zertifikat von Samsung holen</h2>${samsungBody}
    </section>
    <details class="card"><summary>Vorhandenes Zertifikat hochladen</summary>${uploadBody}</details>`;
  view.innerHTML = `<div class="spread"><a href="#/einstellungen" class="btn">‹ Einstellungen</a></div><h1>Rahmen-App</h1>
    <section class="card">
      ${fa.package ? `<p>Bereit: Version <b>${esc(fa.package.version)}</b>. Der Rahmen holt sie beim nächsten Aufwachen.</p>` : '<p class="muted">Noch keine App bereit.</p>'}
      ${url ? `<p class="small">Im Rahmen unter <i>Inhaltsquelle › Benutzerdefiniert</i> eintragen:<br><code>${esc(url)}/install</code></p>` : ''}
      <p class="small muted">Diese Adresse darf sich später nicht mehr ändern, sonst verliert der Rahmen seine Verbindung. Am besten bekommt der Server im Router eine feste IP.</p>
    </section>
    ${certCard}
    <details class="card"><summary>Fertige App (.wgt) hochladen</summary>
      <p class="small muted">Nur, wenn du die App selbst gebaut hast. Mit Zertifikat baut der Server sie bei der nächsten Änderung wieder selbst.</p>
      <label class="btn">.wgt hochladen<input type="file" id="wgt" accept=".wgt" hidden></label>
    </details>`;
  $('#wgt').onchange = async (e) => {
    const f = e.target.files[0]; if (!f) return;
    const fd = new FormData(); fd.append('wgt', f, f.name);
    try { const r = await api('/api/package', { method: 'POST', body: fd }); toast(`App ${r.version} bereit. Der Rahmen holt sie beim nächsten Aufwachen.`); routes.app(); } catch (err) { fail(err); }
  };
  const form = $('#cert-form');
  if (form) form.onsubmit = async (e) => {
    e.preventDefault();
    const btn = $('button[type=submit]', form); btn.disabled = true; btn.textContent = 'Baue die App …';
    try {
      const r = await api('/api/frame-app/certificate', { method: 'POST', body: new FormData(form) });
      toast(r.package ? `App ${r.package.version} gebaut und signiert.` : 'Zertifikat gespeichert.');
      routes.app();
    } catch (err) { fail(err); btn.disabled = false; btn.textContent = 'Hochladen und App bauen'; }
  };
  $('#duid-get').onclick = async (e) => {
    const b = e.target; b.disabled = true; b.textContent = 'Suche den Rahmen …';
    try { const r = await api('/api/frame-app/duid', { method: 'POST' }); $('#duid').value = r.duid; toast(`Geräte-ID vom Rahmen ${r.ip} geholt.`); }
    catch (err) { fail(new Error(`${err.message}. Ist der Entwicklermodus mit ${serverIp} an und der Rahmen wach?`)); }
    b.disabled = false; b.textContent = 'Vom Rahmen holen';
  };
  $('#sam-start').onclick = async () => {
    const duid = $('#duid').value.trim();
    if (!duid) { fail(new Error('Erst die Geräte-ID eintragen oder vom Rahmen holen.')); return; }
    try {
      const r = await api('/api/frame-app/samsung', { method: 'POST', json: { duids: [duid], origin: location.origin } });
      const win = /Win/.test(navigator.platform || navigator.userAgent);
      const cmdRow = (label, how, cmd) => `<p class="small"><b>${label}:</b> ${how}</p><input type="text" class="cmd" readonly value="${esc(cmd)}">`;
      const winRow = `<p class="small"><b>Windows:</b> <a class="btn" href="${esc(r.windows)}" download="rahmen-samsung.cmd">rahmen-samsung.cmd laden</a><br>Dann die Datei öffnen (Doppelklick im Download-Ordner). Fragt der Browser oder Windows nach, ob du sie behalten bzw. ausführen willst: ja.</p>`;
      const rows = [winRow, cmdRow('Mac/Linux', 'ein Terminal öffnen (Mac: Programm „Terminal“), diese Zeile einfügen, Enter', r.unix)];
      $('#sam-steps').innerHTML = `${(win ? rows : rows.reverse()).join('')}
        <p class="small">Der Browser öffnet die Anmeldung bei Samsung. Danach holt der Server das Zertifikat und baut die App; du landest wieder hier. Datei und Zeile gelten 30 Minuten.</p>`;
      document.querySelectorAll('#sam-steps .cmd').forEach((i) => { i.onfocus = () => { i.select(); try { navigator.clipboard.writeText(i.value); toast('Kopiert.'); } catch (_) {} }; });
    } catch (err) { fail(err); }
  };
  const del = $('#cert-del');
  if (del) del.onclick = async () => {
    if (!confirm('Zertifikat vom Server löschen? Die fertige App bleibt, wird aber nicht mehr neu gebaut.')) return;
    try { await api('/api/frame-app/certificate', { method: 'DELETE' }); routes.app(); } catch (err) { fail(err); }
  };
};

// -- Version und Updates ------------------------------------------------------------
routes.version = async () => {
  view.innerHTML = `<div class="spread"><a href="#/einstellungen" class="btn">‹ Einstellungen</a></div><h1>Version und Updates</h1>
    <section class="card" id="upd"><p class="muted">Frage GitHub nach der neuesten Version …</p></section>`;
  const u = await api('/api/update');
  const box = $('#upd');
  const notes = u.latest && u.latest.notes ? `<details><summary>Was ist neu in ${esc(u.latest.version)}</summary><p class="small" style="white-space:pre-wrap">${esc(u.latest.notes)}</p></details>` : '';
  box.innerHTML = `<p>Installiert: <b>${esc(u.current)}</b></p>
    ${u.error ? `<p class="small muted">Neueste Version nicht abrufbar: ${esc(u.error)}</p>` : ''}
    ${u.latest && !u.available ? '<p>Das ist die neueste Version.</p>' : ''}
    ${u.available ? `<p>Neu: <b>${esc(u.latest.version)}</b></p>${notes}
      ${u.cannot_apply ? `<p class="small">${esc(u.cannot_apply)}</p>` : '<button class="primary" id="go">Jetzt aktualisieren</button><p class="small muted">Dauert etwa eine Minute. Vorher wird die Datenbank gesichert; Bilder und Einstellungen bleiben.</p>'}` : ''}`;
  const go = $('#go');
  if (go) go.onclick = async () => {
    go.disabled = true; go.textContent = 'Lädt …';
    try {
      await api('/api/update', { method: 'POST', json: { version: u.latest.version } });
      box.innerHTML = '<p>Update eingespielt, der Server startet neu …</p>';
      // wait for the new program to answer, then show the page again
      for (let i = 0; i < 60; i++) {
        await new Promise((r) => setTimeout(r, 2000));
        try { const s = await fetch('/api/auth'); if (s.ok) { location.reload(); return; } } catch (_) { /* still restarting */ }
      }
      box.innerHTML = '<p>Der Server meldet sich noch nicht. Seite gleich neu laden.</p>';
    } catch (err) { fail(err); go.disabled = false; go.textContent = 'Jetzt aktualisieren'; }
  };
};

// -- Protokoll --------------------------------------------------------------------
routes.protokoll = async (_arg, params) => {
  const { events } = await api('/api/log');
  const only = params.get('nur') === 'probleme';
  const all = params.get('alle') === '1';
  const list = events.filter((e) => !only || e.level !== 'info');
  const shown = all ? list : list.slice(0, 100);
  const q = (o) => '#/protokoll?' + new URLSearchParams({ ...(only ? { nur: 'probleme' } : {}), ...(all ? { alle: '1' } : {}), ...o }).toString();
  view.innerHTML = `<div class="spread"><a href="#/einstellungen" class="btn">‹ Einstellungen</a></div><h1>Protokoll</h1>
    <div class="row"><a class="btn chip ${only ? '' : 'on'}" href="#/protokoll">Alle</a><a class="btn chip ${only ? 'on' : ''}" href="#/protokoll?nur=probleme">Nur Probleme</a></div>
    <section class="card tight list small">${shown.map((e) => `<div><span class="muted">${when(e.at)}</span>${e.level !== 'info' ? ` <span class="badge">${esc(e.level)}</span>` : ''}<br>${esc(e.msg)}</div>`).join('') || '<div class="muted">Nichts.</div>'}</section>
    ${shown.length < list.length ? `<a class="btn" href="${q({ alle: '1' })}">Alle ${list.length} zeigen</a>` : ''}`;
};

// -- Ausschnitte (Vorschläge nach dem Hochladen) -----------------------------------
// A crop shown with CSS only: the thumbnail as background, scaled and shifted to the window.
const cutStyle = (p, c) =>
  `background-image:url(${p.thumb});background-size:${100 / c.w}% ${100 / c.h}%;` +
  `background-position:${c.w < 1 ? (c.x / (1 - c.w)) * 100 : 0}% ${c.h < 1 ? (c.y / (1 - c.h)) * 100 : 0}%`;

routes.ausschnitte = async (_arg, params) => {
  const ids = (params.get('ids') || '').split(',').filter(Boolean).map(Number);
  const photos = ids.length
    ? (await Promise.all(ids.map((id) => api('/api/photos/' + id).catch(() => null)))).filter(Boolean)
    : (await api('/api/photos?view=unreviewed')).photos;
  if (!photos.length) {
    view.innerHTML = `<h1>Ausschnitte</h1><p class="hint">Nichts zu tun: alle Bilder haben ihre Ausschnitte.</p><p><a class="btn" href="#/bilder">Zu den Bildern</a></p>`;
    return;
  }
  let i = 0;
  const show = async () => {
    const p = photos[i];
    const { formats, cutouts } = await api(`/api/photos/${p.id}/cutouts`);
    const rows = formats.map((f) => {
      const list = cutouts.filter((c) => c.format === f.key);
      const tiles = list.map((c) => `
        <button class="cut ${c.chosen ? 'on' : ''} ${c.suitable ? '' : 'meh'}" data-id="${c.id}" style="aspect-ratio:${f.ratio};${cutStyle(p, c.crop)}" aria-label="${f.label}${c.chosen ? ', gewählt' : ''}">
          ${c.source === 'user' ? `<span class="tag">eigener</span><span class="del" data-del="${c.id}" aria-label="Löschen">&#x2715;</span>` : c.suitable ? '' : '<span class="tag">eher nicht</span>'}
        </button>`).join('');
      return `<div class="cutrow"><div class="spread"><b>${f.label}</b><button class="small" data-own="${f.key}">Eigener Ausschnitt</button></div>
        <div class="cuts">${tiles || '<span class="small muted">kein Vorschlag</span>'}</div></div>`;
    }).join('');
    view.innerHTML = `
      <div class="spread"><h1>Ausschnitte</h1><span class="small muted">${i + 1} von ${photos.length}</span></div>
      <p class="small muted">Tippe an, was du behalten willst. Den Ausschnitt fürs ganze Panel zeigt der Rahmen an Tagen ohne Informationen, den 4:3-Ausschnitt neben der Info-Spalte. „Eher nicht“ heißt: dabei fehlt zu viel vom Bild.</p>
      <div class="card tight"><img class="full" src="${p.thumb}" alt=""><p class="small muted">${esc(p.filename)}</p></div>
      ${rows}
      <div class="row" style="margin-top:14px"><button class="grow" id="skip">Später</button><button class="primary grow" id="done">Fertig${i + 1 < photos.length ? ' · nächstes Bild' : ''}</button></div>`;
    $$('.cut').forEach((b) => b.onclick = async (e) => {
      const c = cutouts.find((x) => x.id === Number(b.dataset.id));
      try {
        if (e.target.dataset.del) await api('/api/cutouts/' + c.id, { method: 'DELETE' });
        else await api('/api/cutouts/' + c.id, { method: 'PATCH', json: { chosen: !c.chosen } });
        show();
      } catch (err) { fail(err); }
    });
    $$('[data-own]').forEach((b) => b.onclick = () => ownCutout(p, formats.find((f) => f.key === b.dataset.own), show));
    const next = async (mark) => {
      if (mark) await api(`/api/photos/${p.id}/reviewed`, { method: 'POST' });
      i++;
      if (i < photos.length) show();
      else { toast('Ausschnitte gespeichert'); location.hash = '#/bilder'; }
    };
    $('#skip').onclick = () => next(false);
    $('#done').onclick = () => next(true);
  };
  show();
};

/** Draw a cutout by hand: the crop editor in a sheet, locked to the format's aspect. */
function ownCutout(p, fmt, after) {
  const ratio = fmt.ratio * (p.height / p.width); // w/h in shares of the photo
  let crop;
  const setSize = (s, cx = 0.5, cy = 0.5) => {
    let w, h;
    if (ratio >= 1) { w = s; h = s / ratio; } else { h = s; w = s * ratio; }
    if (w > 1) { h /= w; w = 1; }
    if (h > 1) { w /= h; h = 1; }
    crop = { w, h, x: Math.min(Math.max(cx - w / 2, 0), 1 - w), y: Math.min(Math.max(cy - h / 2, 0), 1 - h) };
  };
  setSize(0.8);
  const card = sheet(`
    <div class="spread"><b>${fmt.label}</b><button id="oclose">Schließen</button></div>
    <div class="editor" id="oed"><img id="oimg" src="/photos/${p.id}/image" alt=""><div class="box" id="obox"></div></div>
    <label class="field">Größe des Ausschnitts<input type="range" id="ozoom" min="20" max="100" value="80"></label>
    <p class="small muted">Rahmen verschieben, mit dem Regler größer oder kleiner.</p>
    <div class="row"><button class="primary grow" id="osave">Ausschnitt übernehmen</button></div>`);
  const img = $('#oimg', card), box = $('#obox', card), ed = $('#oed', card);
  const place = () => {
    if (!img.clientWidth) return;
    const W = img.clientWidth, H = img.clientHeight;
    Object.assign(box.style, { left: crop.x * W + 'px', top: crop.y * H + 'px', width: crop.w * W + 'px', height: crop.h * H + 'px' });
  };
  img.complete ? place() : img.addEventListener('load', place);
  let drag = null;
  ed.addEventListener('pointerdown', (e) => { ed.setPointerCapture(e.pointerId); drag = { x: e.clientX, y: e.clientY, c: { ...crop } }; });
  ed.addEventListener('pointermove', (e) => {
    if (!drag) return;
    const W = img.clientWidth, H = img.clientHeight;
    crop.x = Math.min(Math.max(drag.c.x + (e.clientX - drag.x) / W, 0), 1 - crop.w);
    crop.y = Math.min(Math.max(drag.c.y + (e.clientY - drag.y) / H, 0), 1 - crop.h);
    place();
  });
  const end = () => { drag = null; };
  ed.addEventListener('pointerup', end); ed.addEventListener('pointercancel', end);
  $('#ozoom', card).oninput = (e) => { setSize(e.target.value / 100, crop.x + crop.w / 2, crop.y + crop.h / 2); place(); };
  $('#oclose', card).onclick = closeSheet;
  $('#osave', card).onclick = async () => {
    try {
      await api(`/api/photos/${p.id}/cutouts`, { method: 'POST', json: { format: fmt.key, ...crop } });
      closeSheet(); toast('Ausschnitt gespeichert'); after();
    } catch (e) { fail(e); }
  };
}

// -- Infos (Übersicht und je Quelle eine Seite) --------------------------------------
const placeHits = (hits, attr, i, label) => hits.map((p, j) => `<button class="spread hit" ${attr}="${i}" data-j="${j}"><span>${esc(p.name)}<span class="muted"> · ${esc([p.region, p.country].filter(Boolean).join(', '))}</span></span><span class="muted">${label}</span></button>`).join('');
const skiHits = (hits, attr, i) => hits.map((r, j) => `<button class="spread hit" ${attr}="${i}" data-j="${j}"><span>${esc(r.name)}<span class="muted"> · ${esc(r.country)}</span></span><span class="muted">hinzufügen</span></button>`).join('');
const placeName = (p) => [p.name, p.region].filter(Boolean).join(', ');
const onEnter = (sel, btnFor) => $$(sel).forEach((inp) => inp.onkeydown = (e) => { if (e.key === 'Enter') { e.preventDefault(); btnFor(inp).click(); } });

routes.infos = async (arg) => {
  if (arg && infoPages[arg]) return infoPages[arg]();
  const [data, status, st] = await Promise.all([api('/api/settings'), api('/api/info/status'), api('/api/state')]);
  const s = data.settings, info = s.info, src = status.sources;
  const errs = (f) => src.filter(f).filter((x) => x.error);
  const state = (configured, f) => !configured ? 'off' : errs(f).length ? 'bad' : 'ok';
  const errLine = (f, fallback) => { const e = errs(f)[0]; return e ? `${e.label.split(' · ').pop()}: ${e.error}` : fallback; };
  const fc = src.find((x) => x.key === 'forecast');
  const wetter = !info.weather.place ? 'Kein Ort gewählt' : `${info.weather.place.split(',')[0]}${fc && fc.summary ? ' · ' + fc.summary : ''}${info.weather.place2 ? ' · zweiter Ort ' + info.weather.place2.split(',')[0] : ''}`;
  const upcoming = (info.trips || []).filter((t) => (t.to || t.from) >= localDate(new Date()));
  const urlaub = st.trip ? `${st.trip.title} · ${st.trip.when}${upcoming.length > 1 ? ` · ${upcoming.length} geplant` : ''}` : 'Keiner geplant';
  const ski = (info.ski || []).length ? info.ski.map((r) => r.name.split(' - ')[0]).join(', ') : 'Keins, die Urlaube haben eigene';
  const cals = info.calendars.filter((c) => c.url);
  const kids = info.untis.kids.filter((k) => k.user);
  const isSki = (x) => x.key.startsWith('ski-');
  const preview = (when) => `/info-preview?layout=quarter&when=${when}&t=${Date.now()}`;
  view.innerHTML = `
    <div class="spread"><h1>Infos</h1><button id="refresh">Jetzt abrufen</button></div>
    <section class="card tight stack">
      <div class="spread"><b class="small">So sieht es heute aus</b>
        <div class="seg"><button class="on" data-pv="morning">morgens</button><button data-pv="afternoon">nachmittags</button></div></div>
      <div class="frame landscape"><img id="pv" src="${preview('morning')}" alt="Vorschau der Infos"></div>
      <label class="field">Spalte neben dem Bild<select id="infol">${[['auto', 'Automatisch, wenn es etwas zu zeigen gibt'], ['none', 'Nie, nur das Bild mit dem Wetter'], ['quarter', 'Immer']].map(([k, l]) => `<option value="${k}" ${s.display.info_layout === k || (k === 'auto' && !['none', 'quarter'].includes(s.display.info_layout)) ? 'selected' : ''}>${l}</option>`).join('')}</select></label>
      <p class="small muted">Nur für quer hängende Rahmen. Ohne eingerichtete Quelle zeigt der Rahmen Platzhalter.</p>
    </section>
    <section class="card hub">
      ${hubRow('#/infos/wetter', 'Wetter', errLine((x) => x.key.startsWith('forecast'), wetter), state(!!info.weather.place, (x) => x.key.startsWith('forecast')))}
      ${hubRow('#/infos/urlaube', 'Urlaube', errLine((x) => x.key.startsWith('trip-'), urlaub), state(upcoming.length > 0, (x) => x.key.startsWith('trip-')))}
      ${hubRow('#/infos/ski', 'Skigebiete', errLine(isSki, ski), state((info.ski || []).length > 0, isSki))}
      ${hubRow('#/infos/kalender', 'Kalender und Abfuhr', errLine((x) => x.source === 'calendar', cals.length ? cals.map((c) => c.name).join(', ') : 'Kein Kalender'), state(cals.length > 0, (x) => x.source === 'calendar'))}
      ${hubRow('#/infos/schule', 'Schule', errLine((x) => x.source === 'untis', kids.length ? `${kids.map((k) => k.name).join(', ')} · Abruf ${info.untis.fetch_time}` : 'Kein Kind eingerichtet'), state(kids.length > 0, (x) => x.source === 'untis'))}
    </section>`;
  $$('[data-pv]').forEach((b) => b.onclick = () => { $$('[data-pv]').forEach((x) => x.classList.toggle('on', x === b)); $('#pv').src = preview(b.dataset.pv); });
  $('#infol').onchange = async (e) => {
    s.display.info_layout = e.target.value;
    try { await api('/api/settings', { method: 'PUT', json: s }); toast('Gespeichert'); } catch (err) { fail(err); }
  };
  $('#refresh').onclick = async () => {
    const b = $('#refresh'); b.disabled = true; b.textContent = 'Hole …';
    try { await api('/api/info/refresh', { method: 'POST' }); toast('Abgerufen'); routes.infos(); } catch (e) { fail(e); b.disabled = false; b.textContent = 'Jetzt abrufen'; }
  };
};

const infoPage = (o) => settingsPage({ back: '#/infos', backLabel: 'Infos', status: () => false, savedMsg: 'Gespeichert. Die Daten werden gleich geholt.', ...o });
const infoPages = {};

// Wetter: home, second place, model
infoPages.wetter = () => {
  let places = [], places2 = [];
  return infoPage({
    title: 'Wetter', status: (x) => x.key.startsWith('forecast'),
    intro: 'Die Kachel zeigt Tageshöchstwert, Regen, die nächsten Stunden und in einer Zeile das Wetter am zweiten Ort. Abruf stündlich über Open-Meteo, ohne Konto.',
    body: ({ s }) => {
      const w = s.info.weather;
      return `
      <section class="card"><h2>Zuhause</h2>
        <div class="small">${w.place ? `<b>${esc(w.place)}</b> <span class="muted">(${w.lat.toFixed(3)}, ${w.lon.toFixed(3)})</span>` : '<span class="muted">Kein Ort gewählt.</span>'}</div>
        <div class="row"><input type="text" id="place" class="grow" placeholder="Ort suchen, z. B. Karlsruhe"><button id="geo">Suchen</button></div>
        <div class="list small">${placeHits(places, 'data-place', 0, 'wählen')}</div>
      </section>
      <section class="card"><h2>Zweiter Ort</h2>
        <p class="small muted">Immer dabei, etwa die Großeltern. Geplante Reisen gehören unter <a href="#/infos/urlaube">Urlaube</a>.</p>
        <div class="small">${w.place2 ? `<b>${esc(w.place2)}</b> <button class="small" id="place2del">entfernen</button>` : '<span class="muted">keiner</span>'}</div>
        <div class="row"><input type="text" id="place2" class="grow" placeholder="Ort suchen"><button id="geo2">Suchen</button></div>
        <div class="list small">${placeHits(places2, 'data-place2', 0, 'wählen')}</div>
      </section>
      <section class="card">
        <label class="field">Wettermodell
          <select id="wmodel">
            <option value="dwd" ${w.model === 'dwd' ? 'selected' : ''}>Deutscher Wetterdienst (ICON-D2 / ICON-EU)</option>
            <option value="" ${w.model !== 'dwd' ? 'selected' : ''}>Automatisch (Open-Meteo wählt das Modell)</option>
          </select>
        </label>
        <p class="small muted">Außerhalb Europas wählt Open-Meteo das Modell.</p>
      </section>`;
    },
    wire: (ctx) => {
      const w = ctx.s.info.weather;
      const search = async (inp, set) => {
        const name = $(inp).value.trim(); if (!name) return;
        try { const hits = (await api('/api/info/geocode', { method: 'POST', json: { name } })).places; if (!hits.length) toast('Nichts gefunden'); set(hits); ctx.draw(); $(inp).value = name; } catch (e) { fail(e); }
      };
      $('#geo').onclick = () => search('#place', (h) => { places = h; });
      $('#geo2').onclick = () => search('#place2', (h) => { places2 = h; });
      onEnter('#place', () => $('#geo')); onEnter('#place2', () => $('#geo2'));
      $$('[data-place]').forEach((b) => b.onclick = () => { const p = places[b.dataset.j]; Object.assign(w, { place: placeName(p), lat: p.lat, lon: p.lon }); places = []; ctx.redraw(); });
      $$('[data-place2]').forEach((b) => b.onclick = () => { const p = places2[b.dataset.j]; Object.assign(w, { place2: placeName(p), lat2: p.lat, lon2: p.lon }); places2 = []; ctx.redraw(); });
      const d2 = $('#place2del'); if (d2) d2.onclick = () => { Object.assign(w, { place2: '', lat2: 0, lon2: 0 }); ctx.redraw(); };
      $('#wmodel').onchange = (e) => { w.model = e.target.value; ctx.touch(); };
    },
  });
};

// Urlaube: one list; the next one goes on the frame, "weekend" ones use the weekend plan
infoPages.urlaube = () => {
  const tripPlaces = {}, tripSki = {};
  const today = localDate(new Date());
  const card = (t, i) => {
    const past = (t.to || t.from) < today;
    return `
    <section class="card" ${past ? 'style="opacity:.6"' : ''}>
      <div class="spread"><h2>${esc(t.name || t.place.split(',')[0] || 'Urlaub')}</h2><button class="icon" data-tdel="${i}" aria-label="Entfernen">✕</button></div>
      <label class="field">Name auf dem Rahmen<input type="text" data-t="name" data-i="${i}" value="${esc(t.name)}" placeholder="z. B. Skiurlaub Sölden (sonst der Ort)"></label>
      <div class="row"><label class="field grow">von<input type="date" data-t="from" data-i="${i}" value="${esc(t.from)}"></label><label class="field grow">bis<input type="date" data-t="to" data-i="${i}" value="${esc(t.to)}"></label></div>
      <label class="switch"><span>Tage wie Wochenende<br><span class="small muted">Wochenend-Uhrzeiten im Zeitplan und Programm</span></span><input type="checkbox" data-tw="${i}" ${t.weekend !== false ? 'checked' : ''}></label>
      <div class="small">Ort fürs Wetter: ${t.place ? `<b>${esc(t.place)}</b> <button class="small" data-tpdel="${i}">entfernen</button>` : '<span class="muted">keiner</span>'}</div>
      <div class="row"><input type="text" class="grow" data-tpq="${i}" placeholder="Ort suchen, z. B. Sölden"><button data-tpgo="${i}">Suchen</button></div>
      <div class="list small">${placeHits(tripPlaces[i] || [], 'data-tppick', i, 'wählen')}</div>
      <div class="small">Skigebiete (bergfex):</div>
      <div class="list small">${(t.ski || []).length ? t.ski.map((r, j) => `<div class="spread"><b>${esc(r.name)}</b><button class="small" data-tsdel="${i}" data-j="${j}">entfernen</button></div>`).join('') : '<span class="muted">keins</span>'}</div>
      <div class="row"><input type="text" class="grow" data-tsq="${i}" placeholder="Skigebiet suchen, z. B. Sölden"><button data-tsgo="${i}">Suchen</button></div>
      <div class="list small">${skiHits(tripSki[i] || [], 'data-tspick', i)}</div>
    </section>`;
  };
  return infoPage({
    title: 'Urlaube', status: (x, { s }) => x.key.startsWith('trip-') || s.info.trips.some((t) => (t.ski || []).some((r) => x.label === 'Schneebericht · ' + r.name.split(' - ')[0].split(' / ')[0].trim())),
    intro: 'Der laufende oder nächste Urlaub steht mit Countdown, dem Wetter am Ziel (für den Anreisetag, sobald die 16-Tage-Vorhersage ihn erreicht) und dem Schneebericht seiner Skigebiete in der Wetterkachel.',
    body: ({ s }) => {
      const trips = s.info.trips;
      const idx = trips.map((t, i) => i);
      const coming = idx.filter((i) => (trips[i].to || trips[i].from) >= today);
      const past = idx.filter((i) => (trips[i].to || trips[i].from) < today);
      return `${coming.map((i) => card(trips[i], i)).join('')}
        <button id="tadd">＋ Urlaub</button>
        ${past.length ? `<details><summary class="small muted">Vorbei (${past.length})</summary><div class="stack" style="margin-top:10px">${past.map((i) => card(trips[i], i)).join('')}</div></details>` : ''}`;
    },
    wire: (ctx) => {
      const trips = ctx.s.info.trips;
      $('#tadd').onclick = () => { trips.push({ name: '', from: today, to: today, place: '', lat: 0, lon: 0, ski: [], weekend: true }); ctx.redraw(); };
      $$('[data-tdel]').forEach((b) => b.onclick = () => { if (confirm('Diesen Urlaub entfernen?')) { trips.splice(b.dataset.tdel, 1); for (const k of [tripPlaces, tripSki]) Object.keys(k).forEach((x) => delete k[x]); ctx.redraw(); } });
      $$('[data-t]').forEach((i) => i.onchange = () => {
        const t = trips[i.dataset.i];
        t[i.dataset.t] = i.value.trim();
        if (i.dataset.t === 'from' && (!t.to || t.to < t.from)) { t.to = t.from; $(`[data-t="to"][data-i="${i.dataset.i}"]`).value = t.to; }
        ctx.touch();
      });
      $$('[data-tw]').forEach((c) => c.onchange = () => { trips[c.dataset.tw].weekend = c.checked; ctx.touch(); });
      $$('[data-tpgo]').forEach((b) => b.onclick = async () => {
        const i = b.dataset.tpgo; const name = $(`[data-tpq="${i}"]`).value.trim(); if (!name) return;
        try { tripPlaces[i] = (await api('/api/info/geocode', { method: 'POST', json: { name } })).places; if (!tripPlaces[i].length) toast('Nichts gefunden'); ctx.draw(); $(`[data-tpq="${i}"]`).value = name; } catch (e) { fail(e); }
      });
      $$('[data-tsgo]').forEach((b) => b.onclick = async () => {
        const i = b.dataset.tsgo; const name = $(`[data-tsq="${i}"]`).value.trim(); if (!name) return;
        try { tripSki[i] = (await api('/api/info/ski-search', { method: 'POST', json: { name } })).resorts; if (!tripSki[i].length) toast('Kein Skigebiet dieses Namens bei bergfex'); ctx.draw(); $(`[data-tsq="${i}"]`).value = name; } catch (e) { fail(e); }
      });
      onEnter('[data-tpq]', (inp) => $(`[data-tpgo="${inp.dataset.tpq}"]`));
      onEnter('[data-tsq]', (inp) => $(`[data-tsgo="${inp.dataset.tsq}"]`));
      $$('[data-tppick]').forEach((b) => b.onclick = () => {
        const i = b.dataset.tppick; const p = tripPlaces[i][b.dataset.j];
        Object.assign(trips[i], { place: placeName(p), lat: p.lat, lon: p.lon }); delete tripPlaces[i]; ctx.redraw();
      });
      $$('[data-tpdel]').forEach((b) => b.onclick = () => { Object.assign(trips[b.dataset.tpdel], { place: '', lat: 0, lon: 0 }); ctx.redraw(); });
      $$('[data-tspick]').forEach((b) => b.onclick = () => {
        const i = b.dataset.tspick; const r = tripSki[i][b.dataset.j]; const t = trips[i];
        t.ski = t.ski || [];
        if (!t.ski.some((x) => x.url === r.url)) t.ski.push({ name: r.name, url: r.url });
        delete tripSki[i]; ctx.redraw();
      });
      $$('[data-tsdel]').forEach((b) => b.onclick = () => { trips[b.dataset.tsdel].ski.splice(b.dataset.j, 1); ctx.redraw(); });
    },
  });
};

// Skigebiete: the ones always shown
infoPages.ski = () => {
  let hits = [];
  return infoPage({
    title: 'Skigebiete', status: (x) => x.label.startsWith('Schneebericht'),
    intro: 'Aus dem Schneebericht bei bergfex: Schneehöhe Berg und Tal, Neuschnee, offene Lifte. Diese Gebiete stehen immer in der Wetterkachel; die eines Urlaubs trägst du beim Urlaub ein.',
    body: ({ s }) => `
      <section class="card">
        <div class="list small">${(s.info.ski || []).length ? s.info.ski.map((r, i) => `<div class="spread"><b>${esc(r.name)}</b><button class="small" data-skidel="${i}">entfernen</button></div>`).join('') : '<span class="muted">Noch keins.</span>'}</div>
        <div class="row"><input type="text" id="skiq" class="grow" placeholder="Skigebiet suchen, z. B. Feldberg"><button id="skigo">Suchen</button></div>
        <div class="list small">${skiHits(hits, 'data-skiadd', 0)}</div>
      </section>`,
    wire: (ctx) => {
      const info = ctx.s.info;
      $('#skigo').onclick = async () => {
        const name = $('#skiq').value.trim(); if (!name) return;
        try { hits = (await api('/api/info/ski-search', { method: 'POST', json: { name } })).resorts; if (!hits.length) toast('Kein Skigebiet dieses Namens bei bergfex'); ctx.draw(); $('#skiq').value = name; } catch (e) { fail(e); }
      };
      onEnter('#skiq', () => $('#skigo'));
      $$('[data-skiadd]').forEach((b) => b.onclick = () => {
        const r = hits[b.dataset.j];
        info.ski = info.ski || [];
        if (!info.ski.some((x) => x.url === r.url)) info.ski.push({ name: r.name, url: r.url });
        hits = []; ctx.redraw();
      });
      $$('[data-skidel]').forEach((b) => b.onclick = () => { info.ski.splice(b.dataset.skidel, 1); ctx.redraw(); });
    },
  });
};

// Kalender und Abfuhr
infoPages.kalender = () => infoPage({
  title: 'Kalender und Abfuhr', status: (x) => x.source === 'calendar',
  intro: 'Die Termine der Erwachsenen aus ihren Kalendern. Ein Abfuhrkalender wird erkannt und steht als Zeile „Morgen: Restmüll“ in der Wetterkachel, nicht unter den Terminen.',
  body: ({ s }) => `
    <section class="card">
      ${s.info.calendars.map((c, i) => `<div class="stack" style="gap:6px"><div class="row"><input type="text" data-c="name" data-i="${i}" value="${esc(c.name)}" placeholder="Name (sonst aus dem Kalender)" style="max-width:150px"><input type="url" class="grow" data-c="url" data-i="${i}" value="${esc(c.url)}" placeholder="https://calendar.google.com/calendar/ical/…/basic.ics"><button class="icon" data-cdel="${i}" aria-label="Entfernen">✕</button></div>
        <label class="switch small"><span>Mehrtägige Termine unter „Die nächsten Tage“<br><span class="muted">etwa Dienstreisen oder Klassenfahrten, damit sie niemand vergisst</span></span><input type="checkbox" data-cm="${i}" ${c.multiday !== false ? 'checked' : ''}></label>
        <div class="row"><button data-ctest="${i}">Verbindung testen</button><span class="small muted grow" id="ctest${i}"></span></div></div>`).join('')}
      <button id="cadd">＋ Kalender</button>
      <p class="small muted">Google Kalender: Einstellungen des Kalenders › „Kalender integrieren“ › <b>Privatadresse im iCal-Format</b> kopieren. Die Adresse ist geheim wie ein Passwort und bleibt auf diesem Server.</p>
    </section>
    <section class="card"><h2>Abfuhrkalender nach Adresse</h2>
      <div class="row"><select id="wprov"></select><select id="wtown"><option value="">Ort …</option></select></div>
      <div class="row"><select id="wstreet" class="grow" disabled><option value="">Straße …</option></select><input type="text" id="wnr" placeholder="Nr." style="max-width:80px"><button id="wgo" disabled>Suchen</button></div>
      <span class="small muted" id="wout"></span>
      <p class="small muted">Für Landkreise, die ihre Abfuhrtermine als Kalender-Abo je Adresse anbieten.</p>
    </section>`,
  wire: (ctx) => {
    const info = ctx.s.info;
    $$('[data-c]').forEach((i) => i.onchange = () => { info.calendars[i.dataset.i][i.dataset.c] = i.value.trim(); ctx.touch(); });
    $$('[data-cdel]').forEach((b) => b.onclick = () => { info.calendars.splice(b.dataset.cdel, 1); ctx.redraw(); });
    $$('[data-cm]').forEach((i) => i.onchange = () => { info.calendars[i.dataset.cm].multiday = i.checked; ctx.touch(); });
    $('#cadd').onclick = () => { info.calendars.push({ name: '', url: '', multiday: true }); ctx.redraw(); };
    $$('[data-ctest]').forEach((b) => b.onclick = async () => {
      const c = info.calendars[b.dataset.ctest]; const out = $('#ctest' + b.dataset.ctest);
      if (!c.url.trim()) { out.textContent = 'Adresse fehlt'; out.style.color = 'var(--red)'; return; }
      b.disabled = true; out.textContent = 'Hole …'; out.style.color = '';
      try { const r = await api('/api/info/calendar-test', { method: 'POST', json: { url: c.url } }); out.textContent = r.message; out.style.color = r.ok ? 'var(--green)' : 'var(--red)'; } catch (e) { out.textContent = e.message; out.style.color = 'var(--red)'; }
      b.disabled = false;
    });
    // provider → town → street + number → iCal link as a new calendar
    const prov = $('#wprov'), town = $('#wtown'), street = $('#wstreet'), nr = $('#wnr'), go = $('#wgo'), out = $('#wout');
    const say = (t, bad) => { out.textContent = t; out.style.color = bad ? 'var(--red)' : ''; };
    const fill = (sel, items, first) => { sel.innerHTML = `<option value="">${first}</option>` + items.map((i) => `<option value="${esc(i)}">${esc(i)}</option>`).join(''); };
    (async () => {
      try {
        const p = await api('/api/info/waste-providers');
        prov.innerHTML = p.providers.map((x) => `<option value="${esc(x.id)}">${esc(x.name)}</option>`).join('');
        const t = await api('/api/info/waste-towns', { method: 'POST', json: { provider: prov.value } });
        fill(town, t.items, 'Ort …');
      } catch (e) { say(e.message, true); }
    })();
    town.onchange = async () => {
      street.disabled = true; go.disabled = true; fill(street, [], 'Straße …');
      if (!town.value) return;
      say('Hole Straßen …');
      try {
        const r = await api('/api/info/waste-streets', { method: 'POST', json: { provider: prov.value, town: town.value } });
        fill(street, r.items, 'Straße …'); street.disabled = false; say('');
      } catch (e) { say(e.message, true); }
    };
    street.onchange = () => { go.disabled = !street.value; };
    go.onclick = async () => {
      if (!nr.value.trim()) { say('Hausnummer fehlt', true); return; }
      go.disabled = true; say('Suche …');
      try {
        const r = await api('/api/info/waste-feed', { method: 'POST', json: { provider: prov.value, town: town.value, street: street.value, number: nr.value } });
        if (!info.calendars.some((c) => c.url === r.url)) info.calendars.push({ name: 'Abfuhrtermine', url: r.url, multiday: false });
        ctx.redraw();
        toast('Abfuhrkalender eingetragen. Oben speichern, dann wird er geholt.');
      } catch (e) { say(e.message, true); go.disabled = false; }
    };
  },
});

// Schule: WebUntis per child
infoPages.schule = () => {
  const schools = {}; // kid index → school search hits
  const kidCard = (k, i) => `
    <section class="card" data-kid="${i}">
      <div class="spread"><h2>${esc(k.name || 'Kind')}</h2><button class="icon" data-kdel="${i}" aria-label="Entfernen">✕</button></div>
      <label class="field">Name auf dem Rahmen<input type="text" data-k="name" data-i="${i}" value="${esc(k.name)}" placeholder="z. B. Mia"></label>
      <div class="row"><input type="text" class="grow" data-ksearch="${i}" placeholder="Schule suchen, z. B. Gymnasium Stutensee"><button data-kfind="${i}">Suchen</button></div>
      <div class="list small">${(schools[i] || []).map((sc, j) => `<button class="spread hit" data-kpick="${i}" data-j="${j}"><span>${esc(sc.name)}<span class="muted"> · ${esc(sc.address)}</span></span><span class="muted">wählen</span></button>`).join('')}</div>
      <div class="row"><label class="field grow">Schule<input type="text" data-k="school" data-i="${i}" value="${esc(k.school)}" placeholder="Name oder Anmeldename der Schule"></label>
        <label class="field grow">WebUntis-Server <span class="muted">(wird ermittelt)</span><input type="text" data-k="server" data-i="${i}" value="${esc(k.server)}" placeholder="leer lassen"></label></div>
      <div class="row"><label class="field grow">Benutzername<input type="text" data-k="user" data-i="${i}" value="${esc(k.user)}" autocomplete="off"></label>
        <label class="field grow">Passwort<input type="password" data-k="password" data-i="${i}" value="${esc(k.password)}" autocomplete="new-password"></label></div>
      <details><summary class="small muted">Elternzugang: wessen Stundenplan?</summary>
        <div class="row"><label class="field grow">Typ<select data-k="element_type" data-i="${i}">${[[0, 'Eigener Plan des Zugangs'], [5, 'Schüler/in (Id)'], [1, 'Klasse (Id)']].map(([v, l]) => `<option value="${v}" ${Number(k.element_type) === v ? 'selected' : ''}>${l}</option>`).join('')}</select></label>
          <label class="field grow">Id<input type="number" data-k="element_id" data-i="${i}" value="${k.element_id || ''}"></label></div>
        <p class="small muted">Die Id steht in WebUntis in der Adresszeile, wenn man den Stundenplan des Kindes öffnet (…elementId=1234).</p></details>
      <div class="row"><button data-ktest="${i}">Verbindung testen</button><span class="small muted grow" id="ktest${i}"></span></div>
    </section>`;
  return infoPage({
    title: 'Schule', status: (x) => x.source === 'untis',
    intro: 'Stundenplan, Vertretungen und Hausaufgaben je Kind aus WebUntis. Schule reicht: Server und Anmeldename ermittelt rahmen beim Testen und Speichern selbst.',
    body: ({ s }) => `
      <label class="field" style="flex-direction:row;align-items:center;gap:8px">Abruf um<input type="time" id="ftime" value="${esc(s.info.untis.fetch_time)}"></label>
      ${s.info.untis.kids.map(kidCard).join('')}
      <button id="kadd">＋ Kind</button>`,
    wire: (ctx) => {
      const u = ctx.s.info.untis;
      $('#ftime').onchange = (e) => { u.fetch_time = e.target.value; ctx.touch(); };
      $$('[data-k]').forEach((i) => i.onchange = () => {
        const k = u.kids[i.dataset.i];
        k[i.dataset.k] = i.dataset.k.startsWith('element') ? Number(i.value || 0) : (i.dataset.k === 'password' ? i.value : i.value.trim());
        ctx.touch();
        if (i.dataset.k === 'name') $('h2', i.closest('[data-kid]')).textContent = k.name || 'Kind';
      });
      $$('[data-kdel]').forEach((b) => b.onclick = () => { if (confirm('Dieses Kind entfernen?')) { u.kids.splice(b.dataset.kdel, 1); ctx.redraw(); } });
      $('#kadd').onclick = () => {
        const last = u.kids[u.kids.length - 1] || { server: '', school: '' }; // siblings: same school
        u.kids.push({ name: '', server: last.server, school: last.school, user: '', password: '', element_type: 0, element_id: 0 }); ctx.redraw();
      };
      $$('[data-kfind]').forEach((b) => b.onclick = async () => {
        const i = b.dataset.kfind; const name = $(`[data-ksearch="${i}"]`).value.trim(); if (!name) return;
        b.disabled = true;
        try { schools[i] = (await api('/api/info/untis-schools', { method: 'POST', json: { name } })).schools; if (!schools[i].length) toast('Keine Schule gefunden'); ctx.draw(); $(`[data-ksearch="${i}"]`).value = name; } catch (e) { fail(e); b.disabled = false; }
      });
      onEnter('[data-ksearch]', (inp) => $(`[data-kfind="${inp.dataset.ksearch}"]`));
      $$('[data-kpick]').forEach((b) => b.onclick = () => {
        const sc = schools[b.dataset.kpick][b.dataset.j]; const k = u.kids[b.dataset.kpick];
        k.server = sc.server; k.school = sc.login_name; delete schools[b.dataset.kpick]; ctx.redraw();
      });
      $$('[data-ktest]').forEach((b) => b.onclick = async () => {
        const out = $(`#ktest${b.dataset.ktest}`); out.textContent = 'Prüfe …'; b.disabled = true;
        try { const r = await api('/api/info/untis-test', { method: 'POST', json: { kid: u.kids[b.dataset.ktest] } }); out.textContent = r.message; out.style.color = r.ok ? 'var(--green)' : 'var(--red)'; } catch (e) { out.textContent = e.message; out.style.color = 'var(--red)'; }
        b.disabled = false;
      });
    },
  });
};

// -- Anmelden und Zugang ------------------------------------------------------------
// At home (WLAN) one household password; from outside (Tailscale, HTTPS) passkeys only,
// set up with a one-time code that a phone at home creates under Einstellungen › Zugang.

function needLogin() {
  if (location.hash.startsWith('#/anmelden')) return;
  sessionStorage.setItem('rahmen.back', location.hash || '#/jetzt');
  location.hash = '#/anmelden';
}
function afterLogin() {
  const back = sessionStorage.getItem('rahmen.back');
  sessionStorage.removeItem('rahmen.back');
  location.hash = back && !back.startsWith('#/anmelden') ? back : '#/jetzt';
}

const b64u = {
  enc: (buf) => btoa(String.fromCharCode(...new Uint8Array(buf))).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, ''),
  dec: (s) => Uint8Array.from(atob(s.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - s.length % 4) % 4)), (c) => c.charCodeAt(0)),
};
const deviceName = () => /iPhone/.test(navigator.userAgent) ? 'iPhone' : /iPad/.test(navigator.userAgent) ? 'iPad' : /Android/.test(navigator.userAgent) ? 'Android-Handy' : 'Computer';

async function passkeyRegister(code, name) {
  const o = await api('/api/auth/passkey/register-options', { method: 'POST', json: { code, name } });
  o.challenge = b64u.dec(o.challenge);
  o.user.id = b64u.dec(o.user.id);
  o.excludeCredentials = o.excludeCredentials.map((c) => ({ ...c, id: b64u.dec(c.id) }));
  const cred = await navigator.credentials.create({ publicKey: o });
  const r = cred.response;
  await api('/api/auth/passkey/register', { method: 'POST', json: {
    code, name, id: b64u.enc(cred.rawId), client_data: b64u.enc(r.clientDataJSON),
    auth_data: b64u.enc(r.getAuthenticatorData()), public_key: b64u.enc(r.getPublicKey()), alg: r.getPublicKeyAlgorithm(),
  } });
}
async function passkeyLogin() {
  const o = await api('/api/auth/passkey/login-options', { method: 'POST' });
  o.challenge = b64u.dec(o.challenge);
  const cred = await navigator.credentials.get({ publicKey: o });
  const r = cred.response;
  await api('/api/auth/passkey/login', { method: 'POST', json: {
    id: b64u.enc(cred.rawId), client_data: b64u.enc(r.clientDataJSON), auth_data: b64u.enc(r.authenticatorData), signature: b64u.enc(r.signature),
  } });
}
// the browser's own messages when the passkey dialog is closed are not helpful
const passkeyError = (e) => e.name === 'NotAllowedError' ? 'Abgebrochen.' : e.name === 'InvalidStateError' ? 'Auf diesem Gerät gibt es schon einen Passkey für den Rahmen.' : (e.message || String(e));

routes.anmelden = async (_, params) => {
  const a = await api('/api/auth');
  if (a.signed_in) return afterLogin();
  const shared = params.get('geteilt') ? '<div class="warn">Das geteilte Bild ist nicht angekommen, weil du nicht angemeldet warst. Bitte nach dem Anmelden noch einmal teilen.</div>' : '';
  const head = `<div class="login stack"><div style="text-align:center"><img src="/icon.svg" width="72" height="72" alt=""><h1>Bilderrahmen</h1></div>${shared}`;
  const code = params.get('code') || '';
  if (a.lan && a.setup) {
    view.innerHTML = `${head}<section class="card stack">
      <b>Willkommen! Lege zuerst ein Passwort fest.</b>
      <p class="small muted">Alle im Haushalt melden sich im WLAN damit an. Mehr braucht es nicht; nur wer den Rahmen später über Tailscale auch von unterwegs öffnen will, richtet dafür zusätzlich einen Passkey ein.</p>
      <label class="field">Passwort (mindestens 8 Zeichen)<input type="password" id="pw1" autocomplete="new-password"></label>
      <label class="field">Noch einmal<input type="password" id="pw2" autocomplete="new-password"></label>
      <button class="primary big" id="go">Festlegen und anmelden</button></section></div>`;
    $('#go').onclick = async () => {
      if ($('#pw1').value !== $('#pw2').value) return toast('Die beiden Eingaben sind verschieden.');
      try { await api('/api/auth/setup', { method: 'POST', json: { password: $('#pw1').value } }); toast('Passwort festgelegt'); afterLogin(); } catch (e) { fail(e); }
    };
    onEnter('#pw2', () => $('#go'));
  } else if (a.lan) {
    view.innerHTML = `${head}<section class="card stack">
      <label class="field">Passwort<input type="password" id="pw" autocomplete="current-password" autofocus></label>
      <button class="primary big" id="go">Anmelden</button>
      <p class="small muted">Das Passwort hat festgelegt, wer den Rahmen eingerichtet hat. Du bleibst auf diesem Gerät angemeldet.</p></section></div>`;
    $('#go').onclick = async () => {
      try { await api('/api/auth/login', { method: 'POST', json: { password: $('#pw').value } }); afterLogin(); } catch (e) { fail(e); $('#pw').select(); }
    };
    onEnter('#pw', () => $('#go'));
    $('#pw').focus();
  } else if (a.https && window.PublicKeyCredential) {
    view.innerHTML = `${head}<section class="card stack">
      <button class="primary big" id="pk">Mit Passkey anmelden</button>
      <p class="small muted">Von unterwegs meldest du dich mit dem Passkey dieses Geräts an (Fingerabdruck, Gesicht oder Displaysperre).</p></section>
      <section class="card stack"><b>Neues Gerät einrichten</b>
      <p class="small muted">Zu Hause im WLAN unter Einstellungen › Zugang einen Code holen, dann hier eingeben.</p>
      <label class="field">Code<input type="text" id="code" inputmode="numeric" autocomplete="one-time-code" value="${esc(code)}" placeholder="1234 5678"></label>
      <label class="field">Name dieses Geräts<input type="text" id="pkname" value="${esc(deviceName())}"></label>
      <button class="btn big" id="reg">Passkey anlegen</button></section></div>`;
    $('#pk').onclick = async () => { try { await passkeyLogin(); afterLogin(); } catch (e) { toast(passkeyError(e), 5000); } };
    $('#reg').onclick = async () => {
      try { await passkeyRegister($('#code').value, $('#pkname').value); toast('Passkey angelegt'); afterLogin(); } catch (e) { toast(passkeyError(e), 6000); }
    };
    if (code) $('#reg').classList.add('primary');
  } else {
    view.innerHTML = a.lan_url
      ? `${head}<div class="warn">Du bist über Tailscale hier, nicht über das WLAN (auf diesem Gerät läuft Tailscale und leitet den Namen dorthin). Über Tailscale geht nur ein Passkey.</div><a class="btn big primary" href="${esc(a.lan_url)}/">Im WLAN öffnen: ${esc(a.lan_url.replace(/^http:\/\//, ''))}</a></div>`
      : `${head}<div class="warn">Von hier aus geht keine Anmeldung. Öffne den Bilderrahmen zu Hause im WLAN (oder, falls eingerichtet, über die HTTPS-Adresse von Tailscale).</div></div>`;
  }
};

routes.zugang = async () => {
  const [a, z] = await Promise.all([api('/api/auth'), api('/api/auth/access')]);
  const keys = z.passkeys.map((k) => `<div class="spread" style="padding:8px 0;border-top:1px solid var(--line)">
      <span><b>${esc(k.name)}</b>${k.this ? ' <span class="pill">dieses Gerät</span>' : ''}<br>
      <span class="small muted">eingerichtet ${fmtDay(k.created_at)}${k.last_used ? ` · zuletzt ${ago(k.last_used)}` : ''}</span></span>
      <button class="btn" data-del="${k.id}">Entfernen</button></div>`).join('');
  view.innerHTML = `<div class="spread"><a class="btn" href="#/einstellungen">‹ Einstellungen</a></div>
    <h1>Zugang</h1>
    <p class="small muted">Zu Hause im WLAN meldet ihr euch mit dem gemeinsamen Passwort an. Das reicht für alles im Haus.</p>
    <section class="card stack"><b>Von unterwegs (freiwillig)</b>
      <p class="small muted">Nur wenn der Rahmen über Tailscale erreichbar ist: dann kommt ihr mit einem Passkey auch von unterwegs hinein, und Android bietet „Teilen → Bilderrahmen“ an. Ohne Tailscale funktioniert alles andere genauso.</p>
      ${keys || '<p class="small muted">Noch keiner eingerichtet.</p>'}
      ${a.lan ? '<button class="primary" id="newcode">Gerät für unterwegs einrichten</button><div id="codebox"></div>' : '<p class="small muted">Neue Passkeys richtet ihr zu Hause im WLAN ein.</p>'}
    </section>
    ${a.lan ? `<section class="card stack"><b>Passwort ändern</b>
      <label class="field">Bisheriges Passwort<input type="password" id="old" autocomplete="current-password"></label>
      <label class="field">Neues Passwort (mindestens 8 Zeichen)<input type="password" id="new" autocomplete="new-password"></label>
      <button class="btn" id="chpw">Ändern</button>
      <p class="small muted">Alle anderen Geräte, die mit dem Passwort angemeldet sind (gerade ${z.password_sessions}), müssen sich danach neu anmelden.</p></section>` : ''}
    <button class="btn big" id="logout">Auf diesem Gerät abmelden</button>`;
  $$('[data-del]').forEach((b) => b.onclick = async () => {
    if (!confirm('Diesen Passkey entfernen? Das Gerät kommt dann von unterwegs nicht mehr hinein.')) return;
    try { await api(`/api/auth/passkeys/${b.dataset.del}`, { method: 'DELETE' }); toast('Entfernt'); route(); } catch (e) { fail(e); }
  });
  if ($('#newcode')) $('#newcode').onclick = async () => {
    try {
      const c = await api('/api/auth/code', { method: 'POST' });
      $('#codebox').innerHTML = `<div class="hint stack">
        <div class="code">${esc(c.code)}</div>
        <div class="small">Gilt ${c.minutes} Minuten und nur einmal.</div>
        ${c.url ? `<div class="qr">${c.qr}</div>
          <div class="small">Mit dem Gerät, das den Passkey bekommen soll: Tailscale einschalten, dann den QR-Code scannen oder <a href="${esc(c.url)}">diesen Link</a> öffnen. Dort „Passkey anlegen“ tippen.</div>`
        : '<div class="small">Auf dem Gerät mit Tailscale die HTTPS-Adresse des Rahmens öffnen (…ts.net) und dort den Code eingeben. Der Server kennt noch keine Tailscale-Adresse: Tailscale ist hier aus oder nicht installiert. Ohne Tailscale braucht es keinen Passkey.</div>'}
      </div>`;
    } catch (e) { fail(e); }
  };
  if ($('#chpw')) $('#chpw').onclick = async () => {
    try { const r = await api('/api/auth/password', { method: 'POST', json: { old: $('#old').value, new: $('#new').value } }); toast(`Passwort geändert${r.signed_out ? `, ${r.signed_out} andere abgemeldet` : ''}`); route(); } catch (e) { fail(e); }
  };
  $('#logout').onclick = async () => { await api('/api/auth/logout', { method: 'POST' }); location.hash = '#/anmelden'; };
};

// last: every route above must exist before the first one runs (a direct link to #/infos)
if ('serviceWorker' in navigator && window.isSecureContext) navigator.serviceWorker.register('/sw.js').catch(() => {});
route();
