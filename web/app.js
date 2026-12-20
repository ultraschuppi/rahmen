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
uploadInput.addEventListener('change', async () => {
  const files = [...uploadInput.files];
  if (!files.length) return;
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
});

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
  const tab = { bild: 'bilder', ausschnitte: 'bilder', rahmen: 'zeitplan', protokoll: 'zeitplan' }[name] || name;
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
    ${s.paused ? '<div class="warn">Der Wechsel ist pausiert. Das Bild bleibt, bis du ihn im Zeitplan wieder einschaltest.</div>' : ''}
    ${s.test_pattern ? '<div class="warn">Der Rahmen bekommt gerade das Testbild. Ausschalten unter Zeitplan › Rahmen.</div>' : ''}
    <section class="card" style="align-items:center">
      <div class="spread" style="align-self:stretch"><b class="small">Jetzt auf dem Rahmen</b><span class="small muted">${shownSince}</span></div>
      <div class="frame ${portrait ? 'portrait' : 'landscape'}">${curImg}</div>
      <p class="small muted" style="text-align:center">So etwa sieht er aus: gerechnet mit den echten Tintenfarben.</p>
    </section>
    ${nextCard}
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
  if (!p.days.length) html += '<div class="hint">Keine Termine. Lege im Zeitplan Uhrzeiten an.</div>';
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

// -- Zeitplan ---------------------------------------------------------------------
routes.zeitplan = async () => {
  const data = await api('/api/settings');
  const s = data.settings;
  let dirty = false;

  const slotRows = (which) => s.schedule[which].map((sl, i) => `
    <div class="row"><input type="time" value="${sl.time}" data-w="${which}" data-i="${i}">
      <span class="grow"></span><button class="icon" data-del="${which}" data-i="${i}" aria-label="Entfernen">✕</button></div>`).join('');

  const est = () => {
    const per = s.schedule.weekday.length * 5 + s.schedule.weekend.length * 2;
    const pd = per / 7 * 1.15 + 0.5;
    return { per, weeks: 90 / pd / 7 };
  };

  const render = () => {
    const e = est();
    view.innerHTML = `
      <div class="spread"><h1>Zeitplan</h1><button class="primary" id="save" ${dirty ? '' : 'disabled'}>Speichern</button></div>
      <section class="card tight">
        <div class="spread"><b>${e.per} Wechsel pro Woche</b><span class="muted">≈ ${e.weeks.toFixed(e.weeks < 10 ? 1 : 0)} Wochen Akku</span></div>
        <div class="bar"><span style="width:${Math.min(100, e.weeks / 8 * 100)}%"></span></div>
        <p class="small muted">Jedes Aufwachen kostet gut 1 % Akku, egal wie viel sich ändert.</p>
      </section>
      <section class="card"><h2>Werktags</h2>${slotRows('weekday')}<button data-add="weekday">＋ Uhrzeit</button></section>
      <section class="card"><h2>Wochenende</h2>${slotRows('weekend')}<button data-add="weekend">＋ Uhrzeit</button></section>
      <section class="card">
        <label class="switch"><span>Feiertage wie Wochenende</span><input type="checkbox" id="hol" ${s.schedule.holidays_as_weekend ? 'checked' : ''}></label>
        <label class="field">Bundesland<select id="state">${data.states.map((x) => `<option value="${x.id}" ${x.id === s.schedule.state ? 'selected' : ''}>${x.label}</option>`).join('')}</select></label>
      </section>
      <section class="card"><h2>Urlaub</h2><p class="small muted">Tage im Urlaub laufen wie Wochenende.</p>
        ${s.schedule.vacations.map((v, i) => `<div class="row"><input type="date" value="${v.from}" data-vf="${i}"><span>–</span><input type="date" value="${v.to}" data-vt="${i}"><button class="icon" data-vdel="${i}" aria-label="Entfernen">✕</button></div>`).join('')}
        <button id="vadd">＋ Zeitraum</button></section>
      <section class="card">
        <label class="switch"><span>Wechsel pausieren<br><span class="small muted">Das aktuelle Bild bleibt. Der Rahmen wacht nur einmal am Tag kurz auf.</span></span><input type="checkbox" id="pause" ${s.schedule.paused ? 'checked' : ''}></label>
      </section>
      <section class="card tight list">
        <a href="#/rahmen" class="spread" style="text-decoration:none;color:inherit"><span>Rahmen, Ausrichtung & App</span><span class="muted">›</span></a>
        <a href="#/infos" class="spread" style="text-decoration:none;color:inherit"><span>Informationen: Untis, Kalender, Wetter, Urlaube</span><span class="muted">›</span></a>
        <a href="#/protokoll" class="spread" style="text-decoration:none;color:inherit"><span>Protokoll</span><span class="muted">›</span></a>
      </section>
      <section class="card tight stack">
        <label class="field">Wer bist du? (steht bei deinen Bildern)<input type="text" id="who" value="${esc(localStorage.getItem('rahmen.who') || '')}" placeholder="z. B. Anna"></label>
      </section>`;
    const touch = () => { dirty = true; $('#save').disabled = false; };
    $$('input[type=time]').forEach((i) => i.onchange = () => { s.schedule[i.dataset.w][i.dataset.i].time = i.value; touch(); });
    $$('[data-del]').forEach((b) => b.onclick = () => { s.schedule[b.dataset.del].splice(b.dataset.i, 1); dirty = true; render(); });
    $$('[data-add]').forEach((b) => b.onclick = () => {
      const list = s.schedule[b.dataset.add];
      const last = list.length ? list[list.length - 1].time : '07:00';
      const h = Math.min(22, Number(last.split(':')[0]) + 4);
      list.push({ time: `${String(h).padStart(2, '0')}:00`, info: false }); dirty = true; render();
    });
    $('#hol').onchange = (e) => { s.schedule.holidays_as_weekend = e.target.checked; touch(); };
    $('#state').onchange = (e) => { s.schedule.state = e.target.value; touch(); };
    $('#pause').onchange = (e) => { s.schedule.paused = e.target.checked; touch(); };
    $$('[data-vf]').forEach((i) => i.onchange = () => { s.schedule.vacations[i.dataset.vf].from = i.value; touch(); });
    $$('[data-vt]').forEach((i) => i.onchange = () => { s.schedule.vacations[i.dataset.vt].to = i.value; touch(); });
    $$('[data-vdel]').forEach((b) => b.onclick = () => { s.schedule.vacations.splice(b.dataset.vdel, 1); dirty = true; render(); });
    $('#vadd').onclick = () => { const t = localDate(new Date()); s.schedule.vacations.push({ from: t, to: t, name: '' }); dirty = true; render(); };
    $('#who').onchange = (e) => { localStorage.setItem('rahmen.who', e.target.value.trim()); toast('Gemerkt'); };
    $('#save').onclick = async () => {
      try { await api('/api/settings', { method: 'PUT', json: s }); dirty = false; toast('Gespeichert. Gilt ab dem nächsten Aufwachen.'); render(); } catch (e) { fail(e); }
    };
  };
  render();
};

// -- Rahmen -----------------------------------------------------------------------
routes.rahmen = async () => {
  const [st, data] = await Promise.all([api('/api/state'), api('/api/settings')]);
  const s = data.settings;
  const panel = st.panel;
  let html = `<div class="spread"><a href="#/zeitplan" class="btn">‹ Zeitplan</a></div><h1>Rahmen</h1>`;
  for (const d of st.pending) {
    html += `<div class="warn stack"><div><b>Ein Rahmen meldet sich</b><br><span class="small">${esc(d.device_id)} · ${esc(d.mac || '')}</span></div><button class="primary" data-approve="${esc(d.device_id)}">Verbinden</button></div>`;
  }
  if (panel) {
    const d = panel.device;
    html += `<section class="card"><div class="spread"><h2>${esc(d.name || d.device_id)}</h2>${panel.battery != null ? `<span class="pill">${batteryIcon(panel.battery)} ${Math.round(panel.battery)} %${panel.charging ? ' · lädt' : ''}</span>` : ''}</div>
      <div class="small muted">Zuletzt gemeldet ${d.last_seen ? ago(d.last_seen) : '–'}${d.next_wake ? ` · nächstes Aufwachen ${when(d.next_wake)}` : ''}<br>${esc(d.ip || '')} · App ${esc(d.fw_version || '?')} · ${esc(d.mac || '')}</div>
      ${panel.missed_wake ? `<div class="warn">Zur geplanten Weckzeit ${when(d.next_wake)} hat sich der Rahmen nicht gemeldet. Prüfe WLAN und Strom von Rahmen und Server; ein kurzer Druck auf die Taste am Rahmen weckt ihn.</div>` : ``}
      <div class="row"><button id="rename">Umbenennen</button><button class="danger" data-forget="${esc(d.device_id)}">Entfernen</button></div></section>`;
  }
  html += `<section class="card"><h2>Ausrichtung</h2>
      <label class="field">So hängt der Rahmen<select id="mount">${data.mounts.map((m) => `<option value="${m.id}" ${m.id === s.display.mount ? 'selected' : ''}>${m.label}</option>`).join('')}</select></label>
      <label class="switch"><span>Testbild senden<br><span class="small muted">Der Pfeil muss an der Wand nach oben zeigen.</span></span><input type="checkbox" id="test" ${s.display.test_pattern ? 'checked' : ''}></label>
      ${s.display.test_pattern ? `<div class="frame ${s.display.mount.startsWith('portrait') ? 'portrait' : 'landscape'}"><img src="/test-pattern?t=${Date.now()}" alt="Testbild"></div>` : ''}
    </section>
    <section class="card"><h2>Darstellung</h2>
      <label class="field">Informationen neben dem Bild<select id="infol">${[['auto', 'Automatisch: die Spalte, wenn es etwas zu zeigen gibt, sonst nur das Bild mit dem Wetter'], ['none', 'Nie, nur das Bild'], ['quarter', 'Immer die Spalte']].map(([k, l]) => `<option value="${k}" ${k === (['none', 'quarter'].includes(s.display.info_layout) ? s.display.info_layout : 'auto') ? 'selected' : ''}>${l}</option>`).join('')}</select></label>
      <p class="small muted">Die Quellen (Untis, Kalender, Wetter) stehen unter Zeitplan › Informationen. Nur für quer hängende Rahmen.</p>
      <label class="field">Rand um ganze Bilder<select id="bg"><option value="white" ${s.display.background === 'white' ? 'selected' : ''}>Weiß</option><option value="black" ${s.display.background === 'black' ? 'selected' : ''}>Schwarz</option></select></label>
      <label class="field">Automatisch zuschneiden, solange höchstens <b id="limv">${Math.round(s.display.auto_crop_limit * 100)} %</b> fehlen<input type="range" id="lim" min="0" max="60" value="${Math.round(s.display.auto_crop_limit * 100)}"></label>
      <details><summary class="small">Farben feinstellen</summary><div class="stack" style="margin-top:10px">
        ${[['saturation', 'Sättigung', 0.5, 2.5], ['contrast', 'Kontrast', 0.5, 2], ['exposure', 'Helligkeit', 0.6, 1.6], ['scurve', 'S-Kurve', 0, 1], ['sharpen', 'Schärfe', 0, 2]]
          .map(([k, l, a, b]) => `<label class="field">${l} <b data-tv="${k}">${s.tone[k].toFixed(2)}</b><input type="range" data-tone="${k}" min="${a}" max="${b}" step="0.05" value="${s.tone[k]}"></label>`).join('')}
        <label class="switch"><span>Rastern (Dithering)</span><input type="checkbox" id="dither" ${s.tone.dither !== 'none' ? 'checked' : ''}></label>
      </div></details>
      <button class="primary" id="save" disabled>Speichern</button>
    </section>
    <section class="card"><h2>Rahmen-App</h2>
      ${st.package ? `<p>Bereit: <b>${esc(st.package.package_id)}</b> Version ${esc(st.package.version)}</p>` : '<p class="muted">Noch keine App hochgeladen.</p>'}
      ${st.server_url ? `<p class="small">Im Rahmen unter <i>Inhaltsquelle › Benutzerdefiniert</i> eintragen:<br><code>${esc(st.server_url)}/install</code></p>` : ''}
      <p class="small muted">Diese Adresse darf sich später nicht mehr ändern, sonst verliert der Rahmen seine Verbindung. Am besten bekommt der Server im Router eine feste IP.</p>
      <label class="btn">.wgt hochladen<input type="file" id="wgt" accept=".wgt" hidden></label>
    </section>
    ${st.server_url ? `<p class="small muted">Diese App: <code>${esc(st.server_url)}</code></p>` : ''}`;
  view.innerHTML = html;

  const save = $('#save');
  const touch = () => { save.disabled = false; };
  $('#mount').onchange = (e) => { s.display.mount = e.target.value; touch(); };
  $('#bg').onchange = (e) => { s.display.background = e.target.value; touch(); };
  $('#infol').onchange = (e) => { s.display.info_layout = e.target.value; touch(); };
  $('#lim').oninput = (e) => { s.display.auto_crop_limit = e.target.value / 100; $('#limv').textContent = e.target.value + ' %'; touch(); };
  $$('[data-tone]').forEach((r) => r.oninput = () => { s.tone[r.dataset.tone] = Number(r.value); $(`[data-tv=${r.dataset.tone}]`).textContent = Number(r.value).toFixed(2); touch(); });
  $('#dither').onchange = (e) => { s.tone.dither = e.target.checked ? 'floyd' : 'none'; touch(); };
  $('#test').onchange = async (e) => { s.display.test_pattern = e.target.checked; await api('/api/settings', { method: 'PUT', json: s }); routes.rahmen(); };
  save.onclick = async () => { try { await api('/api/settings', { method: 'PUT', json: s }); toast('Gespeichert. Die Bilder werden neu berechnet.'); routes.rahmen(); } catch (e) { fail(e); } };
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
  $('#wgt').onchange = async (e) => {
    const f = e.target.files[0]; if (!f) return;
    const fd = new FormData(); fd.append('wgt', f, f.name);
    try { const r = await api('/api/package', { method: 'POST', body: fd }); toast(`App ${r.version} bereit. Der Rahmen holt sie beim nächsten Aufwachen.`); routes.rahmen(); } catch (err) { fail(err); }
  };
};

// -- Protokoll --------------------------------------------------------------------
routes.protokoll = async () => {
  const { events } = await api('/api/log');
  view.innerHTML = `<div class="spread"><a href="#/zeitplan" class="btn">‹ Zeitplan</a></div><h1>Protokoll</h1>
    <section class="card tight list small">${events.map((e) => `<div><span class="muted">${when(e.at)}</span>${e.level !== 'info' ? ` <span class="badge">${esc(e.level)}</span>` : ''}<br>${esc(e.msg)}</div>`).join('') || '<div class="muted">Leer.</div>'}</section>`;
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

// -- Informationen (Wetter, Kalender, Untis) ---------------------------------------
routes.infos = async () => {
  const [data, status] = await Promise.all([api('/api/settings'), api('/api/info/status')]);
  const s = data.settings;
  const info = s.info;
  let dirty = false;
  let places = [];
  let places2 = [];
  let skihits = []; // ski resort search hits
  const schools = {}; // kid index → school search hits
  const tripPlaces = {}; // trip index → place search hits
  const tripSki = {}; // trip index → ski resort search hits
  info.trips = info.trips || [];

  const today = localDate(new Date());
  const hitList = (hits, attr, i, label, sub) => hits.map((h, j) => `<button class="spread" style="width:100%;text-align:left" ${attr}="${i}" data-j="${j}"><span>${esc(h.name)}<span class="muted"> · ${esc(sub(h))}</span></span><span class="muted">${label}</span></button>`).join('');
  const tripCard = (t, i) => {
    const past = t.to && t.to < today;
    return `
    <section class="card" data-trip="${i}" ${past ? 'style="opacity:.6"' : ''}>
      <div class="spread"><h2>${esc(t.name || t.place.split(',')[0] || 'Urlaub')}${past ? ' <span class="small muted">vorbei</span>' : ''}</h2><button class="icon" data-tdel="${i}" aria-label="Entfernen">✕</button></div>
      <label class="field">Name auf dem Rahmen<input type="text" data-t="name" data-i="${i}" value="${esc(t.name)}" placeholder="z. B. Skiurlaub Sölden (sonst der Ort)"></label>
      <div class="row"><label class="field grow">von<input type="date" data-t="from" data-i="${i}" value="${esc(t.from)}"></label><label class="field grow">bis<input type="date" data-t="to" data-i="${i}" value="${esc(t.to)}"></label></div>
      <div class="small">Ort fürs Wetter: ${t.place ? `<b>${esc(t.place)}</b> <button class="small" data-tpdel="${i}">entfernen</button>` : '<span class="muted">keiner</span>'}</div>
      <div class="row"><input type="text" class="grow" data-tpq="${i}" placeholder="Ort suchen, z. B. Sölden"><button data-tpgo="${i}">Suchen</button></div>
      <div class="list small">${hitList(tripPlaces[i] || [], 'data-tppick', i, 'wählen', (p) => [p.region, p.country].filter(Boolean).join(', '))}</div>
      <div class="small" style="margin-top:10px">Skigebiete (bergfex):</div>
      <div class="list small">${(t.ski || []).length ? t.ski.map((r, j) => `<div class="spread"><span><b>${esc(r.name)}</b></span><button class="small" data-tsdel="${i}" data-j="${j}">entfernen</button></div>`).join('') : '<span class="muted">keins</span>'}</div>
      <div class="row"><input type="text" class="grow" data-tsq="${i}" placeholder="Skigebiet suchen, z. B. Sölden"><button data-tsgo="${i}">Suchen</button></div>
      <div class="list small">${hitList(tripSki[i] || [], 'data-tspick', i, 'hinzufügen', (r) => r.country)}</div>
    </section>`;
  };

  const srcLine = (x) => {
    const when = x.ok_at ? `geholt ${ago(x.ok_at)}` : 'noch nicht geholt';
    return `<div><div class="spread"><b>${esc(x.label)}</b><span class="small muted">${when}</span></div>
      ${x.summary ? `<div class="small">${esc(x.summary)}</div>` : ''}
      ${x.error ? `<div class="small" style="color:var(--red)">${esc(x.error)}</div>` : ''}</div>`;
  };

  const kidCard = (k, i) => `
    <section class="card" data-kid="${i}">
      <div class="spread"><h2>${esc(k.name || 'Kind')}</h2><button class="icon" data-kdel="${i}" aria-label="Entfernen">✕</button></div>
      <label class="field">Name auf dem Rahmen<input type="text" data-k="name" data-i="${i}" value="${esc(k.name)}" placeholder="z. B. Mia"></label>
      <div class="row"><input type="text" class="grow" data-ksearch="${i}" placeholder="Schule suchen, z. B. Gymnasium Stutensee"><button data-kfind="${i}">Suchen</button></div>
      <div class="list small">${(schools[i] || []).map((sc, j) => `<button class="spread" style="width:100%;text-align:left" data-kpick="${i}" data-j="${j}"><span>${esc(sc.name)}<span class="muted"> · ${esc(sc.address)}</span></span><span class="muted">wählen</span></button>`).join('')}</div>
      <div class="row"><label class="field grow">Schule<input type="text" data-k="school" data-i="${i}" value="${esc(k.school)}" placeholder="Name oder Anmeldename der Schule"></label>
        <label class="field grow">WebUntis-Server <span class="muted">(wird ermittelt)</span><input type="text" data-k="server" data-i="${i}" value="${esc(k.server)}" placeholder="leer lassen"></label></div>
      <p class="small muted">Schule reicht: Server und Anmeldename der Schule ermittelt rahmen beim Testen und Speichern selbst. Die Suche oben hilft bei mehreren Treffern.</p>
      <div class="row"><label class="field grow">Benutzername<input type="text" data-k="user" data-i="${i}" value="${esc(k.user)}" autocomplete="off"></label>
        <label class="field grow">Passwort<input type="password" data-k="password" data-i="${i}" value="${esc(k.password)}" autocomplete="new-password"></label></div>
      <details><summary class="small muted">Elternzugang: wessen Stundenplan?</summary>
        <div class="row"><label class="field grow">Typ<select data-k="element_type" data-i="${i}">${[[0, 'Eigener Plan des Zugangs'], [5, 'Schüler/in (Id)'], [1, 'Klasse (Id)']].map(([v, l]) => `<option value="${v}" ${Number(k.element_type) === v ? 'selected' : ''}>${l}</option>`).join('')}</select></label>
          <label class="field grow">Id<input type="number" data-k="element_id" data-i="${i}" value="${k.element_id || ''}"></label></div>
        <p class="small muted">Die Id steht in WebUntis in der Adresszeile, wenn man den Stundenplan des Kindes öffnet (…elementId=1234).</p></details>
      <div class="row"><button data-ktest="${i}">Verbindung testen</button><span class="small muted grow" id="ktest${i}"></span></div>
    </section>`;

  const render = () => {
    view.innerHTML = `
      <div class="spread"><h1 style="margin:0">Informationen</h1><button class="primary" id="save" ${dirty ? '' : 'disabled'}>Speichern</button></div>
      <p class="small muted">Was neben dem Bild steht: Stundenpläne und Vertretungen der Kinder aus WebUntis, die Termine der Erwachsenen aus ihren Kalendern, das Wetter, Skigebiete und der nächste Urlaub. Ohne eingerichtete Quelle zeigt der Rahmen Platzhalter.</p>
      <div class="row" style="flex-wrap:wrap">${[['jw', 'Wetter'], ['js', 'Skigebiete'], ['ju', 'Urlaube'], ['jk', 'Kalender'], ['jun', 'Untis'], ['jv', 'Vorschau']].map(([id, l]) => `<button class="small" data-jump="${id}">${l}</button>`).join('')}</div>
      <section class="card tight list">
        ${status.sources.length ? status.sources.map(srcLine).join('') : '<div class="muted">Noch keine Quelle eingerichtet.</div>'}
        <div class="row"><button id="refresh" ${status.sources.length ? '' : 'disabled'}>Jetzt abrufen</button><span class="small muted">Sonst: Wetter stündlich, Kalender halbstündlich, Untis um ${esc(info.untis.fetch_time)} Uhr und alle vier Stunden danach.</span></div>
      </section>
      <section class="card" id="jw"><h2>Wetter</h2>
        <div class="small">${info.weather.place ? `<b>${esc(info.weather.place)}</b> <span class="muted">(${info.weather.lat.toFixed(3)}, ${info.weather.lon.toFixed(3)})</span>` : '<span class="muted">Kein Ort gewählt.</span>'}</div>
        <div class="row"><input type="text" id="place" class="grow" placeholder="Ort suchen, z. B. Erlangen"><button id="geo">Suchen</button></div>
        <div class="list small" id="places">${places.map((p, i) => `<button class="spread" style="width:100%;text-align:left" data-place="${i}"><span>${esc(p.name)}<span class="muted"> · ${esc([p.region, p.country].filter(Boolean).join(', '))}</span></span><span class="muted">wählen</span></button>`).join('')}</div>
        <div class="small" style="margin-top:10px">Zweiter Ort, immer dabei (geplante Urlaube weiter unten): ${info.weather.place2 ? `<b>${esc(info.weather.place2)}</b> <button class="small" id="place2del">entfernen</button>` : '<span class="muted">keiner</span>'}</div>
        <div class="row"><input type="text" id="place2" class="grow" placeholder="Ort suchen, z. B. Palma"><button id="geo2">Suchen</button></div>
        <div class="list small" id="places2">${places2.map((p, i) => `<button class="spread" style="width:100%;text-align:left" data-place2="${i}"><span>${esc(p.name)}<span class="muted"> · ${esc([p.region, p.country].filter(Boolean).join(', '))}</span></span><span class="muted">wählen</span></button>`).join('')}</div>
        <label class="field">Wettermodell
          <select id="wmodel">
            <option value="dwd" ${info.weather.model === 'dwd' ? 'selected' : ''}>Deutscher Wetterdienst (ICON-D2 / ICON-EU)</option>
            <option value="" ${info.weather.model !== 'dwd' ? 'selected' : ''}>Automatisch (Open-Meteo wählt das Modell)</option>
          </select>
        </label>
        <p class="small muted">Abruf über Open-Meteo, ohne Konto. Die Kachel zeigt Tageshöchstwert und eine Zeile zum Regen, darunter die nächsten Stunden mit Symbol und Temperatur, zuletzt in einer Zeile das Wetter am zweiten Ort. Außerhalb Europas wählt Open-Meteo das Modell.</p>
      </section>
      <section class="card" id="js"><h2>Skigebiete</h2>
        <p class="small muted">Aus dem Schneebericht bei bergfex: Schneehöhe Berg und Tal, Neuschnee, offene Lifte. Jedes Gebiet bekommt eine Zeile in der Wetterkachel.</p>
        <div class="list small">${(info.ski || []).length ? info.ski.map((r, i) => `<div class="spread"><span><b>${esc(r.name)}</b></span><button class="small" data-skidel="${i}">entfernen</button></div>`).join('') : '<span class="muted">Noch keins.</span>'}</div>
        <div class="row"><input type="text" id="skiq" class="grow" placeholder="Skigebiet suchen, z. B. Sölden"><button id="skigo">Suchen</button></div>
        <div class="list small" id="skihits">${skihits.map((r, i) => `<button class="spread" style="width:100%;text-align:left" data-skiadd="${i}"><span>${esc(r.name)}<span class="muted"> · ${esc(r.country)}</span></span><span class="muted">hinzufügen</span></button>`).join('')}</div>
      </section>
      <h2 style="margin:0" id="ju">Urlaube</h2>
      <p class="small muted">Im Voraus eintragen: der laufende oder nächste Urlaub steht in der Wetterkachel mit Countdown, dem Wetter am Ziel (bis 16 Tage vorher für den Anreisetag, sonst das heutige dort) und dem Schneebericht seiner Skigebiete.</p>
      ${info.trips.map(tripCard).join('')}
      <button id="tadd">＋ Urlaub</button>
      <section class="card" id="jk"><h2>Kalender</h2>
        ${info.calendars.map((c, i) => `<div class="stack" style="gap:6px"><div class="row"><input type="text" data-c="name" data-i="${i}" value="${esc(c.name)}" placeholder="Name (sonst aus dem Kalender)" style="max-width:150px"><input type="url" class="grow" data-c="url" data-i="${i}" value="${esc(c.url)}" placeholder="https://calendar.google.com/calendar/ical/…/basic.ics"><button class="icon" data-cdel="${i}" aria-label="Entfernen">✕</button></div>
          <div class="row"><button data-ctest="${i}">Verbindung testen</button><span class="small muted grow" id="ctest${i}"></span></div></div>`).join('')}
        <button id="cadd">＋ Kalender</button>
        <p class="small muted">Google Kalender: Einstellungen des Kalenders › „Kalender integrieren“ › <b>Privatadresse im iCal-Format</b> kopieren. Die Adresse ist geheim wie ein Passwort und bleibt auf diesem Server.</p>
        <details id="wfind"><summary>Abfuhrkalender nach Adresse suchen</summary>
          <div class="stack" style="gap:6px;margin-top:8px">
            <div class="row"><select id="wprov"></select><select id="wtown"><option value="">Ort …</option></select></div>
            <div class="row"><select id="wstreet" class="grow" disabled><option value="">Straße …</option></select><input type="text" id="wnr" placeholder="Nr." style="max-width:80px"><button id="wgo" disabled>Kalender suchen</button></div>
            <span class="small muted" id="wout"></span>
          </div>
          <p class="small muted">Für Landkreise, die ihre Abfuhrtermine als Kalender-Abo je Adresse anbieten. Der Kalender wird erkannt und steht als Zeile „Morgen: Restmüll“ in der Wetterkachel, nicht unter den Terminen.</p>
        </details>
      </section>
      <div class="spread" id="jun"><h2 style="margin:0">Untis</h2><label class="field" style="flex-direction:row;align-items:center;gap:8px">Abruf um<input type="time" id="ftime" value="${esc(info.untis.fetch_time)}"></label></div>
      ${info.untis.kids.map(kidCard).join('')}
      <button id="kadd">＋ Kind</button>
      <section class="card" id="jv"><h2>Vorschau</h2>
        <p class="small muted">So sähe das rechte Viertel heute aus, morgens und nachmittags.</p>
        <div class="frame landscape"><img id="pv1" src="/info-preview?layout=quarter&when=morning&t=${Date.now()}" alt="Vorschau morgens"></div>
        <div class="frame landscape"><img id="pv2" src="/info-preview?layout=quarter&when=afternoon&t=${Date.now()}" alt="Vorschau nachmittags"></div>
      </section>`;

    const touch = () => { dirty = true; $('#save').disabled = false; };
    $$('[data-jump]').forEach((b) => b.onclick = () => document.getElementById(b.dataset.jump).scrollIntoView({ behavior: 'smooth', block: 'start' }));
    $('#geo').onclick = async () => {
      const name = $('#place').value.trim(); if (!name) return;
      try { places = (await api('/api/info/geocode', { method: 'POST', json: { name } })).places; if (!places.length) toast('Nichts gefunden'); render(); $('#place').value = name; } catch (e) { fail(e); }
    };
    $('#place').onkeydown = (e) => { if (e.key === 'Enter') $('#geo').click(); };
    $$('[data-place]').forEach((b) => b.onclick = () => {
      const p = places[b.dataset.place];
      info.weather = { ...info.weather, place: [p.name, p.region].filter(Boolean).join(', '), lat: p.lat, lon: p.lon }; places = []; dirty = true; render();
    });
    $('#wmodel').onchange = (e) => { info.weather.model = e.target.value; touch(); };
    $('#geo2').onclick = async () => {
      const name = $('#place2').value.trim(); if (!name) return;
      try { places2 = (await api('/api/info/geocode', { method: 'POST', json: { name } })).places; if (!places2.length) toast('Nichts gefunden'); render(); $('#place2').value = name; } catch (e) { fail(e); }
    };
    $('#place2').onkeydown = (e) => { if (e.key === 'Enter') $('#geo2').click(); };
    $$('[data-place2]').forEach((b) => b.onclick = () => {
      const p = places2[b.dataset.place2];
      info.weather = { ...info.weather, place2: [p.name, p.region].filter(Boolean).join(', '), lat2: p.lat, lon2: p.lon }; places2 = []; dirty = true; render();
    });
    const del2 = $('#place2del');
    if (del2) del2.onclick = () => { info.weather = { ...info.weather, place2: '', lat2: 0, lon2: 0 }; dirty = true; render(); };
    $('#skigo').onclick = async () => {
      const name = $('#skiq').value.trim(); if (!name) return;
      try { skihits = (await api('/api/info/ski-search', { method: 'POST', json: { name } })).resorts; if (!skihits.length) toast('Kein Skigebiet dieses Namens bei bergfex'); render(); $('#skiq').value = name; } catch (e) { fail(e); }
    };
    $('#skiq').onkeydown = (e) => { if (e.key === 'Enter') $('#skigo').click(); };
    $$('[data-skiadd]').forEach((b) => b.onclick = () => {
      const r = skihits[b.dataset.skiadd];
      info.ski = info.ski || [];
      if (!info.ski.some((x) => x.url === r.url)) info.ski.push({ name: r.name, url: r.url });
      skihits = []; dirty = true; render();
    });
    $$('[data-skidel]').forEach((b) => b.onclick = () => { info.ski.splice(b.dataset.skidel, 1); dirty = true; render(); });
    // holidays
    const keepTyped = (sel, v) => { const el = $(sel); if (el) el.value = v; };
    $('#tadd').onclick = () => { info.trips.push({ name: '', from: today, to: today, place: '', lat: 0, lon: 0, ski: [] }); dirty = true; render(); };
    $$('[data-tdel]').forEach((b) => b.onclick = () => { if (confirm('Diesen Urlaub entfernen?')) { info.trips.splice(b.dataset.tdel, 1); delete tripPlaces[b.dataset.tdel]; delete tripSki[b.dataset.tdel]; dirty = true; render(); } });
    $$('[data-t]').forEach((i) => i.onchange = () => {
      const t = info.trips[i.dataset.i];
      t[i.dataset.t] = i.value.trim();
      if (i.dataset.t === 'from' && (!t.to || t.to < t.from)) { t.to = t.from; $(`[data-t="to"][data-i="${i.dataset.i}"]`).value = t.to; }
      touch();
    });
    $$('[data-tpgo]').forEach((b) => b.onclick = async () => {
      const i = b.dataset.tpgo; const name = $(`[data-tpq="${i}"]`).value.trim(); if (!name) return;
      try { tripPlaces[i] = (await api('/api/info/geocode', { method: 'POST', json: { name } })).places; if (!tripPlaces[i].length) toast('Nichts gefunden'); render(); keepTyped(`[data-tpq="${i}"]`, name); } catch (e) { fail(e); }
    });
    $$('[data-tsgo]').forEach((b) => b.onclick = async () => {
      const i = b.dataset.tsgo; const name = $(`[data-tsq="${i}"]`).value.trim(); if (!name) return;
      try { tripSki[i] = (await api('/api/info/ski-search', { method: 'POST', json: { name } })).resorts; if (!tripSki[i].length) toast('Kein Skigebiet dieses Namens bei bergfex'); render(); keepTyped(`[data-tsq="${i}"]`, name); } catch (e) { fail(e); }
    });
    $$('[data-tpq]').forEach((inp) => inp.onkeydown = (e) => { if (e.key === 'Enter') { e.preventDefault(); $(`[data-tpgo="${inp.dataset.tpq}"]`).click(); } });
    $$('[data-tsq]').forEach((inp) => inp.onkeydown = (e) => { if (e.key === 'Enter') { e.preventDefault(); $(`[data-tsgo="${inp.dataset.tsq}"]`).click(); } });
    $$('[data-tppick]').forEach((b) => b.onclick = () => {
      const i = b.dataset.tppick; const p = tripPlaces[i][b.dataset.j];
      Object.assign(info.trips[i], { place: [p.name, p.region].filter(Boolean).join(', '), lat: p.lat, lon: p.lon });
      delete tripPlaces[i]; dirty = true; render();
    });
    $$('[data-tpdel]').forEach((b) => b.onclick = () => { Object.assign(info.trips[b.dataset.tpdel], { place: '', lat: 0, lon: 0 }); dirty = true; render(); });
    $$('[data-tspick]').forEach((b) => b.onclick = () => {
      const i = b.dataset.tspick; const r = tripSki[i][b.dataset.j]; const t = info.trips[i];
      t.ski = t.ski || [];
      if (!t.ski.some((x) => x.url === r.url)) t.ski.push({ name: r.name, url: r.url });
      delete tripSki[i]; dirty = true; render();
    });
    $$('[data-tsdel]').forEach((b) => b.onclick = () => { info.trips[b.dataset.tsdel].ski.splice(b.dataset.j, 1); dirty = true; render(); });
    $$('[data-c]').forEach((i) => i.onchange = () => { info.calendars[i.dataset.i][i.dataset.c] = i.value.trim(); touch(); });
    $$('[data-cdel]').forEach((b) => b.onclick = () => { info.calendars.splice(b.dataset.cdel, 1); dirty = true; render(); });
    $('#cadd').onclick = () => { info.calendars.push({ name: '', url: '' }); dirty = true; render(); };
    $$('[data-ctest]').forEach((b) => b.onclick = async () => {
      const c = info.calendars[b.dataset.ctest]; const out = $('#ctest' + b.dataset.ctest);
      if (!c.url.trim()) { out.textContent = 'Adresse fehlt'; out.style.color = 'var(--red)'; return; }
      b.disabled = true; out.textContent = 'Hole …'; out.style.color = '';
      try { const r = await api('/api/info/calendar-test', { method: 'POST', json: { url: c.url } }); out.textContent = r.message; out.style.color = r.ok ? 'var(--green, #1E6B2E)' : 'var(--red)'; } catch (e) { out.textContent = e.message; out.style.color = 'var(--red)'; }
      b.disabled = false;
    });
    // the waste calendar finder: provider → town → street + number → iCal link as a new calendar
    {
      const prov = $('#wprov'), town = $('#wtown'), street = $('#wstreet'), nr = $('#wnr'), go = $('#wgo'), out = $('#wout');
      const say = (t, bad) => { out.textContent = t; out.style.color = bad ? 'var(--red)' : ''; };
      const fill = (sel, items, first) => { sel.innerHTML = `<option value="">${first}</option>` + items.map((i) => `<option value="${esc(i)}">${esc(i)}</option>`).join(''); };
      let loaded = false;
      $('#wfind').ontoggle = async () => {
        if (!$('#wfind').open || loaded) return;
        loaded = true;
        try {
          const p = await api('/api/info/waste-providers');
          prov.innerHTML = p.providers.map((x) => `<option value="${esc(x.id)}">${esc(x.name)}</option>`).join('');
          say('Hole Orte …');
          const t = await api('/api/info/waste-towns', { method: 'POST', json: { provider: prov.value } });
          fill(town, t.items, 'Ort …'); say('');
        } catch (e) { say(e.message, true); loaded = false; }
      };
      town.onchange = async () => {
        street.disabled = true; go.disabled = true; fill(street, [], 'Straße …');
        if (!town.value) return;
        say('Hole Straßen …');
        try {
          const s = await api('/api/info/waste-streets', { method: 'POST', json: { provider: prov.value, town: town.value } });
          fill(street, s.items, 'Straße …'); street.disabled = false; say('');
        } catch (e) { say(e.message, true); }
      };
      street.onchange = () => { go.disabled = !street.value; };
      go.onclick = async () => {
        if (!nr.value.trim()) { say('Hausnummer fehlt', true); return; }
        go.disabled = true; say('Suche …');
        try {
          const r = await api('/api/info/waste-feed', { method: 'POST', json: { provider: prov.value, town: town.value, street: street.value, number: nr.value } });
          if (!info.calendars.some((c) => c.url === r.url)) info.calendars.push({ name: 'Abfuhrtermine', url: r.url });
          dirty = true; render();
          toast('Abfuhrkalender eingetragen. Oben speichern, dann wird er geholt.');
        } catch (e) { say(e.message, true); go.disabled = false; }
      };
    }
    $('#ftime').onchange = (e) => { info.untis.fetch_time = e.target.value; touch(); };
    $$('[data-k]').forEach((i) => i.onchange = () => {
      const k = info.untis.kids[i.dataset.i];
      k[i.dataset.k] = i.dataset.k.startsWith('element') ? Number(i.value || 0) : (i.dataset.k === 'password' ? i.value : i.value.trim());
      touch();
      if (i.dataset.k === 'name') $('h2', i.closest('[data-kid]')).textContent = k.name || 'Kind';
    });
    $$('[data-kdel]').forEach((b) => b.onclick = () => { if (confirm('Dieses Kind entfernen?')) { info.untis.kids.splice(b.dataset.kdel, 1); dirty = true; render(); } });
    $('#kadd').onclick = () => {
      const last = info.untis.kids[info.untis.kids.length - 1] || { server: '', school: '' }; // siblings: same school
      info.untis.kids.push({ name: '', server: last.server, school: last.school, user: '', password: '', element_type: 0, element_id: 0 }); dirty = true; render();
    };
    $$('[data-kfind]').forEach((b) => b.onclick = async () => {
      const i = b.dataset.kfind; const inp = $(`[data-ksearch="${i}"]`); const name = inp.value.trim(); if (!name) return;
      b.disabled = true;
      try { schools[i] = (await api('/api/info/untis-schools', { method: 'POST', json: { name } })).schools; if (!schools[i].length) toast('Keine Schule gefunden'); render(); $(`[data-ksearch="${i}"]`).value = name; } catch (e) { fail(e); b.disabled = false; }
    });
    $$('[data-ksearch]').forEach((inp) => inp.onkeydown = (e) => { if (e.key === 'Enter') { e.preventDefault(); $(`[data-kfind="${inp.dataset.ksearch}"]`).click(); } });
    $$('[data-kpick]').forEach((b) => b.onclick = () => {
      const sc = schools[b.dataset.kpick][b.dataset.j]; const k = info.untis.kids[b.dataset.kpick];
      k.server = sc.server; k.school = sc.login_name; delete schools[b.dataset.kpick]; dirty = true; render();
    });
    $$('[data-ktest]').forEach((b) => b.onclick = async () => {
      const out = $(`#ktest${b.dataset.ktest}`); out.textContent = 'Prüfe …'; b.disabled = true;
      try { const r = await api('/api/info/untis-test', { method: 'POST', json: { kid: info.untis.kids[b.dataset.ktest] } }); out.textContent = r.message; out.style.color = r.ok ? 'var(--green, #1E6B2E)' : 'var(--red)'; } catch (e) { out.textContent = e.message; out.style.color = 'var(--red)'; }
      b.disabled = false;
    });
    $('#refresh').onclick = async () => {
      const b = $('#refresh'); b.disabled = true; b.textContent = 'Hole …';
      try { const r = await api('/api/info/refresh', { method: 'POST' }); status.sources = r.sources; toast('Abgerufen'); render(); } catch (e) { fail(e); b.disabled = false; b.textContent = 'Jetzt abrufen'; }
    };
    $('#save').onclick = async () => {
      try {
        const r = await api('/api/settings', { method: 'PUT', json: s });
        // keep `info` the same object the handlers write to, else a second save sends stale data
        Object.assign(info, r.settings.info); Object.assign(s, { ...r.settings, info }); dirty = false; toast('Gespeichert. Die Daten werden gleich geholt.');
        setTimeout(async () => { try { status.sources = (await api('/api/info/status')).sources; } catch (_) {} render(); }, 4000);
        render();
      } catch (e) { fail(e); }
    };
  };
  render();
};

// last: every route above must exist before the first one runs (a direct link to #/infos)
if ('serviceWorker' in navigator && window.isSecureContext) navigator.serviceWorker.register('/sw.js').catch(() => {});
route();
