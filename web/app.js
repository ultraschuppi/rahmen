'use strict';
// rahmen web app: plain JavaScript, no build step. Served by the rahmen binary.

// Language: an explicit choice on this device (localStorage 'lang'), else the first of the
// browser's languages that we have, else English. t('English', 'Deutsch') picks the text.
const LANG = (localStorage.getItem('lang') || ((navigator.languages || [navigator.language]).find((l) => /^(de|en)/i.test(l || '')) || 'en')).slice(0, 2).toLowerCase() === 'de' ? 'de' : 'en';
const t = (en, de) => (LANG === 'de' ? de : en);
const LOCALE = LANG === 'de' ? 'de-DE' : 'en-GB';
document.documentElement.lang = LANG;

const $ = (s, el = document) => el.querySelector(s);
const $$ = (s, el = document) => [...el.querySelectorAll(s)];
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const view = $('#view');

// static texts of index.html (title, tab bar)
document.title = t('Photo frame', 'Bilderrahmen');
$('nav.tabs').setAttribute('aria-label', t('Sections', 'Bereiche'));
{
  const tabNames = { jetzt: t('Now', 'Jetzt'), programm: t('Schedule', 'Programm'), bilder: t('Pictures', 'Bilder'), infos: t('Info', 'Infos'), einstellungen: t('Settings', 'Einstellungen') };
  $$('.tabs a').forEach((a) => { const l = $('.label', a); if (l && tabNames[a.dataset.tab]) l.textContent = tabNames[a.dataset.tab]; });
}

// ESP Web Tools asks for the Wi-Fi password in a field that hides what is typed and has no
// way to show it. Its dialog is added to the page when it opens: give the field a switch.
function wifiPasswordSwitch(show, hide) {
  if (wifiPasswordSwitch.on) return;
  wifiPasswordSwitch.on = setInterval(() => {
    const dialog = document.querySelector('ewt-install-dialog');
    const field = dialog && dialog.shadowRoot && dialog.shadowRoot.querySelector('ew-filled-text-field[name=password]');
    if (!field || field.querySelector('[slot=trailing-icon]')) return;
    const b = document.createElement('button');
    b.slot = 'trailing-icon'; b.type = 'button'; b.textContent = show;
    b.style.cssText = 'font:inherit;font-size:13px;background:none;border:0;color:inherit;cursor:pointer;padding:0 12px';
    b.onclick = () => { const hidden = field.type === 'password'; field.type = hidden ? 'text' : 'password'; b.textContent = hidden ? hide : show; };
    field.append(b);
  }, 400);
}
// the page that waits for a panel being installed from here (Settings › Frame); a new one replaces it
let flashWatch = null;
let webBuild = null, webStale = false;
async function api(path, opts = {}) {
  const o = { ...opts, headers: { 'x-lang': LANG, ...(opts.headers || {}) } };
  if (o.json !== undefined) { o.body = JSON.stringify(o.json); o.headers['content-type'] = 'application/json'; delete o.json; }
  const r = await fetch(path, o);
  const ct = r.headers.get('content-type') || '';
  const data = ct.includes('json') ? await r.json() : null;
  // the server was updated while this page stayed open: it is reloaded at the next step (route)
  if (data && data.web) { if (!webBuild) webBuild = data.web; else if (data.web !== webBuild) webStale = true; }
  if (r.status === 401 && !path.startsWith('/api/auth')) { needLogin(); throw new Error(t('Please sign in.', 'Bitte anmelden.')); }
  if (!r.ok) throw new Error((data && data.error) || t(`Error ${r.status}`, `Fehler ${r.status}`));
  return data;
}

let toastTimer;
function toast(msg, ms = 3200) {
  const t = $('#toast');
  t.textContent = msg; t.hidden = false;
  clearTimeout(toastTimer); toastTimer = setTimeout(() => { t.hidden = true; }, ms);
}
function fail(e) { toast(e.message || String(e), 5000); }

/** Runs `work` with the button locked and a spinner in it, so a tap shows at once that it took. */
async function working(b, work, label) {
  const html = b.innerHTML, wide = b.offsetWidth;
  b.disabled = true; b.setAttribute('aria-busy', 'true');
  if (wide) b.style.minWidth = wide + 'px';
  b.innerHTML = `<span class="spinner"></span>${label ? ' ' + esc(label) : ''}`;
  try { return await work(); } finally { b.disabled = false; b.removeAttribute('aria-busy'); b.style.minWidth = ''; b.innerHTML = html; }
}

function sheet(html, onOpen) {
  const s = $('#sheet'), card = $('.sheet-card', s);
  card.innerHTML = html; s.hidden = false;
  s.onclick = (e) => { if (e.target === s) closeSheet(); };
  onOpen && onOpen(card);
  return card;
}
function closeSheet() { $('#sheet').hidden = true; $('.sheet-card').innerHTML = ''; }

const fmtTime = (ts) => new Date(ts * 1000).toLocaleTimeString(LOCALE, { hour: '2-digit', minute: '2-digit' });
const fmtDay = (ts) => {
  const d = new Date(ts * 1000), today = new Date();
  const diff = Math.round((new Date(d.toDateString()) - new Date(today.toDateString())) / 86400000);
  if (diff === 0) return t('today', 'heute');
  if (diff === 1) return t('tomorrow', 'morgen');
  if (diff === -1) return t('yesterday', 'gestern');
  return d.toLocaleDateString(LOCALE, { weekday: 'short', day: 'numeric', month: 'numeric' });
};
const when = (ts) => `${fmtDay(ts)} ${fmtTime(ts)}`;
const localDate = (d) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
function ago(ts) {
  const s = Date.now() / 1000 - ts;
  if (s < 90) return t('just now', 'gerade eben');
  if (s < 3600) return t(`${Math.round(s / 60)} min ago`, `vor ${Math.round(s / 60)} Min.`);
  if (s < 86400) return t(`${Math.round(s / 3600)} h ago`, `vor ${Math.round(s / 3600)} Std.`);
  const n = Math.round(s / 86400);
  return t(`${n} ${n === 1 ? 'day' : 'days'} ago`, `vor ${n} Tagen`);
}
/** "1 picture" / "3 pictures" */
const nPics = (n) => t(`${n} ${n === 1 ? 'picture' : 'pictures'}`, `${n} ${n === 1 ? 'Bild' : 'Bilder'}`);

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
    if (files.length) uploadFiles(files); else toast(t('No pictures in there.', 'Keine Bilder dabei.'));
  });
}

async function uploadFiles(files) {
  if (!files.length) return;
  // the first upload on this device asks once who is adding (shown with the pictures)
  if (localStorage.getItem('rahmen.who') === null) {
    const who = prompt(t('Who are you? Shown with your pictures (you can leave it empty).', 'Wer bist du? Steht bei deinen Bildern (leer lassen geht auch).'), '');
    localStorage.setItem('rahmen.who', (who || '').trim());
  }
  const by = localStorage.getItem('rahmen.who') || '';
  let added = [], existing = 0, errors = [];
  toast(t(`Uploading ${nPics(files.length)} …`, `Lade ${nPics(files.length)} hoch …`), 60000);
  // a few at a time: phones send big photos and the Pi is small
  for (let i = 0; i < files.length; i += 4) {
    const fd = new FormData();
    if (by) fd.append('by', by);
    files.slice(i, i + 4).forEach((f) => fd.append('photos', f, f.name));
    try {
      const r = await api('/api/photos', { method: 'POST', body: fd });
      added = added.concat(r.added); existing += (r.existing || []).length; errors = errors.concat(r.errors);
    } catch (e) { errors.push(e.message); }
    toast(t(`${Math.min(i + 4, files.length)} of ${files.length} uploaded …`, `${Math.min(i + 4, files.length)} von ${files.length} hochgeladen …`), 60000);
  }
  toast(uploadSummary(added.length, existing, errors.length) + (errors.length ? `: ${errors[0]}` : ''), 5000);
  // new pictures go straight to their cutout suggestions
  if (added.length) location.hash = '#/ausschnitte?ids=' + added.join(',');
  else route();
}

/** "3 Bilder hinzugefügt, 1 schon vorhanden, 2 nicht" */
function uploadSummary(added, existing, failed) {
  const parts = [t(`${nPics(added)} added`, `${nPics(added)} hinzugefügt`)];
  if (existing) parts.push(t(`${existing} already there`, `${existing} schon vorhanden`));
  if (failed) parts.push(t(`${failed} failed`, `${failed} nicht`));
  return parts.join(', ');
}

// -- router -----------------------------------------------------------------------
const routes = {};
let current = '';
// A device waiting to be connected, or a small panel asking for it a second time.
function pendingCard(d) {
  if (!d.asks_again) {
    return `<div class="warn stack"><div><b>${t('A frame is calling in', 'Ein Rahmen meldet sich')}</b><br><span class="small">${esc(d.device_id)} · ${esc(d.mac || '')} · ${ago(d.last_seen)}</span></div>
      <div class="row"><button class="primary" data-approve="${esc(d.device_id)}">${t('Connect', 'Verbinden')}</button></div></div>`;
  }
  const fetched = d.last_seen ? t(`It last fetched a picture with its token ${ago(d.last_seen)}.`, `Zuletzt hat es ${ago(d.last_seen)} mit seinem Token ein Bild geholt.`) : '';
  return `<div class="warn stack"><div><b>${t('A panel asks to be connected again', 'Ein Panel möchte neu verbunden werden')}</b><br><span class="small">${esc(d.name || d.device_id)} · ${t('asked', 'gefragt')} ${ago(d.asks_again)}</span><br>
      <span class="small">${t('It was set up again or lost its settings. If nobody did that and the panel still shows new pictures, something else on your network is using its name: then do not connect.', 'Es wurde neu eingerichtet oder hat seine Einstellungen verloren. Wenn das niemand getan hat und das Panel weiter neue Bilder zeigt, benutzt etwas anderes in eurem Netz seinen Namen: dann nicht verbinden.')} ${fetched}</span></div>
      <div class="row"><button class="primary" data-approve="${esc(d.device_id)}">${t('Connect again', 'Neu verbinden')}</button><button data-ignore="${esc(d.device_id)}">${t('The panel works, ignore', 'Das Panel läuft, ignorieren')}</button></div></div>`;
}
document.addEventListener('click', async (e) => {
  const b = e.target.closest && e.target.closest('[data-ignore]');
  if (!b) return;
  try { await api(`/api/panels/${b.dataset.ignore}/ignore`, { method: 'POST' }); route(); } catch (err) { fail(err); }
});

async function route() {
  if (webStale) return location.reload();
  const hash = location.hash.replace(/^#\/?/, '') || 'jetzt';
  const [pathPart, query] = hash.split('?');
  const [name, arg] = pathPart.split('/');
  const params = new URLSearchParams(query || '');
  document.body.classList.toggle('locked', name === 'anmelden');
  const tab = { rezepte: 'jetzt', rezept: 'jetzt', bild: 'bilder', ausschnitte: 'bilder', kacheln: 'infos', panel: 'einstellungen', zugang: 'einstellungen', sprache: 'einstellungen', zeitplan: 'einstellungen', rahmen: 'einstellungen', farben: 'einstellungen', app: 'einstellungen', version: 'einstellungen', protokoll: 'einstellungen' }[name] || name;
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
let previewSoon = false;
routes.jetzt = async () => {
  const s = await api('/api/state');
  const portrait = s.portrait;
  const panel = s.panel;
  const today = new Date().toLocaleDateString(LOCALE, { weekday: 'long', day: 'numeric', month: 'long' });
  const batt = panel && panel.battery != null
    ? `<span class="pill">${batteryIcon(panel.battery)} ${Math.round(panel.battery)} %</span>` : '';

  const cur = s.current;
  const curImg = s.test_pattern ? `<img src="/test-pattern" alt="${t('Test pattern', 'Testbild')}">`
    : cur && cur.preview ? `<img src="${cur.preview}" alt="${t('Current picture on the frame', 'Aktuelles Bild auf dem Rahmen')}">`
    : cur && cur.photo ? `<img src="${cur.photo.thumb}" alt="">`
    : `<div class="empty">${s.photos.pool ? t('Getting ready …', 'Wird vorbereitet …') : t('No pictures yet. Add some.', 'Noch keine Bilder. Füge welche hinzu.')}</div>`;
  const shownSince = cur ? (cur.served ? t(`since ${cur.time} · ${esc(cur.day)}`, `seit ${cur.time} · ${esc(cur.day)}`) : t(`from ${cur.time} · ${esc(cur.day)}`, `ab ${cur.time} · ${esc(cur.day)}`)) : '';

  // the preview is computed anew after a change; the frame only fetches it when it wakes (issue #10)
  const recipeHere = !!(s.recipe && panel && s.recipe.panels.some((p) => p.id === panel.device.device_id));
  const outdated = !recipeHere && !s.test_pattern && cur && cur.served && cur.on_frame === false;
  const wakes = panel && panel.device.next_wake ? when(panel.device.next_wake) : '';

  let pending = '';
  for (const d of s.pending) {
    pending += pendingCard(d);
  }
  let setup = '';
  if (!panel && !s.pending.length) {
    setup = `<a class="card tight" href="#/rahmen" style="text-decoration:none;color:inherit">
      <div class="spread"><div><b>${t('No frame connected yet', 'Noch kein Rahmen verbunden')}</b><div class="small muted">${t('How to set it up', 'So richtest du ihn ein')}</div></div><span aria-hidden="true">›</span></div></a>`;
  }

  const next = s.next;
  let nextCard = '';
  if (next) {
    const img = next.photo ? `<img class="thumb ${portrait ? 'tall' : ''}" src="${next.preview || next.photo.thumb}" alt="">` : '<div class="thumb"></div>';
    const what = next.occasion ? `🎉 ${esc(next.occasion.name)}` : next.pinned ? t('picked by hand', 'von Hand gewählt') : t('from the mix', 'aus dem Mix');
    nextCard = `<section class="card tight"><div class="row">${img}
      <div class="grow stack" style="gap:8px">
        <div class="small muted">${t('Up next', 'Als Nächstes')} · ${esc(next.day)} ${next.time}</div>
        <div><b>${next.photo ? esc(next.photo.filename) : t('no picture', 'kein Bild')}</b> <span class="muted small">· ${what}</span></div>
        <div class="row wrap">
          <button data-reroll="${next.key}">${t('Another picture', 'Anderes Bild')}</button>
          <a class="btn dark" href="#/programm">${t('Choose …', 'Wählen …')}</a>
        </div>
      </div></div></section>`;
  }

  // a recipe on a display in place of its picture (recipes.rs)
  const rec = s.recipe;
  let recipeCard = `<a class="card tight" href="#/rezepte" style="text-decoration:none;color:inherit">
      <div class="spread"><div><b>🍳 ${t('Recipes', 'Rezepte')}</b><div class="small muted">${t('Put one on the display while you cook', 'Beim Kochen eines aufs Display holen')}</div></div><span aria-hidden="true">›</span></div></a>`;
  if (rec) recipeCard = recipeOn(rec);

  let panelLine = '';
  if (panel) {
    const d = panel.device;
    if (panel.missed_wake) panelLine = `<div class="warn">${t(`The frame did not check in at its planned wake-up time ${when(d.next_wake)}. If it shows an error, check the Wi-Fi of frame and server and briefly press the button on the frame.`, `Der Rahmen hat sich zur geplanten Weckzeit ${when(d.next_wake)} nicht gemeldet. Zeigt er eine Fehlermeldung, prüfe das WLAN von Rahmen und Server und drücke kurz die Taste am Rahmen.`)}</div>`;
    const seen = d.last_seen ? ago(d.last_seen) : t('never', 'noch nie');
    panelLine += `<p class="hint">${t(`The frame sleeps between changes. Last checked in ${seen}${d.next_wake ? `, wakes up again ${when(d.next_wake)}` : ''}. Changes show up then. Only the button on the frame makes them appear right away.`, `Der Rahmen schläft zwischen den Wechseln. Zuletzt gemeldet ${seen}${d.next_wake ? `, wacht ${when(d.next_wake)} wieder auf` : ''}. Änderungen erscheinen dann. Sofort geht es nur mit der Taste am Rahmen.`)}</p>`;
  }

  view.innerHTML = `
    <div class="spread"><div><div class="small muted">${esc(today)}</div><h1>${t('Photo frame', 'Bilderrahmen')}</h1></div>${batt}</div>
    ${pending}
    ${s.paused ? `<div class="warn">${t('Changing pictures is paused. The picture stays until you turn it back on under <a href="#/einstellungen">Settings</a>.', 'Der Wechsel ist pausiert. Das Bild bleibt, bis du ihn unter <a href="#/einstellungen">Einstellungen</a> wieder einschaltest.')}</div>` : ''}
    ${s.test_pattern ? `<div class="warn">${t('The frame is getting the test pattern right now. Turn it off under <a href="#/rahmen">Settings › Frame</a>.', 'Der Rahmen bekommt gerade das Testbild. Ausschalten unter <a href="#/rahmen">Einstellungen › Rahmen</a>.')}</div>` : ''}
    ${rec ? recipeCard : ''}
    <section class="card" style="align-items:center">
      <div class="spread" style="align-self:stretch"><b class="small">${recipeHere ? t('On the frame after the recipe', 'Nach dem Rezept auf dem Rahmen') : t('On the frame now', 'Jetzt auf dem Rahmen')}</b><span class="small muted">${shownSince}</span></div>
      <div class="frame ${portrait ? 'portrait' : 'landscape'}">${curImg}</div>
      ${outdated ? `<p class="hint">${t(`This is the updated picture. The frame still shows the previous version and changes ${wakes ? `when it wakes up ${wakes}` : 'at its next wake-up'}.`, `Das ist das neue Bild. Der Rahmen zeigt noch die vorige Fassung und wechselt ${wakes ? `beim Aufwachen ${wakes}` : 'beim nächsten Aufwachen'}.`)}</p>` : ''}
      <p class="small muted" style="text-align:center">${t('Roughly how it looks: computed with the real ink colors.', 'So etwa sieht er aus: gerechnet mit den echten Tintenfarben.')}</p>
    </section>
    ${rec ? '' : recipeCard}
    ${nextCard}
    ${(s.trips || []).length ? `<a class="card tight" href="#/infos/urlaube" style="text-decoration:none;color:inherit">${s.trips.map((tr) => `<div>
      <div class="spread"><b>${esc(tr.title)}</b><b style="color:var(--accent)">${esc(tr.when)}</b></div>
      ${(tr.todo || []).map((x) => `<div class="small"><b>☐ ${esc(x)}</b></div>`).join('')}
      ${tr.weather ? `<div class="small muted">${esc(tr.weather[1])}</div>` : ''}
      ${(tr.ski || []).map(([n, l]) => `<div class="small"><b>${esc(n)}</b> <span class="muted">${esc(l)}</span></div>`).join('')}</div>`).join('')}</a>` : ''}
    ${setup}
    <div class="row">
      <button class="primary big" id="add">${t('＋ Add pictures', '＋ Bilder hinzufügen')}</button>
      <a class="btn big" href="#/programm">${t('View schedule', 'Programm ansehen')}</a>
    </div>
    ${panelLine}`;
  $('#add').onclick = pickFiles;
  bindRecipeOn();
  // the frame's preview of a new choice is drawn in the background: look once more a little later
  if (previewSoon && next && next.photo && !next.preview) {
    previewSoon = false;
    const here = location.hash;
    setTimeout(() => { if (location.hash === here) route(); }, 20000);
  }
  $$('[data-reroll]').forEach((b) => b.onclick = async () => {
    try { await working(b, () => api(`/api/slots/${b.dataset.reroll}/reroll`, { method: 'POST' })); previewSoon = true; route(); } catch (e) { fail(e); }
  });
  $$('[data-approve]').forEach((b) => b.onclick = async () => {
    try { await working(b, () => api(`/api/panels/${b.dataset.approve}/approve`, { method: 'POST' })); toast(t('Connected. It fetches its picture the next time it checks in.', 'Verbunden. Beim nächsten Melden holt er sein Bild.')); route(); } catch (e) { fail(e); }
  });
};

// -- Rezepte ----------------------------------------------------------------------
/** The card about the recipe that is on: where it is, until when, and taking it off. */
function recipeOn(rec) {
  const waiting = rec.panels.filter((p) => !p.shown);
  const name = (p) => esc(p.name || p.id);
  const line = !rec.panels.length ? t('No display is connected yet.', 'Noch ist kein Display verbunden.')
    : waiting.length === rec.panels.length ? t('Ready. Now press the button on the display (the green one on a reTerminal).', 'Bereit. Jetzt den Knopf am Display drücken (beim reTerminal den grünen).')
    : waiting.length ? t(`On the display. Still waiting for the button: ${waiting.map(name).join(', ')}.`, `Auf dem Display. Wartet noch auf den Knopf: ${waiting.map(name).join(', ')}.`)
    : t('On the display. On a reTerminal on battery the button turns the pages and then brings the picture back.', 'Auf dem Display. Beim reTerminal im Akkubetrieb blättert der Knopf weiter und holt danach das Bild zurück.');
  return `<section class="card tight stack"><div><b>🍳 ${esc(rec.title)}</b> <span class="small muted">· ${t('until', 'bis')} ${when(rec.until)}</span><div class="small">${line}</div></div>
    <div class="row wrap"><button id="recipeoff">${t('Take it off', 'Wegnehmen')}</button><a class="btn" href="#/rezepte">${t('Recipes', 'Rezepte')}</a></div></section>`;
}
function bindRecipeOn() {
  const b = $('#recipeoff');
  if (b) b.onclick = async () => {
    try {
      await working(b, () => op('recipes_hide'));
      toast(t('Taken off. Press the button on the display to get the picture back right away.', 'Weggenommen. Knopf am Display drücken, dann ist das Bild sofort zurück.'), 6000);
      route();
    } catch (e) { fail(e); }
  };
}

routes.rezepte = async (_arg, params) => {
  const [{ recipes, plan }, s, cfg] = await Promise.all([op('recipes_list'), api('/api/state'), api('/api/settings')]);
  view.innerHTML = `<div class="spread"><a class="btn" href="#/jetzt">${t('‹ Now', '‹ Jetzt')}</a></div>
    <h1>${t('Recipes', 'Rezepte')}</h1>
    <section class="card">
      <label class="field">${t('Link to the recipe, or several', 'Link zum Rezept, auch mehrere')}<textarea id="rlink" rows="2" inputmode="url" autocapitalize="off" autocomplete="off" placeholder="https://www.chefkoch.de/rezepte/…">${esc((params && params.get('link')) || '')}</textarea></label>
      <button class="primary big" id="rget">${t('Fetch recipe', 'Rezept holen')}</button>
      <p class="small muted">${t('From Chefkoch, Emmi kocht einfach, Einfach Backen and Einfach Kochen: only ingredients and steps, no advertising. Another one: <a href="#/rezept/neu">enter it by hand</a>.', 'Von Chefkoch, Emmi kocht einfach, Einfach Backen und Einfach Kochen: nur Zutaten und Schritte, ohne Werbung. Ein anderes: <a href="#/rezept/neu">von Hand eintragen</a>.')}</p>
    </section>
    <p class="small muted">${t('Tap “Show”, then press the button on the display: the recipe takes the place of the picture for a few hours.', 'Auf „Zeigen“ tippen, dann den Knopf am Display drücken: Das Rezept steht für ein paar Stunden anstelle des Bildes.')}</p>
    ${s.recipe ? recipeOn(s.recipe) : ''}
    ${plan.length ? `<section class="card tight stack"><b>${t('Planned', 'Geplant')}</b>${plan.map((p) => `<div class="row"><a class="grow" href="#/rezept/${p.recipe}" style="text-decoration:none;color:inherit"><span class="muted">${planDay(p.date)}</span> ${esc(p.title)}</a><button class="icon" data-unplan="${p.date}" aria-label="${t('Remove from the plan', 'Aus dem Plan nehmen')}">✕</button></div>`).join('')}
      ${(cfg.settings.display.column || []).some((c) => c.key === 'rahmen.recipe') ? '' : `<p class="small muted">${t('To see it on the large frame, add the tile “Recipe of the day” to the <a href="#/infos/spalte">column</a>.', 'Damit es auf dem großen Rahmen steht, die Kachel „Rezept des Tages“ in die <a href="#/infos/spalte">Spalte</a> aufnehmen.')}</p>`}</section>` : ''}
    ${recipes.length ? recipes.map((r) => `<div class="slot"><a class="grow" href="#/rezept/${r.id}" style="text-decoration:none;color:inherit"><b>${esc(r.title)}</b>${r.note ? `<div class="small muted">${esc(r.note)}</div>` : ''}</a>
      <button class="icon" data-plan="${r.id}" aria-label="${t('Plan for a day', 'Für einen Tag einplanen')}">📅</button><button class="dark" data-show="${r.id}">${t('Show', 'Zeigen')}</button></div>`).join('')
    : `<div class="hint">${t('No recipes yet.', 'Noch keine Rezepte.')}</div>`}
    <section class="card tight stack"><div class="row wrap">${recipes.length ? `<button id="rexport">${t('Export all', 'Alle exportieren')}</button>` : ''}<button id="rimport">${t('Import a file', 'Datei importieren')}</button><input type="file" id="rfile" accept=".json,application/json" multiple hidden></div>
      <p class="small muted">${t('One JSON file with every recipe. Files of other recipe apps work when they hold schema.org recipes as JSON. What is there already is skipped.', 'Eine JSON-Datei mit allen Rezepten. Dateien anderer Rezept-Apps gehen, wenn sie schema.org-Rezepte als JSON enthalten. Was schon da ist, wird übersprungen.')}</p></section>`;
  bindRecipeOn();
  $$('[data-plan]').forEach((b) => b.onclick = () => planRecipe(recipes.find((r) => r.id === +b.dataset.plan), plan));
  $$('[data-unplan]').forEach((b) => b.onclick = async () => { try { await op('recipes_plan', { date: b.dataset.unplan }); route(); } catch (e) { fail(e); } });
  if ($('#rexport')) $('#rexport').onclick = () => exportRecipes(recipes);
  $('#rimport').onclick = () => $('#rfile').click();
  $('#rfile').onchange = async (e) => {
    try {
      const r = await working($('#rimport'), () => importRecipes([...e.target.files]), t('Importing …', 'Wird importiert …'));
      if (r.errors.length) alert(r.errors.slice(0, 10).join('\n'));
      toast(t(`${r.added} added, ${r.skipped} there already`, `${r.added} dazu, ${r.skipped} schon da`), 5000);
      route();
    } catch (err) { fail(err); e.target.value = ''; }
  };
  const get = async () => {
    const url = $('#rlink').value.trim();
    if (!url) { $('#rlink').focus(); return; }
    // a shared text may name the site besides the link: bare www. words count only without one
    const words = url.split(/\s+/), full = words.filter((w) => /^https?:\/\//i.test(w));
    const links = [...new Set(full.length ? full : words.filter((w) => /^www\./i.test(w)))];
    if (links.length > 1) {
      // one after the other, so no site gets a rush of requests
      const bad = [];
      await working($('#rget'), async () => {
        for (const link of links) { try { await op('recipes_import', { url: link }); } catch (e) { bad.push([link, e.message]); } }
      }, t(`Fetching ${links.length} …`, `${links.length} werden geholt …`));
      toast(t(`${links.length - bad.length} of ${links.length} fetched`, `${links.length - bad.length} von ${links.length} geholt`), 5000);
      if (bad.length) alert(bad.map((b) => b.join('\n')).join('\n\n'));
      if (location.hash === '#/rezepte') route(); else location.hash = '#/rezepte';
      return;
    }
    try {
      const r = await working($('#rget'), () => op('recipes_import', { url }), t('Fetching …', 'Wird geholt …'));
      location.hash = `#/rezept/${r.id}`;
    } catch (e) { fail(e); }
  };
  $('#rget').onclick = get;
  $('#rlink').onkeydown = (e) => { if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); get(); } };
  $$('[data-show]').forEach((b) => b.onclick = () => showRecipe(recipes.find((r) => r.id === +b.dataset.show), s.panels));
};

const isoDay = (d) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
/** "today", "tomorrow" or "Sat 2 Jan" for a planned day. */
function planDay(date) {
  const d = new Date(), next = new Date(d.getFullYear(), d.getMonth(), d.getDate() + 1);
  if (date === isoDay(d)) return t('today', 'heute');
  if (date === isoDay(next)) return t('tomorrow', 'morgen');
  return new Date(date + 'T12:00').toLocaleDateString(LANG, { weekday: 'short', day: 'numeric', month: 'short' });
}
/** Asks for the day a recipe is cooked. */
function planRecipe(r, plan) {
  const card = sheet(`<div class="spread"><h2>${esc(r.title)}</h2><button id="cl">${t('Cancel', 'Abbrechen')}</button></div>
    <label class="field">${t('Cook on', 'Kochen am')}<input type="date" id="pday" min="${isoDay(new Date())}" value="${isoDay(new Date())}"></label>
    <p class="small muted" id="pthere"></p>
    <button class="primary big" id="pgo">${t('Plan', 'Einplanen')}</button>`);
  const there = () => { const p = plan.find((x) => x.date === $('#pday', card).value && x.recipe !== r.id); $('#pthere', card).textContent = p ? t(`Takes the place of “${p.title}”.`, `Ersetzt „${p.title}“.`) : ''; };
  there();
  $('#pday', card).onchange = there;
  $('#cl', card).onclick = closeSheet;
  $('#pgo', card).onclick = async () => {
    const date = $('#pday', card).value;
    if (!date) return;
    try {
      await working($('#pgo', card), () => op('recipes_plan', { id: r.id, date }));
      closeSheet();
      toast(t(`Planned: ${planDay(date)}`, `Eingeplant: ${planDay(date)}`));
      if (location.hash === '#/rezepte') route(); else location.hash = '#/rezepte';
    } catch (e) { fail(e); }
  };
}
/** All recipes as one file; `importRecipes` takes it back. */
function exportRecipes(recipes) {
  const file = { rahmen: 'recipes', version: 1, recipes: recipes.map(({ title, note, ingredients, steps, source }) => ({ title, note, ingredients, steps, source })) };
  const a = document.createElement('a');
  a.href = URL.createObjectURL(new Blob([JSON.stringify(file, null, 2)], { type: 'application/json' }));
  a.download = `rahmen-${t('recipes', 'rezepte')}-${isoDay(new Date())}.json`;
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 10000);
}
async function importRecipes(files) {
  const all = [];
  for (const f of files) {
    let v;
    try { v = JSON.parse(await f.text()); } catch (_) { throw new Error(t(`${f.name} is not a JSON file.`, `${f.name} ist keine JSON-Datei.`)); }
    // pictures, reviews and the like of other apps stay here
    const keep = ['@type', '@graph', 'mainEntity', 'name', 'url', 'recipeYield', 'totalTime', 'prepTime', 'cookTime', 'recipeIngredient', 'ingredients', 'recipeInstructions', 'title', 'note', 'steps', 'source'];
    const slim = (x) => (x && typeof x === 'object' && !Array.isArray(x) ? Object.fromEntries(Object.entries(x).filter(([k]) => keep.includes(k))) : x);
    all.push(...(Array.isArray(v) ? v : v && Array.isArray(v.recipes) ? v.recipes : v && Array.isArray(v['@graph']) ? v['@graph'].filter((x) => x && (x.mainEntity || [].concat(x['@type']).some((k) => String(k).split('/').pop() === 'Recipe'))) : [v]).map(slim));
  }
  // the server takes small requests: as many recipes at a time as go into one
  const sum = { added: 0, skipped: 0, errors: [] };
  const size = (x) => new Blob([JSON.stringify(x)]).size;
  const send = async (recipes) => {
    const r = await op('recipes_add', { recipes });
    sum.added += r.added; sum.skipped += r.skipped; sum.errors.push(...r.errors);
  };
  let batch = [], bytes = 0;
  for (const r of all) {
    const n = size(r);
    if (n > 50000) { sum.errors.push(t(`${r.title || r.name}: too long`, `${r.title || r.name}: zu lang`)); continue; }
    if (batch.length && (bytes + n > 50000 || batch.length >= 100)) { await send(batch); batch = []; bytes = 0; }
    batch.push(r); bytes += n;
  }
  if (batch.length) await send(batch);
  return sum;
}

/** Asks how long (and on which display, when there are several) and puts the recipe on. */
function showRecipe(r, panels) {
  const last = localStorage.getItem('rahmen.recipe.panel') || '';
  const card = sheet(`<div class="spread"><h2>${esc(r.title)}</h2><button id="cl">${t('Cancel', 'Abbrechen')}</button></div>
    ${panels.length > 1 ? `<label class="field">${t('On which display', 'Auf welchem Display')}<select id="rpanel"><option value="">${t('All of them', 'Auf allen')}</option>${panels.map((p) => `<option value="${esc(p.device.device_id)}" ${p.device.device_id === last ? 'selected' : ''}>${esc(p.device.name || p.model || p.device.device_id)}</option>`).join('')}</select></label>` : ''}
    <label class="field">${t('For how long', 'Wie lange')}<select id="rhours">${[1, 2, 3, 4, 6, 12].map((h) => `<option value="${h}" ${h === 3 ? 'selected' : ''}>${t(`${h} ${h === 1 ? 'hour' : 'hours'}`, `${h} ${h === 1 ? 'Stunde' : 'Stunden'}`)}</option>`).join('')}</select></label>
    <button class="primary big" id="rgo">${t('Show on the display', 'Auf dem Display zeigen')}</button>`);
  $('#cl', card).onclick = closeSheet;
  $('#rgo', card).onclick = async () => {
    const panel = $('#rpanel', card) ? $('#rpanel', card).value : '';
    try {
      await working($('#rgo', card), () => op('recipes_show', { id: r.id, hours: +$('#rhours', card).value, ...(panel ? { panel } : {}) }));
      if ($('#rpanel', card)) localStorage.setItem('rahmen.recipe.panel', panel);
      closeSheet();
      toast(t('Ready. Now press the button on the display.', 'Bereit. Jetzt den Knopf am Display drücken.'), 6000);
      if (location.hash === '#/jetzt') route(); else location.hash = '#/jetzt';
    } catch (e) { fail(e); }
  };
}

routes.rezept = async (id) => {
  const isNew = id === 'neu';
  const [{ recipes, plan }, s] = await Promise.all([op('recipes_list'), api('/api/state')]);
  const r = isNew ? { title: '', note: '', ingredients: '', steps: '' } : recipes.find((x) => x.id === +id);
  if (!r) { location.hash = '#/rezepte'; return; }
  view.innerHTML = `<div class="spread"><a class="btn" href="#/rezepte">${t('‹ Recipes', '‹ Rezepte')}</a><button ${isNew ? 'class="primary"' : ''} id="rsave">${t('Save', 'Speichern')}</button></div>
    <h1>${isNew ? t('New recipe', 'Neues Rezept') : esc(r.title)}</h1>
    ${isNew ? '' : `${r.source ? `<p class="small muted">${t('From', 'Von')} <a href="${esc(r.source)}" target="_blank" rel="noopener noreferrer">${esc(new URL(r.source).hostname.replace(/^www\./, ''))}</a></p>` : ''}
    <button class="primary big" id="rshow">${t('Show on the display', 'Auf dem Display zeigen')}</button><button class="btn big" id="rplan">${t('Plan for a day', 'Für einen Tag einplanen')}</button><div id="rprev"></div>`}
    <section class="card">
      <label class="field">${t('Name', 'Name')}<input type="text" id="r-title" maxlength="80" value="${esc(r.title)}" placeholder="${t('Pancakes', 'Pfannkuchen')}"></label>
      <label class="field">${t('Servings, time, oven (optional)', 'Portionen, Zeit, Ofen (optional)')}<input type="text" id="r-note" maxlength="120" value="${esc(r.note)}" placeholder="${t('4 servings · 30 minutes', '4 Portionen · 30 Minuten')}"></label>
      <label class="field">${t('Ingredients, one per line', 'Zutaten, eine je Zeile')}<textarea id="r-ingredients" rows="8" maxlength="4000">${esc(r.ingredients)}</textarea></label>
      <label class="field">${t('Steps, one per line', 'Schritte, einer je Zeile')}<textarea id="r-steps" rows="10" maxlength="12000">${esc(r.steps)}</textarea></label>
      <p class="small muted">${t('The steps are numbered by themselves. A line ending in a colon becomes a heading (“For the sauce:”).', 'Die Schritte bekommen ihre Nummern von selbst. Eine Zeile mit Doppelpunkt am Ende wird zur Überschrift („Für die Soße:“).')}</p>
    </section>
    ${isNew ? '' : `<div class="row"><button class="danger" id="rdel">${t('Delete', 'Löschen')}</button></div>`}`;
  const read = () => Object.fromEntries(['title', 'note', 'ingredients', 'steps'].map((k) => [k, $(`#r-${k}`).value]));
  const changed = () => { const now = read(); return Object.keys(now).some((k) => now[k] !== r[k]); };
  const save = () => op('recipes_set', isNew ? read() : { id: r.id, ...read() });
  $('#rsave').onclick = async () => {
    try {
      const saved = await working($('#rsave'), save);
      toast(t('Saved', 'Gespeichert'));
      if (isNew) location.replace(`#/rezept/${saved.id}`); else route();
    } catch (e) { fail(e); }
  };
  if (isNew) return;
  $('#rshow').onclick = async () => { try { showRecipe(changed() ? await working($('#rshow'), save) : r, s.panels); } catch (e) { fail(e); } };
  $('#rplan').onclick = () => planRecipe(r, plan);
  $('#rdel').onclick = async () => {
    if (!confirm(t(`Delete “${r.title}”?`, `„${r.title}“ löschen?`))) return;
    try { await op('recipes_delete', { id: r.id }); toast(t('Deleted', 'Gelöscht')); location.hash = '#/rezepte'; } catch (e) { fail(e); }
  };
  const last = localStorage.getItem('rahmen.recipe.panel') || '';
  const panel = s.panels.some((p) => p.device.device_id === last) ? last : (s.panel || { device: {} }).device.device_id;
  try {
    const src = await opImage('recipes_preview', { id: r.id, ...(panel ? { panel } : {}) });
    if ($('#rprev')) $('#rprev').innerHTML = `<p class="small muted">${t('On the display (as saved)', 'Auf dem Display (wie gespeichert)')}</p>${previewImg(src)}`;
  } catch (e) { fail(e); }
};

// -- Programm ---------------------------------------------------------------------
const slotsWaiting = new Map(); // slot key -> the photo chosen (or null), until the server answers
routes.programm = async () => {
  const [p, occ] = await Promise.all([api('/api/programme?days=7'), api('/api/occasions')]);
  const kinds = { weekend: t('Weekend', 'Wochenende'), holiday: t('Holiday', 'Feiertag'), vacation: t('Vacation', 'Urlaub') };
  let html = `<div class="spread"><h1>${t('Schedule', 'Programm')}</h1></div>
    <p class="small muted">${t('The next 7 days. <b>↻</b> picks another picture, <b>📌</b> keeps one. Tap to choose yourself.', 'Die nächsten 7 Tage. <b>↻</b> wählt ein anderes Bild, <b>📌</b> hält eins fest. Antippen, um selbst zu wählen.')}</p>`;
  if (p.paused) html += `<div class="warn">${t('Paused: the frame keeps its picture.', 'Pausiert: Der Rahmen behält sein Bild.')}</div>`;
  if (!p.days.length) html += `<div class="hint">${t('No changes planned. Add times under <a href="#/zeitplan">Settings › Times</a>.', 'Keine Termine. Lege unter <a href="#/zeitplan">Einstellungen › Zeitplan</a> Uhrzeiten an.')}</div>`;
  for (const d of p.days) {
    const badge = d.kind !== 'weekday' ? `<span class="badge ${d.kind === 'weekend' ? '' : 'blue'}">${esc(d.label || kinds[d.kind])}</span>` : '';
    html += `<section class="day"><div class="row"><h2>${esc(d.day)}</h2>${badge}</div>`;
    for (const s of d.slots) {
      const ph = s.photo;
      const sub = s.occasion ? `🎉 ${esc(s.occasion.name)}` : s.pinned ? t('kept', 'festgehalten') : t('Mix', 'Mix');
      html += `<div class="slot ${s.pinned ? 'pinned' : ''} ${s.served ? 'served' : ''}" data-slot="${s.key}">
        <span class="time">${s.time}</span>
        ${ph ? `<img class="thumb" src="${ph.thumb}" alt="">` : '<div class="thumb"></div>'}
        <div class="grow"><div class="small" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${ph ? esc(ph.filename) : t('no picture', 'kein Bild')}</div><div class="small muted">${sub}</div></div>
        ${s.served ? `<span class="small muted">${t('on the frame', 'am Rahmen')}</span>` : `<div class="actions">
          <button class="icon" data-act="reroll" aria-label="${t('Another picture', 'Anderes Bild')}">↻</button>
          <button class="icon ${s.pinned ? 'on' : ''}" data-act="${s.pinned ? 'unpin' : 'pin'}" aria-label="${s.pinned ? t('Release', 'Loslassen') : t('Keep', 'Festhalten')}">📌</button></div>`}
      </div>`;
    }
    html += '</section>';
  }
  html += `<section class="stack"><div class="spread"><h2>${t('Occasions', 'Anlässe')}</h2></div>`;
  if (!occ.occasions.length) html += `<p class="small muted">${t('Birthdays and anniversaries: on the day, the chosen picture comes in the morning.', 'Geburtstage und Jahrestage: An dem Tag kommt morgens das gewählte Bild.')}</p>`;
  for (const o of occ.occasions) {
    const date = t(`${o.day}/${o.month}${o.year ? '/' + o.year : ' · every year'}`, `${o.day}.${o.month}.${o.year ? o.year : ' · jedes Jahr'}`);
    html += `<div class="slot" data-occ="${o.id}">
      ${o.photo ? `<img class="thumb" src="${o.photo.thumb}" alt="">` : '<div class="thumb"></div>'}
      <div class="grow"><b>${esc(o.name)}</b><div class="small muted">${date}${o.enabled ? '' : t(' · off', ' · aus')}</div></div>
      <span aria-hidden="true" class="muted">›</span></div>`;
  }
  html += `</section><button class="primary fab" id="newocc">${t('＋ Occasion', '＋ Anlass')}</button>`;
  view.innerHTML = html;

  // A change shows in its row at once, with a spinner until the server has it; then the
  // page is drawn anew from the server (or put back, if it refused).
  const pending = (row, photo) => {
    row.classList.add('pending');
    if (photo) {
      row.classList.add('pinned');
      const th = $('.thumb', row);
      if (th) th.outerHTML = `<img class="thumb" src="${photo.thumb}" alt="">`;
      const [name, sub] = $$('.grow .small', row);
      if (name) name.textContent = photo.filename;
      if (sub) sub.textContent = t('kept', 'festgehalten');
    }
    const acts = $('.actions', row);
    if (acts) acts.innerHTML = `<span class="spinner" role="status" aria-label="${t('Saving …', 'Wird gespeichert …')}"></span>`;
  };
  const change = async (row, action, photo) => {
    const key = row.dataset.slot;
    slotsWaiting.set(key, photo);
    pending(row, photo);
    try {
      await api(`/api/slots/${key}/${action}`, photo ? { method: 'POST', json: { photo_id: photo.id } } : { method: 'POST' });
      if (photo) toast(t('Kept', 'Festgehalten'));
    } catch (err) { fail(err); }
    slotsWaiting.delete(key);
    route();
  };
  $$('[data-slot]').forEach((row) => {
    const key = row.dataset.slot;
    if (slotsWaiting.has(key)) pending(row, slotsWaiting.get(key));
    row.onclick = async (e) => {
      if (row.classList.contains('pending')) return;
      const btn = e.target.closest('[data-act]');
      if (btn) {
        e.stopPropagation();
        change(row, btn.dataset.act, null);
        return;
      }
      if (row.classList.contains('served')) return;
      const photo = await pickPhoto(t('Picture for ' + key.replace('T', ' at ').slice(5), 'Bild für ' + key.replace('T', ' um ').slice(5)));
      if (photo == null) return;
      change(row, 'pin', photo);
    };
  });
  $$('[data-occ]').forEach((row) => row.onclick = () => occasionSheet(occ.occasions.find((o) => o.id == row.dataset.occ)));
  $('#newocc').onclick = () => occasionSheet(null);
};

/** A sheet with the photo grid; resolves to the picked photo ({id, thumb, filename, …}), or null. */
function pickPhoto(title) {
  return new Promise(async (resolve) => {
    const { photos } = await api('/api/photos?view=all');
    let done = false;
    const card = sheet(`<div class="spread"><h2>${esc(title)}</h2><button id="cl">${t('Cancel', 'Abbrechen')}</button></div>
      ${photos.length ? '' : `<p class="muted">${t('No pictures yet.', 'Noch keine Bilder.')}</p>`}
      <div class="grid">${photos.map((p) => `<button class="cell ${p.enabled ? '' : 'off'}" data-id="${p.id}"><img loading="lazy" src="${p.thumb}" alt="${esc(p.filename)}"></button>`).join('')}</div>`);
    const finish = (v) => { if (done) return; done = true; closeSheet(); resolve(v); };
    $('#cl', card).onclick = () => finish(null);
    $$('[data-id]', card).forEach((b) => b.onclick = () => finish(photos.find((p) => p.id === Number(b.dataset.id)) || null));
    $('#sheet').onclick = (e) => { if (e.target.id === 'sheet') finish(null); };
  });
}

function occasionSheet(o, isNew = !o) {
  const now = new Date();
  o = o || { name: '', month: now.getMonth() + 1, day: now.getDate(), year: null, photo_id: null, photo: null, text: '', enabled: true };
  const y = o.year || now.getFullYear();
  const dateVal = `${y}-${String(o.month).padStart(2, '0')}-${String(o.day).padStart(2, '0')}`;
  const card = sheet(`
    <div class="spread"><h2>${isNew ? t('New occasion', 'Neuer Anlass') : t('Occasion', 'Anlass')}</h2><button id="cl">${t('Close', 'Schließen')}</button></div>
    <label class="field">${t('Name', 'Name')}<input type="text" id="o-name" value="${esc(o.name)}" placeholder="${t('e.g. Mia’s birthday', 'z. B. Geburtstag Mia')}"></label>
    <label class="field">${t('Date', 'Datum')}<input type="date" id="o-date" value="${dateVal}"></label>
    <label class="switch"><span>${t('Every year', 'Jedes Jahr')}</span><input type="checkbox" id="o-yearly" ${o.year ? '' : 'checked'}></label>
    <div class="row">${o.photo ? `<img class="thumb" src="${o.photo.thumb}" alt="">` : '<div class="thumb"></div>'}<button id="o-pick">${o.photo_id ? t('Another picture', 'Anderes Bild') : t('Choose picture', 'Bild wählen')}</button></div>
    <label class="field">${t('Text line (optional)', 'Textzeile (optional)')}<input type="text" id="o-text" maxlength="80" value="${esc(o.text)}" placeholder="${t('Happy birthday, Mia!', 'Alles Gute, Mia!')}"></label>
    <p class="small muted">${t('On the day, the frame shows this picture at the first change. The text line is already saved; it will appear on the picture together with the info tiles in a later step.', 'An dem Tag zeigt der Rahmen beim ersten Wechsel dieses Bild. Die Textzeile wird schon gespeichert; aufs Bild kommt sie mit den Info-Kacheln im nächsten Schritt.')}</p>
    <label class="switch"><span>${t('Active', 'Aktiv')}</span><input type="checkbox" id="o-on" ${o.enabled ? 'checked' : ''}></label>
    <div class="row">${isNew ? '' : `<button class="danger" id="o-del">${t('Delete', 'Löschen')}</button>`}<button class="primary grow" id="o-save">${t('Save', 'Speichern')}</button></div>`);
  const read = () => {
    const [yy, mm, dd] = $('#o-date', card).value.split('-').map(Number);
    return { ...o, name: $('#o-name', card).value.trim(), month: mm, day: dd, year: $('#o-yearly', card).checked ? null : yy,
      text: $('#o-text', card).value, enabled: $('#o-on', card).checked };
  };
  $('#cl', card).onclick = closeSheet;
  $('#o-pick', card).onclick = async () => {
    const cur = read();
    const picked = await pickPhoto(t('Picture for the occasion', 'Bild für den Anlass'));
    if (picked) { cur.photo_id = picked.id; cur.photo = { thumb: picked.thumb }; }
    occasionSheet(cur, isNew);
  };
  $('#o-save', card).onclick = async () => {
    if (!/^\d{4}-\d{2}-\d{2}$/.test($('#o-date', card).value)) { toast(t('Please enter a date.', 'Bitte ein Datum angeben.')); return; }
    const b = read();
    const body = { name: b.name, month: b.month, day: b.day, year: b.year, photo_id: b.photo_id, text: b.text, enabled: b.enabled };
    try {
      await working($('#o-save', card), () => api(isNew ? '/api/occasions' : `/api/occasions/${o.id}`, { method: isNew ? 'POST' : 'PUT', json: body }), t('Saving …', 'Wird gespeichert …'));
      closeSheet(); toast(t('Saved', 'Gespeichert')); route();
    } catch (e) { fail(e); }
  };
  const del = $('#o-del', card);
  if (del) del.onclick = async () => {
    if (!confirm(t('Delete occasion?', 'Anlass löschen?'))) return;
    try { await working(del, () => api(`/api/occasions/${o.id}`, { method: 'DELETE' })); closeSheet(); route(); } catch (e) { fail(e); }
  };
}

// -- Bilder -----------------------------------------------------------------------
routes.bilder = async (_arg, params) => {
  const v = params.get('view') || 'all';
  // back from sharing on the phone: say what happened, and keep saying it (a toast is easy to miss)
  let shareNote = '';
  if (params.get('added')) {
    const n = Number(params.get('added')), x = Number(params.get('existing') || 0), e = Number(params.get('errors') || 0);
    const text = !n && x && !e
      ? t(`Already there: ${x === 1 ? 'this picture is' : 'these pictures are'} in the library already.`, `Schon da: ${x === 1 ? 'dieses Bild ist' : 'diese Bilder sind'} bereits in der Sammlung.`)
      : !n && !x && !e ? t('Nothing arrived: the share contained neither a picture nor a link.', 'Nichts angekommen: Es war weder ein Bild noch ein Link dabei.')
      : uploadSummary(n, x, e);
    shareNote = `<p class="${e || (!n && !x) ? 'warn' : 'hint'}">${text}</p>`;
    history.replaceState(null, '', '#/bilder');
  }
  const { photos } = await api('/api/photos?view=' + v);
  const waiting = v === 'all' ? (await api('/api/photos?view=unreviewed')).photos.length : 0;
  const chips = [['all', t('All', 'Alle')], ['favorites', t('Favorites', 'Favoriten')], ['off', t('Paused', 'Pausiert')], ['trash', t('Trash', 'Papierkorb')]]
    .map(([k, l]) => `<a class="btn chip ${k === v ? 'on' : ''}" href="#/bilder?view=${k}">${l}</a>`).join('');
  const empty = {
    all: t('No pictures yet. Upload some, or share them from Google Photos to the frame.', 'Noch keine Bilder. Lade welche hoch, oder teile sie aus Google Fotos an den Rahmen.'),
    favorites: t('No favorites. Favorites come up three times as often.', 'Keine Favoriten. Favoriten kommen dreimal so oft dran.'),
    off: t('Nothing paused.', 'Nichts pausiert.'), trash: t('The trash is empty. Deleted pictures stay here for 30 days.', 'Der Papierkorb ist leer. Gelöschtes bleibt hier 30 Tage.'),
  }[v];
  view.innerHTML = `
    <div class="spread"><h1>${t('Pictures', 'Bilder')}</h1><div class="row"><button id="addcam">${t('＋ Webcam', '＋ Webcam')}</button><button class="primary" id="add">${t('＋ Add', '＋ Hinzufügen')}</button></div></div>
    <p class="small muted drop-hint">${t('Or just drag pictures onto this page, as many as you like.', 'Oder Bilder einfach auf diese Seite ziehen, gern viele auf einmal.')}</p>
    ${shareNote}
    <div class="chips">${chips}</div>
    ${waiting ? `<a class="hint spread" href="#/ausschnitte"><span>${t(`${nPics(waiting)} waiting for cutouts`, `${waiting} ${waiting === 1 ? 'Bild wartet' : 'Bilder warten'} auf Ausschnitte`)}</span><b>${t('Choose ›', 'Auswählen ›')}</b></a>` : ''}
    ${photos.length ? `<p class="small muted">${nPics(photos.length)}</p>` : `<p class="hint">${empty}</p>`}
    <div class="grid">${photos.map((p) => `<a href="#/bild/${p.id}" class="${p.enabled ? '' : 'off'} ${p.favorite ? 'fav' : ''} ${p.webcam ? 'cam' : ''}"><img loading="lazy" src="${p.thumb}" alt="${esc(p.filename)}"></a>`).join('')}</div>`;
  $('#add').onclick = pickFiles;
  $('#addcam').onclick = () => webcamSheet();
};

// -- Webcams (issue #8): a still-image address the household chose ---------------------
const CAM_WHEN = () => [
  ['empty', t('Only when there are no pictures', 'Nur wenn keine Bilder da sind'), t('Comes up while no picture of your own is in rotation.', 'Kommt dran, solange kein eigenes Bild im Wechsel ist.')],
  ['trip', t('On holiday days', 'An Urlaubstagen'), t('On the days of a holiday (Info › Holidays) it comes before the photos.', 'An den Tagen eines Urlaubs (Infos › Urlaube) kommt sie vor den Fotos dran.')],
  ['always', t('In turn with the photos', 'Im Wechsel mit den Fotos'), t('Comes up like one of the photos.', 'Kommt dran wie eines der Fotos.')],
];
function camWhenField(cur) {
  return `<label class="field">${t('When it comes up', 'Wann sie drankommt')}<select id="camwhen">${CAM_WHEN().map(([k, l]) => `<option value="${k}" ${k === cur ? 'selected' : ''}>${l}</option>`).join('')}</select></label>
    <p class="small muted" id="camwhenhint">${(CAM_WHEN().find(([k]) => k === cur) || CAM_WHEN()[0])[2]}</p>`;
}
function wireCamWhen(card) {
  const s = $('#camwhen', card);
  s.onchange = () => { $('#camwhenhint', card).textContent = CAM_WHEN().find(([k]) => k === s.value)[2]; };
}
function camStatus(cam) {
  if (cam.error) return `<p class="warn">${t('Last fetch failed: ', 'Letzter Abruf ging nicht: ')}${esc(cam.error)}</p>`;
  const when = cam.fetched_at ? `${fmtDay(cam.fetched_at)} ${fmtTime(cam.fetched_at)}` : '–';
  return `<p class="small muted">${t('Picture from ', 'Bild von ')}${when}${cam.dark ? t(' · too dark: a photo is shown instead', ' · zu dunkel: es kommt stattdessen ein Foto') : ''}. ${t('Fetched again shortly before it is due on the frame.', 'Wird kurz vor dem Termin auf dem Rahmen neu geholt.')}</p>`;
}
function webcamSheet() {
  sheet(`<h2>${t('Add webcam', 'Webcam hinzufügen')}</h2>
    <p class="small muted">${t('The address of a webcam\'s still image that always shows the current picture (often ending in .jpg, e.g. …/current/1920.jpg) – not the webcam\'s page. In the browser: long-press or right-click the webcam picture and choose "Copy image address". Only use cameras whose operator allows it.', 'Die Adresse des Standbilds einer Webcam, die immer das aktuelle Bild zeigt (endet oft auf .jpg, etwa …/current/1920.jpg) – nicht die Seite der Webcam. Im Browser: lange auf das Webcam-Bild drücken oder Rechtsklick, dann „Bildadresse kopieren“. Nur Kameras nehmen, deren Betreiber das erlaubt.')}</p>
    <label class="field">${t('Address of the picture', 'Adresse des Bilds')}<input id="camurl" type="url" inputmode="url" placeholder="https://…/current.jpg" autocomplete="off"></label>
    <label class="field">${t('Name on the picture', 'Name im Bild')}<input id="camname" placeholder="${t('e.g. Summit station', 'z. B. Gipfelstation')}" maxlength="60"></label>
    ${camWhenField('empty')}
    <div class="row"><button class="grow" id="camcancel">${t('Cancel', 'Abbrechen')}</button><button class="primary grow" id="camsave">${t('Add', 'Hinzufügen')}</button></div>`, (card) => {
    wireCamWhen(card);
    $('#camcancel', card).onclick = closeSheet;
    $('#camsave', card).onclick = async (e) => {
      e.target.disabled = true; e.target.textContent = t('Fetching …', 'Wird geholt …');
      try {
        const p = await api('/api/webcams', { method: 'POST', json: { url: $('#camurl', card).value, name: $('#camname', card).value, when: $('#camwhen', card).value } });
        closeSheet(); toast(t('Webcam added', 'Webcam hinzugefügt')); location.hash = '#/bild/' + p.id;
      } catch (err) { fail(err); e.target.disabled = false; e.target.textContent = t('Add', 'Hinzufügen'); }
    };
  });
}

// -- Bild (Ausschnitt-Editor) -------------------------------------------------------
routes.bild = async (id, params) => {
  const p = await api('/api/photos/' + id);
  const st = await api('/api/settings');
  let portrait = params.get('o') ? params.get('o') === 'portrait' : st.frame_mount.startsWith('portrait');
  const key = () => (portrait ? 'portrait' : 'landscape');
  const auto = () => p['auto_' + key()];
  let fit = p['fit_' + key()];
  let crop = { ...auto().crop };
  let tilt = p.tilt, level = null; // degrees clockwise; the angle the server suggests
  let dirty = false;

  const render = () => {
    const effective = fit === 'auto' ? auto().fit : fit;
    view.innerHTML = `
      <div class="spread"><a href="#/bilder" class="btn">${t('‹ Pictures', '‹ Bilder')}</a>
        <div class="row">
          <button class="icon ${p.favorite ? 'on' : ''}" id="fav" aria-label="${t('Favorite', 'Favorit')}">★</button>
        </div></div>
      <div class="chips">
        <button class="chip ${portrait ? 'on' : ''}" data-o="portrait">${t('Portrait', 'Hochkant')}</button>
        <button class="chip ${portrait ? '' : 'on'}" data-o="landscape">${t('Landscape', 'Quer')}</button>
        <span class="small muted" style="align-self:center">${portrait === st.frame_mount.startsWith('portrait') ? t('how your frame hangs', 'so hängt dein Rahmen') : t('in case you turn it', 'falls du ihn mal drehst')}</span>
      </div>
      <div class="editor ${effective === 'whole' ? 'whole' : ''}" id="ed"><img id="edimg" src="/photos/${p.id}/image?raw=1&v=${p.rev}" alt=""><div class="box" id="box"></div></div>
      <div class="chips">
        <button class="chip ${fit === 'auto' ? 'on' : ''}" data-fit="auto">${t('Automatic', 'Automatisch')}</button>
        <button class="chip ${fit === 'crop' ? 'on' : ''}" data-fit="crop">${t('Crop', 'Ausschnitt')}</button>
        <button class="chip ${fit === 'whole' ? 'on' : ''}" data-fit="whole">${t('Whole picture', 'Ganzes Bild')}</button>
      </div>
      <p class="small muted">${fit === 'auto'
        ? (auto().fit === 'crop' ? t('Automatic: fills the frame with this crop.', 'Automatisch: füllt den Rahmen mit diesem Ausschnitt.') : t('Automatic: shows the whole picture with a border, because too much would be cut off otherwise.', 'Automatisch: zeigt das ganze Bild mit Rand, weil sonst zu viel fehlen würde.'))
        : fit === 'crop' ? t('Move the box, make it bigger or smaller with the slider.', 'Rahmen verschieben, mit dem Regler größer oder kleiner.') : t('The whole picture, with a white border. That is where the info will go later.', 'Das ganze Bild, mit weißem Rand. Dort kommen später die Infos hin.')}</p>
      ${effective === 'crop' ? `<label class="field">${t('Size of the crop', 'Größe des Ausschnitts')}<input type="range" id="zoom" min="20" max="100" value="${Math.round(Math.max(crop.w, crop.h) * 100)}"></label>` : ''}
      ${p.webcam ? '' : `<label class="field"><span>${t('Straighten', 'Gerade richten')} <b id="tiltv"></b></span><input type="range" id="tilt" min="-10" max="10" step="0.1" value="${tilt}"></label>
      <div class="chips" id="tilts"></div>`}
      <div class="row"><button class="grow" id="preview">${t('Preview on the frame', 'Vorschau auf dem Rahmen')}</button><button class="primary grow" id="save" ${dirty ? '' : 'disabled'}>${t('Save', 'Speichern')}</button></div>
      <div id="pv"></div>
      ${p.webcam ? `<section class="card tight stack" id="cam">
        <b>${t('Webcam', 'Webcam')}</b>
        ${camStatus(p.webcam)}
        <label class="field">${t('Name on the picture', 'Name im Bild')}<input id="camname" value="${esc(p.filename)}" maxlength="60"></label>
        <label class="field">${t('Address of the picture', 'Adresse des Bilds')}<input id="camurl" type="url" value="${esc(p.webcam.url)}" autocomplete="off"></label>
        ${camWhenField(p.webcam.when)}
        <div class="row"><button class="grow" id="camfetch">${t('Fetch now', 'Jetzt holen')}</button><button class="primary grow" id="camsave">${t('Save', 'Speichern')}</button></div>
      </section>` : ''}
      <section class="card tight stack">
        <label class="switch"><span>${t('In rotation', 'Im Wechsel')}</span><input type="checkbox" id="en" ${p.enabled ? 'checked' : ''}></label>
        <div class="row wrap">
          <button id="next">${t('Show next', 'Als Nächstes zeigen')}</button>
          ${p.deleted_at ? `<button id="restore">${t('Restore', 'Wiederherstellen')}</button>` : `<button class="danger" id="del">${t('Move to trash', 'In den Papierkorb')}</button>`}
        </div>
        <p class="small muted">${esc(p.filename)} · ${p.width}×${p.height}${p.taken_at ? t(' · taken ', ' · aufgenommen ') + new Date(p.taken_at).toLocaleDateString(LOCALE) : ''}${p.added_by ? t(' · by ', ' · von ') + esc(p.added_by) : ''} · ${t(`shown ${p.show_count}×`, `${p.show_count}× gezeigt`)}</p>
      </section>
      <section class="card tight stack">
        <div class="spread"><b>${t('Cutouts', 'Ausschnitte')}</b><a class="btn" href="#/ausschnitte?ids=${p.id}">${t('See suggestions', 'Vorschläge ansehen')}</a></div>
        <div class="cuts" id="cuts"><span class="small muted">…</span></div>
      </section>`;
    wire();
    api(`/api/photos/${p.id}/cutouts`).then(({ formats, cutouts }) => {
      const chosen = cutouts.filter((c) => c.chosen);
      const el = $('#cuts');
      if (!el) return;
      el.innerHTML = chosen.length
        ? chosen.map((c) => { const f = formats.find((x) => x.key === c.format); return `<div class="cut" style="aspect-ratio:${f.ratio};${cutStyle(p, c.crop)}" title="${f.label}"><span class="tag">${f.label}</span></div>`; }).join('')
        : `<span class="small muted">${t('None chosen yet: the frame uses the automatic crop.', 'Noch keiner gewählt: der Rahmen nimmt den automatischen Ausschnitt.')}</span>`;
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
  // what the server makes of it: turned, and enlarged until no corner is empty
  const turn = () => {
    const img = $('#edimg'), a = Math.abs(tilt) * Math.PI / 180, W = p.width, H = p.height;
    const left = Math.min(W / (W * Math.cos(a) + H * Math.sin(a)), H / (W * Math.sin(a) + H * Math.cos(a)));
    if (img) img.style.transform = tilt ? `rotate(${tilt}deg) scale(${1 / left})` : '';
    if (!$('#tilt')) return;
    const deg = (v) => Math.abs(v).toLocaleString(LOCALE, { maximumFractionDigits: 1 }) + '°' + (v > 0 ? ' ↻' : v < 0 ? ' ↺' : '');
    $('#tiltv').textContent = deg(tilt);
    $('#tilt').value = tilt;
    $('#tilts').innerHTML = (level !== null && Math.abs(level - tilt) > 0.3 ? `<button class="chip" data-tilt="${level}">${t(`Level the horizon: ${deg(level)}`, `Horizont ausrichten: ${deg(level)}`)}</button>` : '')
      + (tilt ? `<button class="chip" data-tilt="0">${t('Not turned', 'Nicht gedreht')}</button>` : '');
    $$('#tilts [data-tilt]').forEach((b) => b.onclick = () => { tilt = +b.dataset.tilt; turn(); markDirty(); });
  };
  const markDirty = () => { dirty = true; const s = $('#save'); if (s) s.disabled = false; };

  function wire() {
    const img = $('#edimg');
    turn();
    if ($('#tilt')) $('#tilt').oninput = (e) => { tilt = +e.target.value; turn(); markDirty(); };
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
      if (dirty && !confirm(t('Discard changes?', 'Änderungen verwerfen?'))) return;
      portrait = b.dataset.o === 'portrait'; fit = p['fit_' + key()]; crop = { ...auto().crop }; tilt = p.tilt; dirty = false; render();
    });
    $('#save').onclick = async () => {
      const body = { ['fit_' + key()]: fit, ['crop_' + key()]: fit === 'crop' ? crop : null };
      if (!p.webcam) body.tilt = tilt;
      try { Object.assign(p, await api('/api/photos/' + p.id, { method: 'PATCH', json: body })); tilt = p.tilt; crop = { ...auto().crop }; dirty = false; toast(t('Saved', 'Gespeichert')); render(); } catch (e) { fail(e); }
    };
    $('#preview').onclick = async () => {
      if (dirty) await $('#save').onclick();
      $('#pv').innerHTML = `<div class="row small muted"><span class="spinner"></span> ${t('Computing (a few seconds on the Pi) …', 'Wird berechnet (auf dem Pi ein paar Sekunden) …')}</div>`;
      const url = `/photos/${p.id}/preview?orientation=${key()}&t=${Date.now()}`;
      const im = new Image();
      im.onload = () => { $('#pv').innerHTML = ''; const f = document.createElement('div'); f.className = 'frame ' + key(); f.appendChild(im); $('#pv').appendChild(f); };
      im.onerror = () => { $('#pv').innerHTML = `<p class="warn">${t('Preview failed.', 'Vorschau ging nicht.')}</p>`; };
      im.src = url;
    };
    $('#fav').onclick = async () => { Object.assign(p, await api('/api/photos/' + p.id, { method: 'PATCH', json: { favorite: !p.favorite } })); render(); };
    $('#en').onchange = async (e) => { Object.assign(p, await api('/api/photos/' + p.id, { method: 'PATCH', json: { enabled: e.target.checked } })); toast(p.enabled ? t('Back in rotation', 'Wieder im Wechsel') : t('Paused', 'Pausiert')); };
    $('#next').onclick = async (e) => {
      try { const r = await working(e.currentTarget, () => api(`/api/photos/${p.id}/next`, { method: 'POST' })); toast(t(`Coming ${r.day.toLowerCase()} at ${r.time}`, `Kommt ${r.day.toLowerCase()} um ${r.time}`)); } catch (e) { fail(e); }
    };
    const cam = $('#cam');
    if (cam) {
      wireCamWhen(cam);
      const busy = (b, on, label) => { b.disabled = on; b.textContent = label; };
      $('#camfetch').onclick = async (e) => {
        busy(e.target, true, t('Fetching …', 'Wird geholt …'));
        try { Object.assign(p, await api(`/api/webcams/${p.id}/refresh`, { method: 'POST' })); toast(t('Fetched', 'Geholt')); render(); }
        catch (err) { fail(err); try { Object.assign(p, await api('/api/photos/' + p.id)); } catch (_) { /* keep what we have */ } render(); }
      };
      $('#camsave').onclick = async (e) => {
        busy(e.target, true, t('Saving …', 'Wird gespeichert …'));
        const body = { name: $('#camname').value, url: $('#camurl').value, when: $('#camwhen').value };
        try { Object.assign(p, await api(`/api/webcams/${p.id}`, { method: 'PATCH', json: body })); toast(t('Saved', 'Gespeichert')); render(); }
        catch (err) { fail(err); busy(e.target, false, t('Save', 'Speichern')); }
      };
    }
    const del = $('#del');
    if (del) del.onclick = async () => { await api('/api/photos/' + p.id, { method: 'DELETE' }); toast(t('In the trash (30 days)', 'Im Papierkorb (30 Tage)')); location.hash = '#/bilder'; };
    const res = $('#restore');
    if (res) res.onclick = async () => { await api(`/api/photos/${p.id}/restore`, { method: 'POST' }); toast(t('Restored', 'Wiederhergestellt')); routes.bild(id, params); };
  }
  window.onresize = place;
  render();
  // looking for a horizon takes a moment on a Pi: the page does not wait for it
  if (!p.webcam) api(`/api/photos/${p.id}/tilt`).then((r) => { level = r.suggestion; if ($(`#edimg[src^="/photos/${p.id}/"]`)) turn(); }).catch(() => {});
};

// -- settings pages: shared frame ---------------------------------------------------
/**
 * A page that edits part of the settings: back link, title, its own Speichern.
 * `body(ctx)` returns the HTML, `wire(ctx)` sets the handlers; both run again on every
 * render, so handlers always see the current `ctx.s` (after a save it is the server's copy).
 * ctx: s (settings), data (the whole GET reply), touch() marks dirty, redraw() marks dirty
 * and draws again, draw() only draws again, status (info sources, when `status` is set).
 */
async function settingsPage({ back, backLabel, title, intro = '', body, wire = () => {}, status = false, savedMsg = t('Saved.', 'Gespeichert.') }) {
  const [data, st] = await Promise.all([api('/api/settings'), status ? api('/api/info/status') : null]);
  const ctx = { data, s: data.settings, status: st ? st.sources : [], dirty: false };
  ctx.touch = () => { ctx.dirty = true; const b = $('#save'); if (b) b.disabled = false; };
  ctx.redraw = () => { ctx.dirty = true; draw(); };
  ctx.draw = () => draw();
  const draw = () => {
    const y = window.scrollY;
    const rows = status ? ctx.status.filter((x) => status(x, ctx)) : [];
    view.innerHTML = `
      <div class="spread"><a href="${back}" class="btn">‹ ${backLabel}</a><button class="primary" id="save" ${ctx.dirty ? '' : 'disabled'}>${t('Save', 'Speichern')}</button></div>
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
  const when = x.ok_at ? t(`fetched ${ago(x.ok_at)}`, `geholt ${ago(x.ok_at)}`) : t('not fetched yet', 'noch nicht geholt');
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
  const mount = (data.mounts.find((m) => m.id === data.frame_mount) || {}).label || data.frame_mount;
  const day = Date.now() / 1000 - 86400;
  const problems = log.events.filter((e) => e.level === 'error' && e.at > day).length;
  let html = `<h1>${t('Settings', 'Einstellungen')}</h1>`;
  for (const d of st.pending) {
    html += pendingCard(d);
  }
  html += `<section class="card tight stack">`;
  if (panel) {
    const d = panel.device;
    html += `<div class="spread"><b>${esc(d.name || d.device_id)}</b>${panel.battery != null ? `<span class="pill">${batteryIcon(panel.battery)} ${Math.round(panel.battery)} %${panel.charging ? t(' · charging', ' · lädt') : ''}</span>` : ''}</div>
      <div class="small muted">${t('Last checked in', 'Zuletzt gemeldet')} ${d.last_seen ? ago(d.last_seen) : '–'}${d.next_wake ? t(` · wakes up ${when(d.next_wake)}`, ` · wacht ${when(d.next_wake)} auf`) : ''}</div>
      ${panel.missed_wake ? `<div class="warn">${t(`The frame did not check in at its planned wake-up time ${when(d.next_wake)}. Check Wi-Fi and power of frame and server; a short press on the button on the frame wakes it up.`, `Zur geplanten Weckzeit ${when(d.next_wake)} hat sich der Rahmen nicht gemeldet. Prüfe WLAN und Strom von Rahmen und Server; ein kurzer Druck auf die Taste am Rahmen weckt ihn.`)}</div>` : ''}`;
  } else {
    html += `<a href="#/rahmen" class="spread" style="text-decoration:none;color:inherit"><span><b>${t('No frame connected yet', 'Noch kein Rahmen verbunden')}</b><br><span class="small muted">${t('How to set it up', 'So richtest du ihn ein')}</span></span><span aria-hidden="true">›</span></a>`;
  }
  html += `<label class="switch" style="border-top:1px solid var(--line);padding-top:10px"><span>${t('Pause changes', 'Wechsel pausieren')}<br><span class="small muted">${t('The picture stays; the frame only wakes up briefly once a day.', 'Das Bild bleibt, der Rahmen wacht nur einmal am Tag kurz auf.')}</span></span><input type="checkbox" id="pause" ${s.schedule.paused ? 'checked' : ''}></label>
    </section>`;
  const times = (l) => l.map((x) => x.time).join(', ') || t('none', 'keine');
  const langName = (l) => ({ en: 'English', de: 'Deutsch' }[l] || '–');
  html += `<section class="card hub">
      ${hubRow('#/zeitplan', t('Times', 'Zeitplan'), t(`weekdays ${times(s.schedule.weekday)} · weekend ${times(s.schedule.weekend)}`, `werktags ${times(s.schedule.weekday)} · Wochenende ${times(s.schedule.weekend)}`))}
      ${hubRow('#/rahmen', t('Frame', 'Rahmen'), `${mount}${s.display.test_pattern ? t(' · test pattern on', ' · Testbild an') : ''}`)}
      ${hubRow('#/farben', t('Picture and colors', 'Bild und Farben'), t(`${s.display.background === 'black' ? 'Black' : 'White'} border · crop up to ${Math.round(s.display.auto_crop_limit * 100)} %`, `Rand ${s.display.background === 'black' ? 'schwarz' : 'weiß'} · zuschneiden bis ${Math.round(s.display.auto_crop_limit * 100)} %`))}
      ${hubRow('#/app', t('Frame app', 'Rahmen-App'), st.package ? `Version ${st.package.version}` : t('none uploaded yet', 'noch keine hochgeladen'))}
      ${hubRow('#/zugang', t('Access', 'Zugang'), t('Password, passkeys for when you are away, sign out', 'Passwort, Passkeys für unterwegs, abmelden'))}
      ${hubRow('#/sprache', 'Language / Sprache', t(`App ${langName(LANG)}${localStorage.getItem('lang') ? '' : ' (browser)'} · picture ${langName(s.language)}`, `App ${langName(LANG)}${localStorage.getItem('lang') ? '' : ' (Browser)'} · Bild ${langName(s.language)}`))}
      ${hubRow('#/version', t('Version and updates', 'Version und Updates'), t('installed version, get a new version', 'installierte Version, neue Version laden'))}
      ${hubRow('#/protokoll', t('Log', 'Protokoll'), problems ? t(`${problems} ${problems === 1 ? 'error' : 'errors'} in the last 24 hours`, `${problems} Fehler in den letzten 24 Stunden`) : t('no errors in the last 24 hours', 'keine Fehler in den letzten 24 Stunden'), problems ? 'bad' : '')}
    </section>
    <label class="field">${t('Your name (shown with your pictures)', 'Dein Name (steht bei deinen Bildern)')}<input type="text" id="who" value="${esc(localStorage.getItem('rahmen.who') || '')}" placeholder="${t('e.g. Anna', 'z. B. Anna')}"></label>`;
  view.innerHTML = html;
  $('#pause').onchange = async (e) => {
    s.schedule.paused = e.target.checked;
    try { await api('/api/settings', { method: 'PUT', json: s }); toast(s.schedule.paused ? t('Paused', 'Pausiert') : t('Changes are running again', 'Wechsel läuft wieder')); } catch (err) { fail(err); e.target.checked = !e.target.checked; }
  };
  $('#who').onchange = (e) => { localStorage.setItem('rahmen.who', e.target.value.trim()); toast(t('Noted', 'Gemerkt')); };
  $$('[data-approve]').forEach((b) => b.onclick = async () => { await api(`/api/panels/${b.dataset.approve}/approve`, { method: 'POST' }); toast(t('Connected', 'Verbunden')); route(); });
};

// -- Sprache ------------------------------------------------------------------------
// App language: this device only (localStorage). Picture and log language: the whole
// household, saved as settings.language like every other setting.
routes.sprache = () => settingsPage({
  back: '#/einstellungen', backLabel: t('Settings', 'Einstellungen'), title: 'Language / Sprache',
  savedMsg: t('Saved. The pictures are being redrawn.', 'Gespeichert. Die Bilder werden neu berechnet.'),
  body: ({ s }) => {
    const app = localStorage.getItem('lang') || '';
    const opt = (v, l, cur) => `<option value="${v}" ${v === cur ? 'selected' : ''}>${l}</option>`;
    return `
    <section class="card">
      <label class="field">${t('App language (this device)', 'Sprache der App (dieses Gerät)')}<select id="applang">
        ${opt('', t('Automatic (browser)', 'Automatisch (Browser)'), app)}${opt('en', 'English', app)}${opt('de', 'Deutsch', app)}</select></label>
      <p class="small muted">${t('Changes right away, only on this device.', 'Gilt sofort und nur auf diesem Gerät.')}</p>
    </section>
    <section class="card">
      <label class="field">${t('Language of the picture and the log (whole household)', 'Sprache auf dem Bild und im Protokoll (ganzer Haushalt)')}<select id="hhlang">
        ${s.language ? '' : opt('', '–', '')}${opt('en', 'English', s.language)}${opt('de', 'Deutsch', s.language)}</select></label>
      <p class="small muted">${t('Weekdays, weather and headings on the frame. Save at the top.', 'Wochentage, Wetter und Überschriften auf dem Rahmen. Oben speichern.')}</p>
    </section>`;
  },
  wire: (ctx) => {
    $('#applang').onchange = (e) => {
      if (e.target.value) localStorage.setItem('lang', e.target.value); else localStorage.removeItem('lang');
      location.reload();
    };
    $('#hhlang').onchange = (e) => { ctx.s.language = e.target.value; ctx.touch(); };
  },
});

// -- Zeitplan ---------------------------------------------------------------------
routes.zeitplan = () => settingsPage({
  back: '#/einstellungen', backLabel: t('Settings', 'Einstellungen'), title: t('Times', 'Zeitplan'), status: (x) => x.key.startsWith('public-'), savedMsg: t('Saved. Applies from the next wake-up.', 'Gespeichert. Gilt ab dem nächsten Aufwachen.'),
  body: ({ s, data }) => {
    const per = s.schedule.weekday.length * 5 + s.schedule.weekend.length * 2;
    const weeks = 90 / (per / 7 * 1.15 + 0.5) / 7;
    const slotRows = (which) => s.schedule[which].map((sl, i) => `
      <div class="row"><input type="time" value="${sl.time}" data-w="${which}" data-i="${i}">
        <span class="grow small muted">${i === 0 && sl.info ? t('with info', 'mit Infos') : ''}</span><button class="icon" data-del="${which}" data-i="${i}" aria-label="${t('Remove', 'Entfernen')}">✕</button></div>`).join('');
    return `
      <section class="card tight">
        <div class="spread"><b>${t(`${per} changes per week`, `${per} Wechsel pro Woche`)}</b><span class="muted">≈ ${t(`${weeks.toFixed(weeks < 10 ? 1 : 0)} weeks of battery`, `${weeks.toFixed(weeks < 10 ? 1 : 0)} Wochen Akku`)}</span></div>
        <div class="bar"><span style="width:${Math.min(100, weeks / 8 * 100)}%"></span></div>
        <p class="small muted">${t('Each wake-up costs a good 1 % of battery, no matter how much changes.', 'Jedes Aufwachen kostet gut 1 % Akku, egal wie viel sich ändert.')}</p>
      </section>
      <section class="card"><h2>${t('Weekdays', 'Werktags')}</h2>${slotRows('weekday')}<button data-add="weekday">${t('＋ Time', '＋ Uhrzeit')}</button></section>
      <section class="card"><h2>${t('Weekend', 'Wochenende')}</h2>${slotRows('weekend')}<button data-add="weekend">${t('＋ Time', '＋ Uhrzeit')}</button></section>
      <section class="card">
        <label class="switch"><span>${t('Public holidays like weekend', 'Feiertage wie Wochenende')}</span><input type="checkbox" id="hol" ${s.schedule.holidays_as_weekend ? 'checked' : ''}></label>
        <div class="row"><label class="field grow">${t('Country', 'Land')}<select id="country"><option value="${esc(s.schedule.country)}">${esc(s.schedule.country)}</option></select></label>
          <label class="field grow">${t('Region', 'Region')}<select id="state"><option value="${esc(s.schedule.state)}">${esc(s.schedule.state || t('whole country', 'ganzes Land'))}</option></select></label></div>
        <p class="small muted">${t('Public and school holidays come from OpenHolidays. Without a connection, Germany uses its built-in public holidays.', 'Feiertage und Schulferien kommen von OpenHolidays. Ohne Verbindung nimmt Deutschland seine eingebauten Feiertage.')}</p>
        <p class="small muted">${t('Vacation days come from <a href="#/infos/urlaube">Info › Vacations</a>: there, each vacation has the switch “Days like weekend”.', 'Urlaubstage kommen aus <a href="#/infos/urlaube">Infos › Urlaube</a>: dort je Urlaub der Schalter „Tage wie Wochenende“.')}</p>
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
    // the lists come from OpenHolidays, after the page is there
    const fill = async () => {
      try {
        const p = await api(`/api/holidays/places?country=${encodeURIComponent(sc.country || 'DE')}`);
        if (ctx.s.schedule !== sc) return; // saved and redrawn meanwhile: the new page fills itself
        const opt = (x, cur) => `<option value="${esc(x.id)}" ${x.id === cur ? 'selected' : ''}>${esc(x.label)}</option>`;
        const cs = p.countries.some((x) => x.id === sc.country) ? p.countries : [{ id: sc.country, label: sc.country }, ...p.countries];
        $('#country').innerHTML = cs.map((x) => opt(x, sc.country)).join('');
        const rs = [{ id: '', label: t('whole country (nationwide only)', 'ganzes Land (nur landesweite)') }, ...p.regions];
        if (sc.state && !rs.some((x) => x.id === sc.state)) rs.push({ id: sc.state, label: sc.state });
        $('#state').innerHTML = rs.map((x) => opt(x, sc.state)).join('');
      } catch (e) { fail(e); }
    };
    $('#country').onchange = (e) => {
      sc.country = e.target.value; sc.state = '';
      $('#state').innerHTML = `<option value="">${t('whole country (nationwide only)', 'ganzes Land (nur landesweite)')}</option>`;
      ctx.touch(); fill(false);
    };
    fill(false);
  },
});

// -- Rahmen -----------------------------------------------------------------------
routes.rahmen = async () => {
  const [st, data] = await Promise.all([api('/api/state'), api('/api/settings')]);
  const s = data.settings;
  let html = `<div class="spread"><a href="#/einstellungen" class="btn">${t('‹ Settings', '‹ Einstellungen')}</a><button class="primary" id="save" disabled>${t('Save', 'Speichern')}</button></div><h1>${t('Frame', 'Rahmen')}</h1>`;
  for (const d of st.pending) {
    html += pendingCard(d);
  }
  for (const p of st.panels) {
    const d = p.device;
    const pic = (d.kind || '').startsWith('picture_');
    html += `<section class="card"><div class="spread"><h2>${esc(d.name || d.device_id)}</h2>${p.battery != null ? `<span class="pill">${batteryIcon(p.battery)} ${Math.round(p.battery)} %${p.charging ? t(' · charging', ' · lädt') : ''}</span>` : ''}</div>
      <div class="small muted">${pic ? `${t('Picture address', 'Bildadresse')} · ` : ''}${p.model ? `${esc(p.model)} · ${p.own_pages ? t('shows its own pages', 'zeigt eigene Seiten') : ({ board: t('shows tiles at the frame’s times', 'zeigt Kacheln zu den Zeiten des Rahmens'), strip: t('shows the frame’s photos with a strip of tiles', 'zeigt die Bilder des Rahmens mit einem Kachelstreifen') })[p.mirror_shows] || t('shows the photos like the frame, without the information', 'zeigt die Bilder wie der Rahmen, ohne die Informationen')}<br>` : ''}${pic ? `${t('Last fetched', 'Zuletzt abgeholt')} ${d.last_seen ? ago(d.last_seen) : t('never yet', 'noch nie')}${d.ip ? ` · ${esc(d.ip)}` : ''}` : `${t('Last checked in', 'Zuletzt gemeldet')} ${d.last_seen ? ago(d.last_seen) : '–'}${d.next_wake ? t(` · next wake-up ${when(d.next_wake)}`, ` · nächstes Aufwachen ${when(d.next_wake)}`) : ''}<br>${esc(d.ip || '')} · ${p.model ? 'Firmware' : 'App'} ${esc(d.fw_version || '?')} · ${esc(d.mac || '')}`}</div>
      <div id="picbox-${esc(d.device_id)}"></div>
      ${p.missed_wake && p.model ? `<div class="warn">${t(`Did not check in at its planned wake-up time ${when(d.next_wake)}.`, `Hat sich zur geplanten Weckzeit ${when(d.next_wake)} nicht gemeldet.`)}</div>` : ''}
      <label class="field">${t('How it hangs', 'So hängt er')}<select data-mount="${esc(d.device_id)}">${data.mounts.map((m) => `<option value="${m.id}" ${m.id === p.mount ? 'selected' : ''}>${m.label}</option>`).join('')}</select></label>
      <div class="row wrap">${p.model ? `<a class="btn" href="#/panel/${esc(d.device_id)}">${t('Pages and schedule', 'Seiten und Zeitplan')}</a>` : ''}${pic ? `<button data-renew="${esc(d.device_id)}">${t('New address', 'Neue Adresse')}</button>` : ''}<button data-rename="${esc(d.device_id)}" data-name="${esc(d.name || '')}">${t('Rename', 'Umbenennen')}</button><button class="danger" data-forget="${esc(d.device_id)}" data-pic="${pic ? 1 : ''}">${t('Remove', 'Entfernen')}</button></div></section>`;
  }
  if (!st.panels.length) {
    html += `<div class="hint">${t('No frame connected yet. <a href="#/app">Settings › Frame app</a> tells you what to enter on a Samsung frame. A small panel such as the reTerminal E1001 or E1002 is set up below. Once a frame calls in, it shows up here to connect.', 'Noch kein Rahmen verbunden. Unter <a href="#/app">Einstellungen › Rahmen-App</a> steht, was in einem Samsung-Rahmen einzutragen ist. Ein kleines Panel wie das reTerminal E1001 oder E1002 wird unten eingerichtet. Meldet sich ein Rahmen, erscheint er hier zum Verbinden.')}</div>`;
  }
  // every connected frame says for itself how it hangs; before one is there, how the first will
  const hasFrame = st.panels.some((p) => !p.model);
  // a browser lets a page talk to USB only over https or on localhost (Chrome, Edge); elsewhere the installer page does it
  const canFlash = window.isSecureContext && 'serial' in navigator;
  html += `<section class="card"><h2>${hasFrame ? t('Test pattern', 'Testbild') : t('Orientation', 'Ausrichtung')}</h2>
      ${hasFrame ? '' : `<label class="field">${t('How the frame will hang', 'So wird der Rahmen hängen')}<select id="mount">${data.mounts.map((m) => `<option value="${m.id}" ${m.id === s.display.mount ? 'selected' : ''}>${m.label}</option>`).join('')}</select></label>`}
      <label class="switch"><span>${t('Send test pattern', 'Testbild senden')}<br><span class="small muted">${t('The arrow must point up on the wall.', 'Der Pfeil muss an der Wand nach oben zeigen.')}</span></span><input type="checkbox" id="test" ${s.display.test_pattern ? 'checked' : ''}></label>
      ${s.display.test_pattern ? `<div class="frame ${data.frame_mount.startsWith('portrait') ? 'portrait' : 'landscape'}"><img src="/test-pattern?t=${Date.now()}" alt="${t('Test pattern', 'Testbild')}"></div>` : ''}
    </section>
    <section class="card"><h2>${t('Add a small panel', 'Ein kleines Panel hinzufügen')}</h2>
      <p class="small muted">${canFlash
        ? t('A small e-paper panel (the Seeed reTerminal E1001 or E1002) gets its firmware and your Wi-Fi right from here: plug it into this computer or Android phone with a USB cable that carries data and press the button. The panel then finds this server by itself and shows up on this page to connect. Later it updates itself from this server.', 'Ein kleines E-Paper-Panel (das Seeed reTerminal E1001 oder E1002) bekommt seine Firmware und euer WLAN direkt von hier: mit einem USB-Kabel, das Daten überträgt, an diesen Computer oder dieses Android-Handy stecken und den Knopf drücken. Das Panel findet diesen Server dann selbst und erscheint auf dieser Seite zum Verbinden. Später aktualisiert es sich von diesem Server.')
        : t('A small e-paper panel (the Seeed reTerminal E1001 or E1002) gets its firmware and your Wi-Fi from a web page: plug it into a computer by USB and open the installer in Chrome or Edge. The panel then finds this server by itself and shows up here to connect. Later it updates itself from this server.', 'Ein kleines E-Paper-Panel (das Seeed reTerminal E1001 oder E1002) bekommt seine Firmware und euer WLAN von einer Webseite: per USB an einen Computer stecken und den Installer in Chrome oder Edge öffnen. Das Panel findet diesen Server dann selbst und erscheint hier zum Verbinden. Später aktualisiert es sich von diesem Server.')}</p>
      ${canFlash ? `<div id="flashbox"><button id="flash">${t('Set up a panel from here', 'Ein Panel von hier einrichten')}</button></div>` : ''}
      ${st.panel_installer
        ? (canFlash
          ? `<p class="small muted">${t('Or use the <a href="' + esc(st.panel_installer) + '" target="_blank" rel="noopener">installer page</a>, which does the same from any computer.', 'Oder die <a href="' + esc(st.panel_installer) + '" target="_blank" rel="noopener">Installer-Seite</a> nehmen, die dasselbe von jedem Computer aus macht.')}</p>`
          : `<a class="btn" href="${esc(st.panel_installer)}" target="_blank" rel="noopener">${t('Open the installer', 'Installer öffnen')}</a>`)
        : (canFlash ? '' : `<p class="small muted">${t('The installer page cannot be reached right now. A panel that already runs the firmware can be set up with a phone: its screen says how.', 'Die Installer-Seite ist gerade nicht erreichbar. Ein Panel, auf dem die Firmware schon läuft, lässt sich mit dem Handy einrichten: auf seinem Bildschirm steht, wie.')}</p>`)}
      ${window.isSecureContext ? '' : '<div id="flashhint"></div>'}
    </section>
    <section class="card"><h2>${t('Add a picture address', 'Eine Bildadresse hinzufügen')}</h2>
      <p class="small muted">${t('For a display without our firmware that can show a picture from a web address: ESPHome, a Pi with an Inky panel, a photo frame firmware with “fetch from URL”. It gets an address on your home network that always returns its current picture, already in the display’s colours. Like a small panel it can show the frame’s photos or pages of its own. Nothing of this is on until you add one; “Remove” turns it off again.', 'Für ein Display ohne unsere Firmware, das ein Bild von einer Webadresse zeigen kann: ESPHome, ein Pi mit Inky-Panel, eine Bilderrahmen-Firmware mit „Bild von URL holen“. Es bekommt eine Adresse im WLAN zu Hause, die immer sein aktuelles Bild liefert, schon in den Farben des Displays. Wie ein kleines Panel zeigt es die Bilder des Rahmens oder eigene Seiten. Nichts davon ist an, bevor ihr eine anlegt; „Entfernen“ schaltet es wieder ab.')}</p>
      <label class="field">${t('Display', 'Display')}<select id="picpreset">
        <option value="picture_spectra6_800x480">${t('7.3″ six colours, 800 × 480 (Inky Impression 7.3, PhotoPainter)', '7,3″ sechs Farben, 800 × 480 (Inky Impression 7.3, PhotoPainter)')}</option>
        <option value="picture_bw_800x480">${t('7.5″ black and white, 800 × 480', '7,5″ Schwarz-Weiß, 800 × 480')}</option>
        <option value="picture_spectra6_1600x1200">${t('13.3″ six colours, 1600 × 1200 (Inky Impression 13.3)', '13,3″ sechs Farben, 1600 × 1200 (Inky Impression 13.3)')}</option>
        <option value="picture_kindle_600x800">${t('Kindle, 16 greys, 600 × 800 (Kindle 3, 4, Touch, Basic) – untested', 'Kindle, 16 Graustufen, 600 × 800 (Kindle 3, 4, Touch, Basic) – ungetestet')}</option>
        <option value="picture_kindle_1072x1448">${t('Kindle, 16 greys, 1072 × 1448 (Paperwhite 3/4, Voyage, Oasis 1, Basic 2022/2024) – untested', 'Kindle, 16 Graustufen, 1072 × 1448 (Paperwhite 3/4, Voyage, Oasis 1, Basic 2022/2024) – ungetestet')}</option>
      </select></label>
      <label class="field">${t('Name', 'Name')}<input id="picname" placeholder="${t('Kitchen', 'Küche')}"></label>
      <button id="picadd">${t('Add', 'Hinzufügen')}</button>
      <div id="picbox"></div>
      <p class="small muted">${t('How to use it with ESPHome or an Inky: <a href="https://github.com/ultraschuppi/rahmen/blob/main/docs/picture-address.md" target="_blank" rel="noopener">docs/picture-address.md</a>', 'So geht es mit ESPHome oder einem Inky: <a href="https://github.com/ultraschuppi/rahmen/blob/main/docs/picture-address.md" target="_blank" rel="noopener">docs/picture-address.md</a>')}</p>
    </section>`;
  view.innerHTML = html;
  if ($('#mount')) $('#mount').onchange = (e) => { s.display.mount = e.target.value; $('#save').disabled = false; };
  else $('#save').remove();
  $$('[data-mount]').forEach((sel) => sel.onchange = async () => {
    try { await api(`/api/panels/${sel.dataset.mount}/mount`, { method: 'POST', json: { mount: sel.value } }); toast(t('Saved. It shows at the next wake-up.', 'Gespeichert. Zeigt sich beim nächsten Aufwachen.')); } catch (e) { fail(e); }
    routes.rahmen();
  });
  if ($('#save')) $('#save').onclick = async () => { try { await api('/api/settings', { method: 'PUT', json: s }); toast(t('Saved. The pictures are being redrawn.', 'Gespeichert. Die Bilder werden neu berechnet.')); routes.rahmen(); } catch (e) { fail(e); } };
  $('#test').onchange = async (e) => { s.display.test_pattern = e.target.checked; try { await api('/api/settings', { method: 'PUT', json: s }); } catch (err) { fail(err); } routes.rahmen(); };
  $$('[data-approve]').forEach((b) => b.onclick = async () => { await api(`/api/panels/${b.dataset.approve}/approve`, { method: 'POST' }); toast(t('Connected', 'Verbunden')); routes.rahmen(); });
  // opened over the address from outside (https), this page could set the panel up itself:
  // say so when there is such an address
  if ($('#flashhint')) api('/api/auth/outside').then((o) => {
    const el = $('#flashhint');
    if (!el || !o.url) return;
    const a = `<a href="${esc(o.url)}/#/rahmen">${esc(o.url.replace(/^https:\/\//, ''))}</a>`;
    const tailnet = o.step === 'tailnet' ? t(' The address works only on devices that run Tailscale themselves.', ' Die Adresse geht nur auf Geräten, auf denen selbst Tailscale läuft.') : '';
    el.innerHTML = `<p class="small muted">${t(`Opened at ${a}, this page sets the panel up itself in Chrome or Edge on a computer, and on an Android phone where its Chrome can talk to USB devices (only recent ones can). You sign in there with a passkey (<a href="#/zugang">Settings › Access</a>).`, `Unter ${a} geöffnet, richtet diese Seite das Panel selbst ein, in Chrome oder Edge am Computer und auf einem Android-Handy, dessen Chrome mit USB-Geräten sprechen kann (das können nur neuere). Dort meldet ihr euch mit einem Passkey an (<a href="#/zugang">Einstellungen › Zugang</a>).`)}${tailnet}</p>`;
  }).catch(() => {});
  if ($('#flash')) $('#flash').onclick = async (e) => {
    const b = e.target, label = b.textContent;
    // not with a page from before an update: its steps may no longer be the server's
    if (webStale) return location.reload();
    b.disabled = true; b.textContent = t('Fetching the firmware …', 'Hole die Firmware …');
    try {
      // the server fetches ESP Web Tools and the firmware when first asked (installer.rs)
      const r = await api('/api/installer', { method: 'POST' });
      await import(r.tools);
      wifiPasswordSwitch(t('Show', 'Zeigen'), t('Hide', 'Verbergen'));
      $('#flashbox').innerHTML = `<div class="stack">${r.boards.map((x) => `<esp-web-install-button manifest="${esc(x.manifest)}">
          <button slot="activate">${t('Install on', 'Installieren auf')} ${esc(x.name)}</button>
          <span slot="unsupported" class="warn">${t('This browser cannot talk to devices over USB. Use Chrome or Edge on a computer, or Chrome on an Android phone.', 'Dieser Browser kann nicht per USB mit Geräten sprechen. Bitte Chrome oder Edge an einem Computer nehmen, oder Chrome auf einem Android-Handy.')}</span>
          <span slot="not-allowed" class="warn">${t('This page must be opened with https:// for the installation to work.', 'Diese Seite muss mit https:// geöffnet werden, damit die Installation geht.')}</span>
        </esp-web-install-button>
        <div class="small muted">${t('Firmware', 'Firmware')} ${esc(x.build)}</div>`).join('')}
        <div class="small muted">${t('Choose the serial port that appears (often “USB Serial” or “CH340”). After the installation you are asked for your Wi-Fi (2.4 GHz); the password goes over the cable to the panel and nowhere else. The panel then finds this server and is connected by itself; this page then takes you on to it. A panel that was connected before asks to be connected again instead.', 'Den seriellen Anschluss wählen, der erscheint (oft „USB Serial“ oder „CH340“). Nach der Installation werdet ihr nach eurem WLAN gefragt (2,4 GHz); das Passwort geht über das Kabel ans Panel und nirgendwohin sonst. Das Panel findet dann diesen Server und wird von selbst verbunden; diese Seite bringt euch dann zu ihm. Ein Panel, das schon einmal verbunden war, fragt stattdessen, ob es neu verbunden werden darf.')}</div></div>`;
      // Pressing "Install" tells the server that a panel is coming: it connects that one by
      // itself. This page follows along and shows it once it is there.
      $$('#flashbox [slot=activate]').forEach((x) => x.addEventListener('click', async () => {
        try { await api('/api/installer/expect', { method: 'POST' }); } catch (_) { return; }
        const known = new Set(st.panels.map((p) => p.device.device_id)), mine = flashWatch = {}, until = Date.now() + 15 * 60 * 1000;
        // a panel that was connected before keeps its name and has to be let in again by hand
        const asking = (x) => x.pending.map((d) => `${d.device_id} ${d.asks_again || ''}`).join();
        const waiting = asking(st);
        // The installer's own pages after the Wi-Fi is set (visit device, logs, erase) are no
        // next step here: once the panel has joined, its dialog is closed, which also lets go
        // of the USB port, and this page says what happens until the panel is there.
        const joined = () => { const d = document.querySelector('ewt-install-dialog'); return !!(d && d.shadowRoot && d.shadowRoot.querySelector('ewt-page-message[label^="Device connected"]')); };
        const closeInstaller = () => { const d = document.querySelector('ewt-install-dialog'), inner = d && d.shadowRoot && d.shadowRoot.querySelector('ew-dialog'); try { if (inner) inner.close(); } catch (_) {} };
        const closeGuide = () => { if ($('#flashwait')) closeSheet(); };
        let guided = 0, tick = 0;
        while (flashWatch === mine && Date.now() < until && location.hash === '#/rahmen') {
          await new Promise((r) => setTimeout(r, 1000));
          if (flashWatch !== mine) return;
          if (location.hash !== '#/rahmen') break;
          if (!guided && joined()) {
            guided = Date.now();
            closeInstaller();
            sheet(`<h2 id="flashwait">${t('The panel is on your Wi-Fi', 'Das Panel ist in eurem WLAN')}</h2>
              <div class="row"><span class="spinner"></span><span>${t('It is looking for this server now and is connected by itself. That usually takes less than a minute; this page then takes you on to it.', 'Es sucht jetzt diesen Server und wird von selbst verbunden. Das dauert meist weniger als eine Minute; diese Seite bringt euch dann zu ihm.')}</span></div>
              <p class="small muted">${t('You can unplug the cable.', 'Das Kabel könnt ihr abziehen.')}</p>
              <p class="small muted" id="flashlate" hidden>${t('It is taking longer than usual. The panel’s screen says what it is doing. It has to be on the same home network as this server; if it shows a code to scan, follow it.', 'Es dauert länger als üblich. Auf dem Bildschirm des Panels steht, was es gerade tut. Es muss im selben Heimnetz sein wie dieser Server; zeigt es einen Code zum Scannen, folgt dem.')}</p>
              <button id="flashstop">${t('Close', 'Schließen')}</button>`, (card) => { $('#flashstop', card).onclick = closeSheet; });
          }
          if (guided && Date.now() - guided > 60000 && $('#flashlate')) $('#flashlate').hidden = false;
          if (++tick % 2) continue;
          let now; try { now = await api('/api/state'); } catch (_) { continue; }
          if (flashWatch !== mine) return;
          if (location.hash !== '#/rahmen') break;
          const fresh = now.panels.find((p) => !known.has(p.device.device_id));
          if (fresh) {
            closeInstaller(); closeGuide();
            toast(t('The panel is connected. Here you choose what it shows.', 'Das Panel ist verbunden. Hier legst du fest, was es zeigt.'), 6000);
            flashWatch = null;
            location.hash = `#/panel/${fresh.device.device_id}`;
            return;
          }
          if (asking(now) !== waiting) { closeGuide(); toast(t('The panel is waiting to be connected.', 'Das Panel wartet aufs Verbinden.'), 6000); return routes.rahmen(); }
        }
        closeGuide();
        // left the page: nothing is expected any more
        if (flashWatch === mine) { flashWatch = null; api('/api/installer/expect', { method: 'DELETE' }).catch(() => {}); }
      }));
    } catch (err) { fail(err); b.disabled = false; b.textContent = label; }
  };
  // a picture address's secret is shown once, right after it is made
  const showAddress = (box, r) => {
    // the server's home address; from outside (Tailscale) this page's own address would not work
    const away = location.hostname.endsWith('.ts.net');
    const url = r.url || (away ? r.path : location.origin + r.path);
    box.innerHTML = `<div class="hint stack"><div><b>${t('The address, shown only now:', 'Die Adresse, nur jetzt zu sehen:')}</b></div>
      <div class="code" style="font-size:14px;word-break:break-all;user-select:all">${esc(url)}</div>
      ${!r.url && away ? `<div class="warn">${t('Put the server’s address at home in front of it, e.g. http://raspberrypi.fritz.box:8765. The address you are using now does not work for it.', 'Davor gehört die Adresse des Servers zu Hause, etwa http://raspberrypi.fritz.box:8765. Die Adresse, über die du gerade hier bist, geht dafür nicht.')}</div>` : ''}
      <button class="piccopy">${t('Copy', 'Kopieren')}</button>
      <div class="small">${t('It works on your home network only. Keep it like a password: whoever has it sees the picture. “New address” makes another and ends this one.', 'Sie gilt nur im WLAN zu Hause. Behandelt sie wie ein Passwort: wer sie hat, sieht das Bild. „Neue Adresse“ macht eine andere und beendet diese.')}</div></div>`;
    $('.piccopy', box).onclick = async () => { try { await navigator.clipboard.writeText(url); toast(t('Copied', 'Kopiert')); } catch { toast(t('Please copy it by hand.', 'Bitte von Hand kopieren.')); } };
  };
  $('#picadd').onclick = async () => {
    try {
      const r = await op('picture_add', { preset: $('#picpreset').value, name: $('#picname').value });
      await routes.rahmen();
      showAddress($(`#picbox-${r.panel.id}`) || $('#picbox'), r);
    } catch (e) { fail(e); }
  };
  $$('[data-renew]').forEach((b) => b.onclick = async () => {
    if (!confirm(t('Make a new address? The old one stops working at once; enter the new one on the display.', 'Neue Adresse machen? Die alte geht sofort nicht mehr; die neue im Display eintragen.'))) return;
    try { const r = await op('picture_renew', { id: b.dataset.renew }); showAddress($(`#picbox-${b.dataset.renew}`), r); } catch (e) { fail(e); }
  });
  $$('[data-forget]').forEach((b) => b.onclick = async () => {
    if (!confirm(b.dataset.pic ? t('Remove the picture address? It stops working at once.', 'Bildadresse entfernen? Sie geht sofort nicht mehr.') : t('Remove the frame? It will have to connect again afterwards.', 'Rahmen entfernen? Er muss sich danach neu verbinden.'))) return;
    await api(`/api/panels/${b.dataset.forget}/forget`, { method: 'POST' }); routes.rahmen();
  });
  $$('[data-rename]').forEach((b) => b.onclick = async () => {
    const name = prompt(t('Name of the frame', 'Name des Rahmens'), b.dataset.name);
    if (name == null) return;
    await api(`/api/panels/${b.dataset.rename}/rename`, { method: 'POST', json: { name } }); routes.rahmen();
  });
};

// -- Bild und Farben ----------------------------------------------------------------
routes.farben = () => settingsPage({
  back: '#/einstellungen', backLabel: t('Settings', 'Einstellungen'), title: t('Picture and colors', 'Bild und Farben'), savedMsg: t('Saved. The pictures are being redrawn.', 'Gespeichert. Die Bilder werden neu berechnet.'),
  body: ({ s }) => `
    <section class="card">
      <label class="field">${t('Border around whole pictures', 'Rand um ganze Bilder')}<select id="bg"><option value="white" ${s.display.background === 'white' ? 'selected' : ''}>${t('White', 'Weiß')}</option><option value="black" ${s.display.background === 'black' ? 'selected' : ''}>${t('Black', 'Schwarz')}</option></select></label>
      <label class="field">${t(`Crop automatically as long as at most <b id="limv">${Math.round(s.display.auto_crop_limit * 100)} %</b> is cut off`, `Automatisch zuschneiden, solange höchstens <b id="limv">${Math.round(s.display.auto_crop_limit * 100)} %</b> fehlen`)}<input type="range" id="lim" min="0" max="60" value="${Math.round(s.display.auto_crop_limit * 100)}"></label>
    </section>
    <section class="card"><h2>${t('Colors', 'Farben')}</h2>
      ${[['white_balance', t('Remove color cast', 'Farbstich ausgleichen'), 0, 1], ['saturation', t('Saturation', 'Sättigung'), 0.5, 2.5], ['contrast', t('Contrast', 'Kontrast'), 0.5, 2], ['exposure', t('Brightness', 'Helligkeit'), 0.6, 1.6], ['scurve', t('S-curve', 'S-Kurve'), 0, 1], ['sharpen', t('Sharpness', 'Schärfe'), 0, 2]]
        .map(([k, l, a, b]) => `<label class="field">${l} <b data-tv="${k}">${s.tone[k].toFixed(2)}</b><input type="range" data-tone="${k}" min="${a}" max="${b}" step="0.05" value="${s.tone[k]}"></label>`).join('')}
      <label class="switch"><span>${t('Dithering', 'Rastern (Dithering)')}</span><input type="checkbox" id="dither" ${s.tone.dither !== 'none' ? 'checked' : ''}></label>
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
  // developer mode takes an IP only; the install address may be a name the frame can resolve
  const ad = fa.addresses || {};
  const serverIp = ad.ip || (url || '').replace(/^https?:\/\//, '').replace(/:\d+$/, '');
  const ipHost = (ad.list || []).find((a) => a.kind === 'ip')?.host;
  // suggest the name even when the frame still uses the IP: that is what to type on the frame
  const installHost = ad.suggested || ad.current || ipHost;
  const isName = (h) => h && !/^\d+\.\d+\.\d+\.\d+(:\d+)?$/.test(h);
  const samsungBody = `
      <p class="small">${t('Samsung issues the certificate for your frame; all you need is a free Samsung account. Do this on a computer (Windows, Mac or Linux), not on a phone.', 'Samsung stellt das Zertifikat für deinen Rahmen aus; du brauchst nur ein kostenloses Samsung-Konto. Mach das am Computer (Windows, Mac oder Linux), nicht am Handy.')}</p>
      <h3 class="small">${t('1. Device ID of the frame', '1. Geräte-ID des Rahmens')}</h3>
      <p class="small muted">${t(`On the frame, turn on developer mode and enter <code>${esc(serverIp || 'the address of this server')}</code> as the IP address of the development computer. Then briefly wake the frame and tap here:`, `Am Rahmen den Entwicklermodus einschalten und als IP-Adresse des Entwicklungsrechners <code>${esc(serverIp || 'die Adresse dieses Servers')}</code> eintragen. Dann den Rahmen kurz wecken und hier tippen:`)}</p>
      <div class="spread"><input type="text" id="duid" placeholder="${t('e.g. ABCDEF1234567', 'z. B. ABCDEF1234567')}" autocomplete="off" spellcheck="false"><button id="duid-get">${t('Get from the frame', 'Vom Rahmen holen')}</button></div>
      <h3 class="small">${t('2. Sign in at Samsung', '2. Bei Samsung anmelden')}</h3>
      <button class="primary" id="sam-start">${t('Continue', 'Weiter')}</button>
      <div id="sam-steps"></div>`;
  const uploadBody = `
      <p class="small">${t('If you already have a Samsung certificate from Tizen Studio: the files <b>author.p12</b> and <b>distributor.p12</b> (Partner level, with the device ID of the frame) and their password.', 'Hast du schon ein Samsung-Zertifikat aus Tizen Studio: die Dateien <b>author.p12</b> und <b>distributor.p12</b> (Stufe Partner, mit der Geräte-ID des Rahmens) und das Passwort dazu.')}</p>
      <form id="cert-form">
        <label class="field">author.p12<input type="file" name="author" accept=".p12" required></label>
        <label class="field">distributor.p12<input type="file" name="distributor" accept=".p12" required></label>
        <label class="field">${t('Password', 'Passwort')}<input type="password" name="password" autocomplete="off"></label>
        <label class="field">${t('Password for distributor.p12, if different', 'Passwort für distributor.p12, falls anders')}<input type="password" name="password2" autocomplete="off"></label>
        <button class="primary" type="submit">${t('Upload and build the app', 'Hochladen und App bauen')}</button>
      </form>
      <p class="small muted">${t('The password is not stored, only the key. It stays on this server.', 'Das Passwort wird nicht gespeichert, nur der Schlüssel. Er bleibt auf diesem Server.')}</p>`;
  const certCard = c ? `
    <section class="card">
      <h2>${t('Samsung certificate', 'Samsung-Zertifikat')}</h2>
      <p>${esc(c.author.subject || t('no name', 'ohne Namen'))}, ${t('valid until', 'gültig bis')} ${esc(c.distributor.not_after || '?')}<br>
      <span class="small muted">${t('For frames with the device ID', 'Für Rahmen mit der Geräte-ID')} ${c.distributor.duids.map(esc).join(', ')}</span></p>
      ${c.distributor.partner ? '' : `<div class="warn">${t('The certificate only has the “Public” level. The app needs “Partner”, otherwise it cannot put the frame to sleep and wake it up.', 'Das Zertifikat hat nur die Stufe „Public“. Die App braucht „Partner“, sonst kann sie den Rahmen nicht schlafen legen und wecken.')}</div>`}
      ${c.distributor.samsung ? '' : `<div class="warn">${t('This is not a Samsung certificate. A Tizen certificate is not enough for the frame.', 'Das ist kein Samsung-Zertifikat. Ein Tizen-Zertifikat reicht für den Rahmen nicht.')}</div>`}
      <p class="small muted">${t('The server builds and signs the app itself, also after every update of rahmen.', 'Der Server baut und signiert die App selbst, auch nach jedem Update von rahmen.')}</p>
      <button id="cert-del">${t('Remove certificate', 'Zertifikat entfernen')}</button>
    </section>
    <details class="card"><summary>${t('Get a new certificate from Samsung', 'Neues Zertifikat von Samsung holen')}</summary>${samsungBody}</details>
    <details class="card"><summary>${t('Upload another certificate', 'Anderes Zertifikat hochladen')}</summary>${uploadBody}</details>` : `
    <section class="card">
      <h2>${t('Get a certificate from Samsung', 'Zertifikat von Samsung holen')}</h2>${samsungBody}
    </section>
    <details class="card"><summary>${t('Upload an existing certificate', 'Vorhandenes Zertifikat hochladen')}</summary>${uploadBody}</details>`;
  view.innerHTML = `<div class="spread"><a href="#/einstellungen" class="btn">${t('‹ Settings', '‹ Einstellungen')}</a></div><h1>${t('Frame app', 'Rahmen-App')}</h1>
    <section class="card">
      ${fa.package ? `<p>${t(`Ready: version <b>${esc(fa.package.version)}</b>. The frame fetches it the next time it wakes up.`, `Bereit: Version <b>${esc(fa.package.version)}</b>. Der Rahmen holt sie beim nächsten Aufwachen.`)}</p>` : `<p class="muted">${t('No app ready yet.', 'Noch keine App bereit.')}</p>`}
      ${installHost ? `<p class="small">${t('Enter on the frame under <i>Content source › Custom</i>:', 'Im Rahmen unter <i>Inhaltsquelle › Benutzerdefiniert</i> eintragen:')}<br><code>http://${esc(installHost)}/install</code></p>` : ''}
      ${isName(installHost) && ipHost ? `<p class="small muted">${t(`If the frame cannot find this name, use <code>http://${esc(ipHost)}/install</code> instead.`, `Findet der Rahmen diesen Namen nicht, nimm stattdessen <code>http://${esc(ipHost)}/install</code>.`)}</p>` : ''}
      ${ad.current ? `<p class="small muted">${t(`Right now the frame reaches this server as <code>${esc(ad.current)}</code>; the app uses that address. It follows whatever you enter on the frame.`, `Im Moment erreicht der Rahmen diesen Server als <code>${esc(ad.current)}</code>; die App nimmt diese Adresse. Sie richtet sich nach dem, was du am Rahmen einträgst.`)}</p>` : ''}
      <p class="small muted">${isName(installHost)
        ? t('With a name, the server may change its IP later; the router finds it by name.', 'Mit einem Namen darf der Server später auch eine andere IP bekommen; der Router findet ihn über den Namen.')
        : t('This address must not change later, or the frame loses its connection. Best give the server a fixed IP in your router.', 'Diese Adresse darf sich später nicht mehr ändern, sonst verliert der Rahmen seine Verbindung. Am besten bekommt der Server im Router eine feste IP.')}</p>
    </section>
    ${certCard}
    <details class="card"><summary>${t('Upload a finished app (.wgt)', 'Fertige App (.wgt) hochladen')}</summary>
      <p class="small muted">${t('Only if you built the app yourself. With a certificate, the server builds it again itself at the next change.', 'Nur, wenn du die App selbst gebaut hast. Mit Zertifikat baut der Server sie bei der nächsten Änderung wieder selbst.')}</p>
      <label class="btn">${t('Upload .wgt', '.wgt hochladen')}<input type="file" id="wgt" accept=".wgt" hidden></label>
    </details>`;
  $('#wgt').onchange = async (e) => {
    const f = e.target.files[0]; if (!f) return;
    const fd = new FormData(); fd.append('wgt', f, f.name);
    try { const r = await api('/api/package', { method: 'POST', body: fd }); toast(t(`App ${r.version} ready. The frame fetches it the next time it wakes up.`, `App ${r.version} bereit. Der Rahmen holt sie beim nächsten Aufwachen.`)); routes.app(); } catch (err) { fail(err); }
  };
  const form = $('#cert-form');
  if (form) form.onsubmit = async (e) => {
    e.preventDefault();
    const btn = $('button[type=submit]', form); btn.disabled = true; btn.textContent = t('Building the app …', 'Baue die App …');
    try {
      const r = await api('/api/frame-app/certificate', { method: 'POST', body: new FormData(form) });
      toast(r.package ? t(`App ${r.package.version} built and signed.`, `App ${r.package.version} gebaut und signiert.`) : t('Certificate saved.', 'Zertifikat gespeichert.'));
      routes.app();
    } catch (err) { fail(err); btn.disabled = false; btn.textContent = t('Upload and build the app', 'Hochladen und App bauen'); }
  };
  $('#duid-get').onclick = async (e) => {
    const b = e.target; b.disabled = true; b.textContent = t('Looking for the frame …', 'Suche den Rahmen …');
    try { const r = await api('/api/frame-app/duid', { method: 'POST' }); $('#duid').value = r.duid; toast(t(`Got the device ID from the frame ${r.ip}.`, `Geräte-ID vom Rahmen ${r.ip} geholt.`)); }
    catch (err) { fail(new Error(t(`${err.message}. Is developer mode on with ${serverIp}, and is the frame awake?`, `${err.message}. Ist der Entwicklermodus mit ${serverIp} an und der Rahmen wach?`))); }
    b.disabled = false; b.textContent = t('Get from the frame', 'Vom Rahmen holen');
  };
  $('#sam-start').onclick = async () => {
    const duid = $('#duid').value.trim();
    if (!duid) { fail(new Error(t('First enter the device ID or get it from the frame.', 'Erst die Geräte-ID eintragen oder vom Rahmen holen.'))); return; }
    try {
      const r = await api('/api/frame-app/samsung', { method: 'POST', json: { duids: [duid], origin: location.origin } });
      const win = /Win/.test(navigator.platform || navigator.userAgent);
      const cmdRow = (label, how, cmd) => `<p class="small"><b>${label}:</b> ${how}</p><input type="text" class="cmd" readonly value="${esc(cmd)}">`;
      const winRow = `<p class="small"><b>Windows:</b> <a class="btn" href="${esc(r.windows)}" download="rahmen-samsung.cmd">${t('Download rahmen-samsung.cmd', 'rahmen-samsung.cmd laden')}</a><br>${t('Then open the file (double-click it in the Downloads folder). If the browser or Windows asks whether to keep or run it: yes.', 'Dann die Datei öffnen (Doppelklick im Download-Ordner). Fragt der Browser oder Windows nach, ob du sie behalten bzw. ausführen willst: ja.')}</p>`;
      const rows = [winRow, cmdRow('Mac/Linux', t('open a terminal (Mac: the “Terminal” app), paste this line, Enter', 'ein Terminal öffnen (Mac: Programm „Terminal“), diese Zeile einfügen, Enter'), r.unix)];
      $('#sam-steps').innerHTML = `${(win ? rows : rows.reverse()).join('')}
        <p class="small">${t('The browser opens the Samsung sign-in. Afterwards the server fetches the certificate and builds the app; you end up back here. File and line are valid for 30 minutes.', 'Der Browser öffnet die Anmeldung bei Samsung. Danach holt der Server das Zertifikat und baut die App; du landest wieder hier. Datei und Zeile gelten 30 Minuten.')}</p>`;
      document.querySelectorAll('#sam-steps .cmd').forEach((i) => { i.onfocus = () => { i.select(); try { navigator.clipboard.writeText(i.value); toast(t('Copied.', 'Kopiert.')); } catch (_) {} }; });
    } catch (err) { fail(err); }
  };
  const del = $('#cert-del');
  if (del) del.onclick = async () => {
    if (!confirm(t('Delete the certificate from the server? The finished app stays, but will no longer be rebuilt.', 'Zertifikat vom Server löschen? Die fertige App bleibt, wird aber nicht mehr neu gebaut.'))) return;
    try { await api('/api/frame-app/certificate', { method: 'DELETE' }); routes.app(); } catch (err) { fail(err); }
  };
};

// -- Version und Updates ------------------------------------------------------------
routes.version = async () => {
  view.innerHTML = `<div class="spread"><a href="#/einstellungen" class="btn">${t('‹ Settings', '‹ Einstellungen')}</a></div><h1>${t('Version and updates', 'Version und Updates')}</h1>
    <section class="card" id="upd"><p class="muted">${t('Asking GitHub for the latest version …', 'Frage GitHub nach der neuesten Version …')}</p></section>
    <section class="card" id="auto"></section>
    <section class="card stack" id="srccheck"></section>`;
  api('/api/source-check').then(sourceCheck, fail);
  const u = await api('/api/update');
  const box = $('#upd');
  const notes = u.latest && u.latest.notes ? `<details><summary>${t(`What’s new in ${esc(u.latest.version)}`, `Was ist neu in ${esc(u.latest.version)}`)}</summary><p class="small" style="white-space:pre-wrap">${esc(u.latest.notes)}</p></details>` : '';
  box.innerHTML = `<p>${t('Installed', 'Installiert')}: <b>${esc(u.current)}</b></p>
    ${u.error ? `<p class="small muted">${t('Could not get the latest version', 'Neueste Version nicht abrufbar')}: ${esc(u.error)}</p>` : ''}
    ${u.latest && !u.available ? `<p>${t('This is the latest version.', 'Das ist die neueste Version.')}</p>` : ''}
    ${u.available ? `<p>${t('New', 'Neu')}: <b>${esc(u.latest.version)}</b></p>${notes}
      ${u.cannot_apply ? `<p class="small">${esc(u.cannot_apply)}</p>` : `<button class="primary" id="go">${t('Update now', 'Jetzt aktualisieren')}</button><p class="small muted">${t('Takes about a minute. The database is backed up first; pictures and settings stay.', 'Dauert etwa eine Minute. Vorher wird die Datenbank gesichert; Bilder und Einstellungen bleiben.')}</p>`}` : ''}`;
  // nightly automatic updates (only where a service manager starts the new version)
  const auto = $('#auto');
  auto.innerHTML = `<label class="switch"><span>${t('Install new versions automatically', 'Neue Versionen automatisch einspielen')}<br><span class="small muted">${t('Every night around 03:00, with a backup of the database first.', 'Jede Nacht gegen 3 Uhr, vorher wird die Datenbank gesichert.')}</span></span><input type="checkbox" id="auto-on" ${u.auto ? 'checked' : ''} ${u.auto_blocked && !u.auto ? 'disabled' : ''}></label>
    ${u.auto_blocked ? `<p class="small muted">${esc(u.auto_blocked)}</p>` : ''}`;
  $('#auto-on').onchange = async (e) => {
    const on = e.target.checked;
    try {
      await api('/api/update/auto', { method: 'POST', json: { on } });
      toast(on ? t('New versions come by themselves at night.', 'Neue Versionen kommen nachts von selbst.') : t('Automatic updates are off.', 'Automatische Updates sind aus.'));
    } catch (err) { fail(err); e.target.checked = !on; }
  };
  const go = $('#go');
  if (go) go.onclick = async () => {
    go.disabled = true; go.textContent = t('Loading …', 'Lädt …');
    try {
      await api('/api/update', { method: 'POST', json: { version: u.latest.version } });
      box.innerHTML = `<p>${t('Update installed, the server is restarting …', 'Update eingespielt, der Server startet neu …')}</p>`;
      // wait for the new program to answer, then show the page again
      for (let i = 0; i < 60; i++) {
        await new Promise((r) => setTimeout(r, 2000));
        try { const s = await fetch('/api/auth'); if (s.ok) { location.reload(); return; } } catch (_) { /* still restarting */ }
      }
      box.innerHTML = `<p>${t('The server is not answering yet. Reload the page in a moment.', 'Der Server meldet sich noch nicht. Seite gleich neu laden.')}</p>`;
    } catch (err) { fail(err); go.disabled = false; go.textContent = t('Update now', 'Jetzt aktualisieren'); }
  };
};

/** The source check (source_check.rs): switch, what the last look gave, a report to send. */
function sourceCheck(c) {
  const box = $('#srccheck');
  if (!box) return;
  const row = (f) => {
    const state = f.state === 'ok' ? t('fine', 'in Ordnung') : f.state === 'changed' ? t('can no longer be read', 'lässt sich nicht mehr lesen') : t('not reachable', 'nicht erreichbar');
    return `<div><div class="spread"><b>${esc(f.name)}</b><span class="small ${f.state === 'ok' ? 'muted' : ''}">${f.state === 'ok' ? '✓' : '⚠'} ${state}</span></div>
      ${f.state === 'ok' ? '' : `<div class="small muted" style="white-space:pre-wrap;overflow-wrap:anywhere">${t('since', 'seit')} ${when(f.since)}\n${esc(f.detail)}</div>`}
      ${f.report ? `<div class="row wrap"><a class="btn" href="${esc(reportLink(c, f))}" target="_blank" rel="noopener noreferrer">${t('Report on GitHub', 'Auf GitHub melden')}</a><a class="btn" href="${esc(`https://github.com/${c.repo}/issues?q=${encodeURIComponent(`is:issue "${f.name}"`)}`)}" target="_blank" rel="noopener noreferrer">${t('Known already?', 'Schon bekannt?')}</a></div>` : ''}</div>`;
  };
  box.innerHTML = `<label class="switch"><span>${t('Check the sources now and then', 'Quellen ab und zu prüfen')}<br><span class="small muted">${t('Once a week, daily while something is wrong: can the recipe sites, bergfex and the rubbish collection’s address search still be read? Helps to notice early when a site changes. Nothing is reported by itself.', 'Einmal pro Woche, bei Problemen täglich: Lassen sich die Rezeptseiten, bergfex und die Adresssuche der Müllabfuhr noch lesen? So fällt früh auf, wenn eine Seite sich ändert. Gemeldet wird nichts von selbst.')}</span></span><input type="checkbox" id="sc-on" ${c.on ? 'checked' : ''}></label>
    ${c.last.found.map(row).join('')}
    ${c.last.at ? `<p class="small muted">${t('Last checked', 'Zuletzt geprüft')}: ${when(c.last.at)}</p>` : ''}
    <button id="sc-run">${t('Check now', 'Jetzt prüfen')}</button>`;
  $('#sc-on').onchange = async (e) => {
    const on = e.target.checked;
    try { sourceCheck(await api('/api/source-check', { method: 'POST', json: { on } })); } catch (err) { fail(err); e.target.checked = !on; }
  };
  $('#sc-run').onclick = async () => {
    try { sourceCheck(await working($('#sc-run'), () => api('/api/source-check/run', { method: 'POST' }), t('Checking …', 'Wird geprüft …'))); } catch (err) { fail(err); }
  };
}
/** An issue filled in for a person to send. In English, and with nothing of the household. */
const reportLink = (c, f) => `https://github.com/${c.repo}/issues/new?` + new URLSearchParams({
  title: `Source can no longer be read: ${f.name}`,
  body: `The source check of rahmen ${c.version} found: ${f.state === 'changed' ? 'the page arrives but cannot be read' : 'the page does not arrive'}, since ${new Date(f.since * 1000).toISOString().slice(0, 10)}.\n\n\`\`\`\n${f.detail}\n\`\`\`\n`,
});

// -- Protokoll --------------------------------------------------------------------
routes.protokoll = async (_arg, params) => {
  const { events } = await api('/api/log');
  const only = params.get('nur') === 'probleme';
  const all = params.get('alle') === '1';
  const list = events.filter((e) => !only || e.level !== 'info');
  const shown = all ? list : list.slice(0, 100);
  const q = (o) => '#/protokoll?' + new URLSearchParams({ ...(only ? { nur: 'probleme' } : {}), ...(all ? { alle: '1' } : {}), ...o }).toString();
  view.innerHTML = `<div class="spread"><a href="#/einstellungen" class="btn">${t('‹ Settings', '‹ Einstellungen')}</a></div><h1>${t('Log', 'Protokoll')}</h1>
    <div class="row"><a class="btn chip ${only ? '' : 'on'}" href="#/protokoll">${t('All', 'Alle')}</a><a class="btn chip ${only ? 'on' : ''}" href="#/protokoll?nur=probleme">${t('Problems only', 'Nur Probleme')}</a></div>
    <section class="card tight list small">${shown.map((e) => `<div><span class="muted">${when(e.at)}</span>${e.level !== 'info' ? ` <span class="badge">${esc(e.level)}</span>` : ''}<br>${esc(e.msg)}</div>`).join('') || `<div class="muted">${t('Nothing.', 'Nichts.')}</div>`}</section>
    ${shown.length < list.length ? `<a class="btn" href="${q({ alle: '1' })}">${t(`Show all ${list.length}`, `Alle ${list.length} zeigen`)}</a>` : ''}`;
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
    view.innerHTML = `<h1>${t('Cutouts', 'Ausschnitte')}</h1><p class="hint">${t('Nothing to do: all pictures have their cutouts.', 'Nichts zu tun: alle Bilder haben ihre Ausschnitte.')}</p><p><a class="btn" href="#/bilder">${t('To the pictures', 'Zu den Bildern')}</a></p>`;
    return;
  }
  let i = 0;
  const show = async () => {
    const p = photos[i];
    const { formats, cutouts } = await api(`/api/photos/${p.id}/cutouts`);
    const rows = formats.map((f) => {
      const list = cutouts.filter((c) => c.format === f.key);
      const tiles = list.map((c) => `
        <button class="cut ${c.chosen ? 'on' : ''} ${c.suitable ? '' : 'meh'}" data-id="${c.id}" style="aspect-ratio:${f.ratio};${cutStyle(p, c.crop)}" aria-label="${f.label}${c.chosen ? t(', chosen', ', gewählt') : ''}">
          ${c.source === 'user' ? `<span class="tag">${t('own', 'eigener')}</span><span class="del" data-del="${c.id}" aria-label="${t('Delete', 'Löschen')}">&#x2715;</span>` : c.suitable ? '' : `<span class="tag">${t('rather not', 'eher nicht')}</span>`}
        </button>`).join('');
      return `<div class="cutrow"><div class="spread"><b>${f.label}</b><button class="small" data-own="${f.key}">${t('Own cutout', 'Eigener Ausschnitt')}</button></div>
        <div class="cuts">${tiles || `<span class="small muted">${t('no suggestion', 'kein Vorschlag')}</span>`}</div></div>`;
    }).join('');
    view.innerHTML = `
      <div class="spread"><h1>${t('Cutouts', 'Ausschnitte')}</h1><span class="small muted">${t(`${i + 1} of ${photos.length}`, `${i + 1} von ${photos.length}`)}</span></div>
      <p class="small muted">${t('Tap what you want to keep. The frame shows the full-panel cutout on days without info, and the 4:3 cutout next to the info column. “Rather not” means: too much of the picture is cut off.', 'Tippe an, was du behalten willst. Den Ausschnitt fürs ganze Panel zeigt der Rahmen an Tagen ohne Informationen, den 4:3-Ausschnitt neben der Info-Spalte. „Eher nicht“ heißt: dabei fehlt zu viel vom Bild.')}</p>
      <div class="card tight"><img class="full" src="${p.thumb}" alt=""><p class="small muted">${esc(p.filename)}</p></div>
      ${rows}
      <div class="row" style="margin-top:14px"><button class="grow" id="skip">${t('Later', 'Später')}</button><button class="primary grow" id="done">${t('Done', 'Fertig')}${i + 1 < photos.length ? t(' · next picture', ' · nächstes Bild') : ''}</button></div>`;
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
      else { toast(t('Cutouts saved', 'Ausschnitte gespeichert')); location.hash = '#/bilder'; }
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
    <div class="spread"><b>${fmt.label}</b><button id="oclose">${t('Close', 'Schließen')}</button></div>
    <div class="editor" id="oed"><img id="oimg" src="/photos/${p.id}/image?v=${p.rev}" alt=""><div class="box" id="obox"></div></div>
    <label class="field">${t('Size of the crop', 'Größe des Ausschnitts')}<input type="range" id="ozoom" min="20" max="100" value="80"></label>
    <p class="small muted">${t('Move the box, make it bigger or smaller with the slider.', 'Rahmen verschieben, mit dem Regler größer oder kleiner.')}</p>
    <div class="row"><button class="primary grow" id="osave">${t('Use this cutout', 'Ausschnitt übernehmen')}</button></div>`);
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
      closeSheet(); toast(t('Cutout saved', 'Ausschnitt gespeichert')); after();
    } catch (e) { fail(e); }
  };
}

// -- Infos (Übersicht und je Quelle eine Seite) --------------------------------------
const placeHits = (hits, attr, i, label) => hits.map((p, j) => `<button class="spread hit" ${attr}="${i}" data-j="${j}"><span>${esc(p.name)}<span class="muted"> · ${esc([p.region, p.country].filter(Boolean).join(', '))}</span></span><span class="muted">${label}</span></button>`).join('');
const skiHits = (hits, attr, i) => hits.map((r, j) => `<button class="spread hit" ${attr}="${i}" data-j="${j}"><span>${esc(r.name)}<span class="muted"> · ${esc(r.country)}</span></span><span class="muted">${t('add', 'hinzufügen')}</span></button>`).join('');
const placeName = (p) => [p.name, p.region].filter(Boolean).join(', ');
const onEnter = (sel, btnFor) => $$(sel).forEach((inp) => inp.onkeydown = (e) => { if (e.key === 'Enter') { e.preventDefault(); btnFor(inp).click(); } });

routes.infos = async (arg) => {
  if (arg && infoPages[arg]) return infoPages[arg]();
  if (arg) return sourcePage(arg);
  const [data, status, st] = await Promise.all([api('/api/settings'), api('/api/info/status'), api('/api/state')]);
  const s = data.settings, info = s.info, src = status.sources;
  const errs = (f) => src.filter(f).filter((x) => x.error);
  const state = (configured, f) => !configured ? 'off' : errs(f).length ? 'bad' : 'ok';
  const errLine = (f, fallback) => { const e = errs(f)[0]; return e ? `${e.label.split(' · ').pop()}: ${e.error}` : fallback; };
  const fc = src.find((x) => x.key === 'forecast');
  const wetter = !info.weather.place ? t('No place chosen', 'Kein Ort gewählt') : `${info.weather.place.split(',')[0]}${fc && fc.summary ? ' · ' + fc.summary : ''}${info.weather.place2 ? t(' · second place ', ' · zweiter Ort ') + info.weather.place2.split(',')[0] : ''}`;
  const upcoming = (info.trips || []).filter((tr) => (tr.to || tr.from) >= localDate(new Date()));
  const first = (st.trips || [])[0];
  const urlaub = first ? `${first.title} · ${first.when}${upcoming.length > 1 ? t(` · ${upcoming.length} planned`, ` · ${upcoming.length} geplant`) : ''}` : t('None planned', 'Keiner geplant');
  const ski = (info.ski || []).length ? info.ski.map((r) => r.name.split(' - ')[0]).join(', ') : t('None, vacations have their own', 'Keins, die Urlaube haben eigene');
  const cals = info.calendars.filter((c) => c.url);
  const kids = info.untis.kids.filter((k) => k.user);
  const isSki = (x) => x.key.startsWith('ski-');
  const upright = (data.frame_mount || '').startsWith('portrait');
  const preview = (when) => `/info-preview?layout=${upright ? 'strip' : 'quarter'}&when=${when}&t=${Date.now()}`;
  view.innerHTML = `
    <div class="spread"><h1>${t('Info', 'Infos')}</h1><button id="refresh">${t('Fetch now', 'Jetzt abrufen')}</button></div>
    <section class="card tight stack">
      <div class="spread"><b class="small">${t('How it looks today', 'So sieht es heute aus')}</b>
        <div class="seg"><button class="on" data-pv="morning">${t('morning', 'morgens')}</button><button data-pv="afternoon">${t('afternoon', 'nachmittags')}</button></div></div>
      <div class="frame ${upright ? 'portrait' : 'landscape'}"><img id="pv" src="${preview('morning')}" alt="${t('Preview of the info', 'Vorschau der Infos')}"></div>
      <label class="field">${upright ? t('Tiles below the picture', 'Kacheln unter dem Bild') : t('Column next to the picture', 'Spalte neben dem Bild')}<select id="infol">${[['auto', t('Automatic, when there is something to show', 'Automatisch, wenn es etwas zu zeigen gibt')], ['none', t('Never, just the picture with the weather', 'Nie, nur das Bild mit dem Wetter')], ['quarter', t('Always', 'Immer')]].map(([k, l]) => `<option value="${k}" ${s.display.info_layout === k || (k === 'auto' && !['none', 'quarter'].includes(s.display.info_layout)) ? 'selected' : ''}>${l}</option>`).join('')}</select></label>
      <p class="small muted">${t('In landscape a column beside the picture, in portrait a strip below it. Without a configured source, the frame shows placeholders.', 'Quer eine Spalte neben dem Bild, hochkant ein Streifen darunter. Ohne eingerichtete Quelle zeigt der Rahmen Platzhalter.')}</p>
    </section>
    <section class="card hub">
      ${hubRow('#/infos/wetter', t('Weather', 'Wetter'), errLine((x) => x.key.startsWith('forecast'), wetter), state(!!info.weather.place, (x) => x.key.startsWith('forecast')))}
      ${hubRow('#/infos/urlaube', t('Vacations', 'Urlaube'), errLine((x) => x.key.startsWith('trip-') || x.key.startsWith('school-'), urlaub), state(upcoming.length > 0 || info.school_holidays, (x) => x.key.startsWith('trip-') || x.key.startsWith('school-')))}
      ${hubRow('#/infos/ski', t('Ski resorts', 'Skigebiete'), errLine(isSki, ski), state((info.ski || []).length > 0, isSki))}
      ${hubRow('#/infos/kalender', t('Calendars and waste collection', 'Kalender und Abfuhr'), errLine((x) => x.source === 'calendar', cals.length ? cals.map((c) => c.name).join(', ') : t('No calendar', 'Kein Kalender')), state(cals.length > 0, (x) => x.source === 'calendar'))}
      ${hubRow('#/infos/schule', t('School', 'Schule'), errLine((x) => x.source === 'untis', kids.length ? t(`${kids.map((k) => k.name).join(', ')} · fetched at ${info.untis.fetch_time}`, `${kids.map((k) => k.name).join(', ')} · Abruf ${info.untis.fetch_time}`) : t('No child set up', 'Kein Kind eingerichtet')), state(kids.length > 0, (x) => x.source === 'untis'))}
      ${(data.source_defs || []).map((d) => hubRow(`#/infos/${d.id}`, d.name, errLine((x) => x.source === d.id, d.configured ? d.summary : t('Not set up', 'Nicht eingerichtet')), state(d.configured, (x) => x.source === d.id))).join('')}
      ${hubRow('#/infos/spalte', upright ? t('Tiles below the picture', 'Kacheln unter dem Bild') : t('Column next to the picture', 'Spalte neben dem Bild'), (s.display.column || []).length ? t(`Your order · ${s.display.column.length} tiles`, `Eigene Reihenfolge · ${s.display.column.length} Kacheln`) : t('Weather, timetable, homework, calendar', 'Wetter, Stundenplan, Hausaufgaben, Kalender'), 'none')}
      ${hubRow('#/kacheln', t('Tiles', 'Kacheln'), t('Your own information for the frame’s column and the small panels’ pages', 'Eigene Informationen für die Spalte des Rahmens und die Seiten der kleinen Panels'), 'none')}
    </section>`;
  $$('[data-pv]').forEach((b) => b.onclick = () => { $$('[data-pv]').forEach((x) => x.classList.toggle('on', x === b)); $('#pv').src = preview(b.dataset.pv); });
  $('#infol').onchange = async (e) => {
    s.display.info_layout = e.target.value;
    try { await api('/api/settings', { method: 'PUT', json: s }); toast(t('Saved', 'Gespeichert')); } catch (err) { fail(err); }
  };
  $('#refresh').onclick = async () => {
    const b = $('#refresh'); b.disabled = true; b.textContent = t('Fetching …', 'Hole …');
    try { await api('/api/info/refresh', { method: 'POST' }); toast(t('Fetched', 'Abgerufen')); routes.infos(); } catch (e) { fail(e); b.disabled = false; b.textContent = t('Fetch now', 'Jetzt abrufen'); }
  };
};

const infoPage = (o) => settingsPage({ back: '#/infos', backLabel: t('Info', 'Infos'), status: () => false, savedMsg: t('Saved. The data will be fetched shortly.', 'Gespeichert. Die Daten werden gleich geholt.'), ...o });
const infoPages = {};

// Wetter: home, second place, model
infoPages.wetter = () => {
  let places = [], places2 = [];
  return infoPage({
    title: t('Weather', 'Wetter'), status: (x) => x.key.startsWith('forecast'),
    intro: t('The tile shows the day’s high, rain, the next hours and, in one line, the weather at the second place. Fetched hourly from Open-Meteo, no account needed.', 'Die Kachel zeigt Tageshöchstwert, Regen, die nächsten Stunden und in einer Zeile das Wetter am zweiten Ort. Abruf stündlich über Open-Meteo, ohne Konto.'),
    body: ({ s }) => {
      const w = s.info.weather;
      return `
      <section class="card"><h2>${t('Home', 'Zuhause')}</h2>
        <div class="small">${w.place ? `<b>${esc(w.place)}</b> <span class="muted">(${w.lat.toFixed(3)}, ${w.lon.toFixed(3)})</span>` : `<span class="muted">${t('No place chosen.', 'Kein Ort gewählt.')}</span>`}</div>
        <div class="row"><input type="text" id="place" class="grow" placeholder="${t('Search a place, e.g. London', 'Ort suchen, z. B. Karlsruhe')}"><button id="geo">${t('Search', 'Suchen')}</button></div>
        <div class="list small">${placeHits(places, 'data-place', 0, t('choose', 'wählen'))}</div>
      </section>
      <section class="card"><h2>${t('Second place', 'Zweiter Ort')}</h2>
        <p class="small muted">${t('Always shown, say the grandparents. Planned trips belong under <a href="#/infos/urlaube">Vacations</a>.', 'Immer dabei, etwa die Großeltern. Geplante Reisen gehören unter <a href="#/infos/urlaube">Urlaube</a>.')}</p>
        <div class="small">${w.place2 ? `<b>${esc(w.place2)}</b> <button class="small" id="place2del">${t('remove', 'entfernen')}</button>` : `<span class="muted">${t('none', 'keiner')}</span>`}</div>
        <div class="row"><input type="text" id="place2" class="grow" placeholder="${t('Search a place', 'Ort suchen')}"><button id="geo2">${t('Search', 'Suchen')}</button></div>
        <div class="list small">${placeHits(places2, 'data-place2', 0, t('choose', 'wählen'))}</div>
      </section>
      <section class="card">
        <label class="field">${t('Weather model', 'Wettermodell')}
          <select id="wmodel">
            <option value="dwd" ${w.model === 'dwd' ? 'selected' : ''}>${t('German Weather Service (ICON-D2 / ICON-EU)', 'Deutscher Wetterdienst (ICON-D2 / ICON-EU)')}</option>
            <option value="" ${w.model !== 'dwd' ? 'selected' : ''}>${t('Automatic (Open-Meteo picks the model)', 'Automatisch (Open-Meteo wählt das Modell)')}</option>
          </select>
        </label>
        <p class="small muted">${t('Outside Europe, Open-Meteo picks the model.', 'Außerhalb Europas wählt Open-Meteo das Modell.')}</p>
      </section>`;
    },
    wire: (ctx) => {
      const w = ctx.s.info.weather;
      const search = async (inp, set) => {
        const name = $(inp).value.trim(); if (!name) return;
        try { const hits = (await api('/api/info/geocode', { method: 'POST', json: { name } })).places; if (!hits.length) toast(t('Nothing found', 'Nichts gefunden')); set(hits); ctx.draw(); $(inp).value = name; } catch (e) { fail(e); }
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
  const card = (trip, i) => {
    const past = (trip.to || trip.from) < today;
    return `
    <section class="card" ${past ? 'style="opacity:.6"' : ''}>
      <div class="spread"><h2>${esc(trip.name || trip.place.split(',')[0] || t('Vacation', 'Urlaub'))}</h2><button class="icon" data-tdel="${i}" aria-label="${t('Remove', 'Entfernen')}">✕</button></div>
      <label class="field">${t('Name on the frame', 'Name auf dem Rahmen')}<input type="text" data-t="name" data-i="${i}" value="${esc(trip.name)}" placeholder="${t('e.g. Skiing in Sölden (else the place)', 'z. B. Skiurlaub Sölden (sonst der Ort)')}"></label>
      <div class="row"><label class="field grow">${t('from', 'von')}<input type="date" data-t="from" data-i="${i}" value="${esc(trip.from)}"></label><label class="field grow">${t('to', 'bis')}<input type="date" data-t="to" data-i="${i}" value="${esc(trip.to)}"></label></div>
      <label class="switch"><span>${t('Days like weekend', 'Tage wie Wochenende')}<br><span class="small muted">${t('Weekend times in Times and Schedule', 'Wochenend-Uhrzeiten im Zeitplan und Programm')}</span></span><input type="checkbox" data-tw="${i}" ${trip.weekend !== false ? 'checked' : ''}></label>
      <div class="small">${t('Place for the weather', 'Ort fürs Wetter')}: ${trip.place ? `<b>${esc(trip.place)}</b> <button class="small" data-tpdel="${i}">${t('remove', 'entfernen')}</button>` : `<span class="muted">${t('none', 'keiner')}</span>`}</div>
      <div class="row"><input type="text" class="grow" data-tpq="${i}" placeholder="${t('Search a place, e.g. Sölden', 'Ort suchen, z. B. Sölden')}"><button data-tpgo="${i}">${t('Search', 'Suchen')}</button></div>
      <div class="list small">${placeHits(tripPlaces[i] || [], 'data-tppick', i, t('choose', 'wählen'))}</div>
      <div class="small">${t('Ski resorts (bergfex):', 'Skigebiete (bergfex):')}</div>
      <div class="list small">${(trip.ski || []).length ? trip.ski.map((r, j) => `<div class="spread"><b>${esc(r.name)}</b><button class="small" data-tsdel="${i}" data-j="${j}">${t('remove', 'entfernen')}</button></div>`).join('') : `<span class="muted">${t('none', 'keins')}</span>`}</div>
      <div class="row"><input type="text" class="grow" data-tsq="${i}" placeholder="${t('Search a ski resort, e.g. Sölden', 'Skigebiet suchen, z. B. Sölden')}"><button data-tsgo="${i}">${t('Search', 'Suchen')}</button></div>
      <div class="list small">${skiHits(tripSki[i] || [], 'data-tspick', i)}</div>
      <div class="small">${t('Reminders (shown in the tile from the given day until departure):', 'Erinnerungen (stehen ab dem Tag in der Kachel, bis es losgeht):')}</div>
      ${(trip.reminders || []).map((r, j) => `<div class="row">
        <input type="checkbox" data-rdone="${i}" data-j="${j}" ${r.done ? 'checked' : ''} aria-label="${t('Done', 'Erledigt')}">
        <input type="text" class="grow" data-rt="${i}" data-j="${j}" value="${esc(r.text)}" placeholder="${t('e.g. Buy ski passes', 'z. B. Skipässe kaufen')}" ${r.done ? 'style="text-decoration:line-through"' : ''}>
        <input type="number" min="0" max="365" style="width:4.5em" data-rd="${i}" data-j="${j}" value="${Number(r.days) || 0}" aria-label="${t('Days before', 'Tage vorher')}"><span class="small muted">${t('days before', 'Tage vorher')}</span>
        <button class="icon" data-rdel="${i}" data-j="${j}" aria-label="${t('Remove', 'Entfernen')}">✕</button></div>`).join('')}
      <div><button class="small" data-radd="${i}">${t('＋ Reminder', '＋ Erinnerung')}</button></div>
    </section>`;
  };
  // snow report rows: key "ski-…", label "<snow report, translated> · <short resort name>"
  const shortName = (r) => r.name.split(' - ')[0].split(' / ')[0].trim();
  return infoPage({
    title: t('Vacations', 'Urlaube'), status: (x, { s }) => x.key.startsWith('trip-') || x.key.startsWith('school-') || (x.key.startsWith('ski-') && s.info.trips.some((trip) => (trip.ski || []).some((r) => x.label.split(' · ').pop() === shortName(r)))),
    intro: t('The current or next vacation appears in the weather tile with a countdown, the weather at the destination (for the day you arrive, once the 16-day forecast reaches it) and the snow report of its ski resorts. By the sea the water temperature comes along; reminders show up when they are due. A second vacation soon after shows below with its countdown.', 'Der laufende oder nächste Urlaub steht mit Countdown, dem Wetter am Ziel (für den Anreisetag, sobald die 16-Tage-Vorhersage ihn erreicht) und dem Schneebericht seiner Skigebiete in der Wetterkachel. Am Meer kommt die Wassertemperatur dazu; Erinnerungen erscheinen, wenn sie fällig sind. Ein zweiter Urlaub kurz danach steht mit Countdown darunter.'),
    body: ({ s }) => {
      const trips = s.info.trips;
      const idx = trips.map((_trip, i) => i);
      const coming = idx.filter((i) => (trips[i].to || trips[i].from) >= today);
      const past = idx.filter((i) => (trips[i].to || trips[i].from) < today);
      return `<section class="card">
          <label class="switch"><span>${t('Countdown to the school holidays', 'Countdown zu den Schulferien')}<br><span class="small muted">${t('For the region under <a href="#/zeitplan">Settings › Times</a>; left out while a vacation falls into them.', 'Für die Region unter <a href="#/zeitplan">Einstellungen › Zeitplan</a>; entfällt, solange ein Urlaub hineinfällt.')}</span></span><input type="checkbox" id="school" ${s.info.school_holidays ? 'checked' : ''}></label>
        </section>
        ${coming.map((i) => card(trips[i], i)).join('')}
        <button id="tadd">${t('＋ Vacation', '＋ Urlaub')}</button>
        ${past.length ? `<details><summary class="small muted">${t(`Past (${past.length})`, `Vorbei (${past.length})`)}</summary><div class="stack" style="margin-top:10px">${past.map((i) => card(trips[i], i)).join('')}</div></details>` : ''}`;
    },
    wire: (ctx) => {
      const trips = ctx.s.info.trips;
      $('#school').onchange = (e) => { ctx.s.info.school_holidays = e.target.checked; ctx.touch(); };
      $('#tadd').onclick = () => { trips.push({ name: '', from: today, to: today, place: '', lat: 0, lon: 0, ski: [], weekend: true, reminders: [] }); ctx.redraw(); };
      $$('[data-tdel]').forEach((b) => b.onclick = () => { if (confirm(t('Remove this vacation?', 'Diesen Urlaub entfernen?'))) { trips.splice(b.dataset.tdel, 1); for (const k of [tripPlaces, tripSki]) Object.keys(k).forEach((x) => delete k[x]); ctx.redraw(); } });
      $$('[data-t]').forEach((i) => i.onchange = () => {
        const trip = trips[i.dataset.i];
        trip[i.dataset.t] = i.value.trim();
        if (i.dataset.t === 'from' && (!trip.to || trip.to < trip.from)) { trip.to = trip.from; $(`[data-t="to"][data-i="${i.dataset.i}"]`).value = trip.to; }
        ctx.touch();
      });
      $$('[data-tw]').forEach((c) => c.onchange = () => { trips[c.dataset.tw].weekend = c.checked; ctx.touch(); });
      $$('[data-tpgo]').forEach((b) => b.onclick = async () => {
        const i = b.dataset.tpgo; const name = $(`[data-tpq="${i}"]`).value.trim(); if (!name) return;
        try { tripPlaces[i] = (await api('/api/info/geocode', { method: 'POST', json: { name } })).places; if (!tripPlaces[i].length) toast(t('Nothing found', 'Nichts gefunden')); ctx.draw(); $(`[data-tpq="${i}"]`).value = name; } catch (e) { fail(e); }
      });
      $$('[data-tsgo]').forEach((b) => b.onclick = async () => {
        const i = b.dataset.tsgo; const name = $(`[data-tsq="${i}"]`).value.trim(); if (!name) return;
        try { tripSki[i] = (await api('/api/info/ski-search', { method: 'POST', json: { name } })).resorts; if (!tripSki[i].length) toast(t('No ski resort of that name on bergfex', 'Kein Skigebiet dieses Namens bei bergfex')); ctx.draw(); $(`[data-tsq="${i}"]`).value = name; } catch (e) { fail(e); }
      });
      onEnter('[data-tpq]', (inp) => $(`[data-tpgo="${inp.dataset.tpq}"]`));
      onEnter('[data-tsq]', (inp) => $(`[data-tsgo="${inp.dataset.tsq}"]`));
      $$('[data-tppick]').forEach((b) => b.onclick = () => {
        const i = b.dataset.tppick; const p = tripPlaces[i][b.dataset.j];
        Object.assign(trips[i], { place: placeName(p), lat: p.lat, lon: p.lon }); delete tripPlaces[i]; ctx.redraw();
      });
      $$('[data-tpdel]').forEach((b) => b.onclick = () => { Object.assign(trips[b.dataset.tpdel], { place: '', lat: 0, lon: 0 }); ctx.redraw(); });
      $$('[data-tspick]').forEach((b) => b.onclick = () => {
        const i = b.dataset.tspick; const r = tripSki[i][b.dataset.j]; const trip = trips[i];
        trip.ski = trip.ski || [];
        if (!trip.ski.some((x) => x.url === r.url)) trip.ski.push({ name: r.name, url: r.url });
        delete tripSki[i]; ctx.redraw();
      });
      $$('[data-tsdel]').forEach((b) => b.onclick = () => { trips[b.dataset.tsdel].ski.splice(b.dataset.j, 1); ctx.redraw(); });
      const rem = (el, attr) => trips[el.dataset[attr]].reminders[el.dataset.j];
      $$('[data-radd]').forEach((b) => b.onclick = () => { const trip = trips[b.dataset.radd]; (trip.reminders = trip.reminders || []).push({ text: '', days: 7, done: false }); ctx.redraw(); });
      $$('[data-rdel]').forEach((b) => b.onclick = () => { trips[b.dataset.rdel].reminders.splice(b.dataset.j, 1); ctx.redraw(); });
      $$('[data-rt]').forEach((i) => i.onchange = () => { rem(i, 'rt').text = i.value.trim(); ctx.touch(); });
      $$('[data-rd]').forEach((i) => i.onchange = () => { rem(i, 'rd').days = Math.min(365, Math.max(0, Math.round(Number(i.value) || 0))); i.value = rem(i, 'rd').days; ctx.touch(); });
      $$('[data-rdone]').forEach((c) => c.onchange = () => { rem(c, 'rdone').done = c.checked; ctx.redraw(); });
    },
  });
};

// Skigebiete: the ones always shown
infoPages.ski = () => {
  let hits = [];
  return infoPage({
    title: t('Ski resorts', 'Skigebiete'), status: (x) => x.key.startsWith('ski-'),
    intro: t('From the bergfex snow report: snow depth on the mountain and in the valley, fresh snow, open lifts. These resorts always appear in the weather tile; a vacation’s resorts go with the vacation.', 'Aus dem Schneebericht bei bergfex: Schneehöhe Berg und Tal, Neuschnee, offene Lifte. Diese Gebiete stehen immer in der Wetterkachel; die eines Urlaubs trägst du beim Urlaub ein.'),
    body: ({ s }) => `
      <section class="card">
        <div class="list small">${(s.info.ski || []).length ? s.info.ski.map((r, i) => `<div class="spread"><b>${esc(r.name)}</b><button class="small" data-skidel="${i}">${t('remove', 'entfernen')}</button></div>`).join('') : `<span class="muted">${t('None yet.', 'Noch keins.')}</span>`}</div>
        <div class="row"><input type="text" id="skiq" class="grow" placeholder="${t('Search a ski resort, e.g. Zermatt', 'Skigebiet suchen, z. B. Feldberg')}"><button id="skigo">${t('Search', 'Suchen')}</button></div>
        <div class="list small">${skiHits(hits, 'data-skiadd', 0)}</div>
      </section>`,
    wire: (ctx) => {
      const info = ctx.s.info;
      $('#skigo').onclick = async () => {
        const name = $('#skiq').value.trim(); if (!name) return;
        try { hits = (await api('/api/info/ski-search', { method: 'POST', json: { name } })).resorts; if (!hits.length) toast(t('No ski resort of that name on bergfex', 'Kein Skigebiet dieses Namens bei bergfex')); ctx.draw(); $('#skiq').value = name; } catch (e) { fail(e); }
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
let wasteProvider = ''; // the collection service chosen last, kept across redraws
// The large frame's column (#68): which tiles, in which order, and which stay when space runs out.
const COLUMN_OWN = () => [
  ['rahmen.weather', t('Weather', 'Wetter'), t('date, the next hours, second place, ski resorts, holidays, bins', 'Datum, die nächsten Stunden, zweiter Ort, Skigebiete, Urlaube, Abfuhr')],
  ['rahmen.timetable', t('Timetable', 'Stundenplan'), t('per child; in the afternoon also the next school day', 'je Kind; nachmittags auch der nächste Schultag')],
  ['rahmen.homework', t('Homework', 'Hausaufgaben'), t('afternoons and evenings', 'nachmittags und abends')],
  ['rahmen.calendar', t('Calendar', 'Kalender'), t('today, tomorrow and the next days; takes the room that is left', 'heute, morgen und die nächsten Tage; nimmt den Platz, der bleibt')],
];
// of the server's own, but only there when the household adds it
const COLUMN_MORE = () => [['rahmen.recipe', t('Recipe of the day', 'Rezept des Tages'), t('what is planned for today: in the morning with its ingredients, later the whole recipe if it fits. A long one needs the room of tiles below it that are not kept', 'was für heute geplant ist: morgens mit Zutaten, später das ganze Rezept, wenn es passt. Ein langes braucht den Platz von Kacheln darunter, die nicht festgehalten sind')]];
infoPages.spalte = async () => {
  const [{ tiles }, first] = await Promise.all([op('tiles_list'), api('/api/settings')]);
  const upright = (first.frame_mount || '').startsWith('portrait');
  // of the server's own only the sources' (rahmen.github): the panels' day tiles (today,
  // bins, timetables …) say what the column's own tiles say already
  const sources = (first.source_defs || []).map((d) => 'rahmen.' + d.id);
  const ours = (k) => !k.startsWith('rahmen.') || sources.some((s) => k === s || k.startsWith(s + '.'));
  const outside = tiles.filter((x) => !COLUMN_OWN().some(([k]) => k === x.key) && ours(x.key));
  const own = COLUMN_OWN().concat(COLUMN_MORE());
  const name = (key) => { const o = own.find(([k]) => k === key); if (o) return o[1]; const x = tiles.find((y) => y.key === key); return x ? x.label : key; };
  const note = (key) => { const o = own.find(([k]) => k === key); return o ? o[2] : (tiles.some((y) => y.key === key) ? key : t(`${key} · not delivered yet, left out until then`, `${key} · noch nicht geliefert, bis dahin weggelassen`)); };
  return infoPage({
    title: upright ? t('Tiles below the picture', 'Kacheln unter dem Bild') : t('Column next to the picture', 'Spalte neben dem Bild'),
    intro: t('What the large frame shows beside the photo (upright: below it), from top to bottom. When space runs out, everything moves closer first; then tiles go from the bottom up, except the ones you keep.', 'Was der große Rahmen neben dem Foto zeigt (hochkant: darunter), von oben nach unten. Wird es eng, rückt erst alles zusammen; dann fallen Kacheln von unten weg, außer denen, die du festhältst.'),
    body: ({ s, dirty }) => {
      // the preview is a full picture on the server: only of what is saved, on loading and after saving
      const col = s.display.column && s.display.column.length ? s.display.column : COLUMN_OWN().map(([key]) => ({ key, keep: true }));
      const rows = col.map((c, i) => `<div class="stack" style="gap:4px" data-ci="${i}">
          <div class="row"><b class="grow">${esc(name(c.key))}</b>
            <button class="icon" data-up="${i}" ${i === 0 ? 'disabled' : ''} aria-label="${t('Up', 'Hoch')}">↑</button>
            <button class="icon" data-down="${i}" ${i + 1 === col.length ? 'disabled' : ''} aria-label="${t('Down', 'Runter')}">↓</button>
            <button class="icon" data-cdrop="${i}" ${col.length === 1 ? 'disabled' : ''} aria-label="${t('Remove', 'Entfernen')}">✕</button></div>
          <div class="small muted">${esc(note(c.key))}</div>
          <label class="switch small"><span>${t('Keep when space runs out', 'Festhalten, wenn es eng wird')}</span><input type="checkbox" data-keep="${i}" ${c.keep ? 'checked' : ''}></label></div>`).join('<hr>');
      const missing = own.filter(([k]) => !col.some((c) => c.key === k)).map(([k, l]) => [k, l]).concat(outside.filter((x) => !col.some((c) => c.key === x.key)).map((x) => [x.key, `${x.label} (${x.key})`]));
      return `<section class="card stack">${rows}
        ${col.length < 12 && missing.length ? `<select id="cadd"><option value="">${t('Add a tile …', 'Kachel hinzufügen …')}</option>${missing.map(([k, l]) => `<option value="${esc(k)}">${esc(l)}</option>`).join('')}</select>` : ''}
        <button id="creset">${t('Back to weather, timetable, homework, calendar', 'Zurück zu Wetter, Stundenplan, Hausaufgaben, Kalender')}</button></section>
        <section class="card tight stack"><b class="small">${t('How it looks this afternoon', 'So sieht es heute Nachmittag aus')}</b>${!dirty ? `<div class="frame ${upright ? 'portrait' : 'landscape'}"><img id="cpv" alt="${t('Preview', 'Vorschau')}" src="/info-preview?layout=${upright ? 'strip' : 'quarter'}&when=afternoon&t=${Date.now()}"></div>` : `<p class="small muted">${t('Save to see it.', 'Speichern, um es zu sehen.')}</p>`}</section>`;
    },
    wire: (ctx) => {
      const d = ctx.s.display;
      // the first change turns the column's own four into a list of the household's
      const list = () => { if (!d.column || !d.column.length) d.column = COLUMN_OWN().map(([key]) => ({ key, keep: true })); return d.column; };
      const change = (f) => () => { f(list()); ctx.redraw(); };
      $$('[data-up]').forEach((b) => b.onclick = change((l) => { const i = +b.dataset.up; [l[i - 1], l[i]] = [l[i], l[i - 1]]; }));
      $$('[data-down]').forEach((b) => b.onclick = change((l) => { const i = +b.dataset.down; [l[i + 1], l[i]] = [l[i], l[i + 1]]; }));
      $$('[data-cdrop]').forEach((b) => b.onclick = change((l) => l.splice(+b.dataset.cdrop, 1)));
      $$('[data-keep]').forEach((b) => b.onchange = change((l) => { l[+b.dataset.keep].keep = b.checked; }));
      if ($('#cadd')) $('#cadd').onchange = (e) => { if (!e.target.value) return; /* a planned dish should not vanish unnoticed: short of room it keeps its ingredients */ list().push({ key: e.target.value, keep: e.target.value === 'rahmen.recipe' }); ctx.redraw(); };
      // no list is the column's own four; the photo alone is "Never" on the Info page
      $('#creset').onclick = () => { d.column = []; ctx.redraw(); };
    },
  });
};

// A source that describes itself (src/sources/registry.rs): its page is drawn from its fields.
async function sourcePage(id) {
  const d = ((await api('/api/settings')).source_defs || []).find((x) => x.id === id);
  if (!d) { location.hash = '#/infos'; return; }
  const field = (f, v) => {
    const at = `data-f="${esc(f.key)}"`;
    const input = f.kind === 'lines'
      ? `<textarea ${at} rows="4" placeholder="${esc(f.placeholder)}">${esc((v || []).join('\n'))}</textarea>`
      : `<input type="${f.kind === 'secret' ? 'password' : 'text'}" ${at} autocomplete="off" value="${esc(v || '')}" placeholder="${esc(f.placeholder)}">`;
    return `<label class="field">${esc(f.label)}${input}</label>${f.help ? `<p class="small muted">${esc(f.help)}</p>` : ''}`;
  };
  return infoPage({
    title: d.name, status: (x) => x.source === id, intro: d.intro,
    body: ({ s }) => {
      const v = (s.sources || (s.sources = {}))[id] || (s.sources[id] = {});
      return `<section class="card stack">${d.fields.map((f) => field(f, v[f.key])).join('')}</section>`;
    },
    wire: (ctx) => {
      const v = ctx.s.sources[id];
      $$('[data-f]').forEach((el) => {
        const f = d.fields.find((x) => x.key === el.dataset.f);
        el.oninput = () => { v[f.key] = f.kind === 'lines' ? el.value.split(/[\n,]+/).map((x) => x.trim()).filter(Boolean) : el.value.trim(); ctx.touch(); };
      });
    },
  });
}

infoPages.kalender = () => infoPage({
  title: t('Calendars and waste collection', 'Kalender und Abfuhr'), status: (x) => x.source === 'calendar',
  intro: t('The grown-ups’ appointments from their calendars. A waste collection calendar is recognized and appears as a line like “Tomorrow: residual waste” in the weather tile, not among the appointments.', 'Die Termine der Erwachsenen aus ihren Kalendern. Ein Abfuhrkalender wird erkannt und steht als Zeile „Morgen: Restmüll“ in der Wetterkachel, nicht unter den Terminen.'),
  body: ({ s }) => `
    <section class="card">
      ${s.info.calendars.map((c, i) => `<div class="stack" style="gap:6px"><div class="row"><input type="text" data-c="name" data-i="${i}" value="${esc(c.name)}" placeholder="${t('Name (else from the calendar)', 'Name (sonst aus dem Kalender)')}" style="max-width:150px"><input type="url" class="grow" data-c="url" data-i="${i}" value="${esc(c.url)}" placeholder="https://calendar.google.com/calendar/ical/…/basic.ics"><button class="icon" data-cdel="${i}" aria-label="${t('Remove', 'Entfernen')}">✕</button></div>
        <label class="field small">${t('What it holds', 'Inhalt')}<select data-cw="${i}">
          <option value="" ${c.waste == null ? 'selected' : ''}>${t('Recognize by itself', 'Selbst erkennen')}</option>
          <option value="no" ${c.waste === false ? 'selected' : ''}>${t('Appointments', 'Termine')}</option>
          <option value="yes" ${c.waste === true ? 'selected' : ''}>${t('Waste collection (weather tile)', 'Abfuhrtermine (Wetterkachel)')}</option></select></label>
        <label class="switch small"><span>${t('Multi-day events under “The next days”', 'Mehrtägige Termine unter „Die nächsten Tage“')}<br><span class="muted">${t('such as business trips or school trips, so nobody forgets them', 'etwa Dienstreisen oder Klassenfahrten, damit sie niemand vergisst')}</span></span><input type="checkbox" data-cm="${i}" ${c.multiday !== false ? 'checked' : ''}></label>
        <div class="row"><button data-ctest="${i}">${t('Test connection', 'Verbindung testen')}</button><span class="small muted grow" id="ctest${i}"></span></div></div>`).join('')}
      <button id="cadd">${t('＋ Calendar', '＋ Kalender')}</button>
      <p class="small muted">${t('Google Calendar: the calendar’s settings › “Integrate calendar” › copy the <b>secret address in iCal format</b>. The address is secret like a password and stays on this server: once saved, only its host shows here. To change it, paste the new one over it.', 'Google Kalender: Einstellungen des Kalenders › „Kalender integrieren“ › <b>Privatadresse im iCal-Format</b> kopieren. Die Adresse ist geheim wie ein Passwort und bleibt auf diesem Server: Gespeichert ist hier nur noch ihr Server zu sehen. Zum Ändern die neue darüber einfügen.')}</p>
    </section>
    <section class="card"><h2>${t('Waste collection calendar', 'Abfuhrkalender')}</h2>
      <label class="field">${t('Collection service', 'Abfuhrdienst')}<select id="wprov"></select></label>
      <div id="wlink" class="stack" style="gap:6px">
        <div class="row"><input type="url" id="wurl" class="grow" placeholder="https://…/abfuhrkalender.ics"><button id="wadd">${t('Add', 'Eintragen')}</button></div>
        <p class="small muted">${t('Most collection services offer their dates for your address as a calendar subscription (iCal, ICS or “subscribe”) on their website or app. Copy that link here.', 'Die meisten Abfuhrdienste bieten ihre Termine für die eigene Adresse als Kalender-Abo an (iCal, ICS oder „abonnieren“), auf ihrer Website oder in ihrer App. Diesen Link hier einfügen.')}</p>
      </div>
      <div id="wsearch" class="stack" style="gap:6px" hidden>
        <div class="row"><select id="wtown" class="grow"><option value="">${t('Town …', 'Ort …')}</option></select></div>
        <div class="row"><select id="wstreet" class="grow" disabled><option value="">${t('Street …', 'Straße …')}</option></select><input type="text" id="wnr" placeholder="${t('No.', 'Nr.')}" style="max-width:80px"><button id="wgo" disabled>${t('Search', 'Suchen')}</button></div>
        <span class="small muted" id="whint"></span>
      </div>
      <span class="small muted" id="wout"></span>
    </section>`,
  wire: (ctx) => {
    const info = ctx.s.info;
    $$('[data-c]').forEach((i) => i.onchange = () => { info.calendars[i.dataset.i][i.dataset.c] = i.value.trim(); ctx.touch(); });
    // a stored link shows as its host and dots: whatever is typed or pasted into it replaces
    // all of it (a select() on focus alone is undone by Safari's mouseup)
    const masked = (i) => i.value.includes('••••••••');
    $$('[data-c="url"]').forEach((i) => {
      i.onfocus = () => { if (masked(i)) i.select(); };
      i.addEventListener('paste', (e) => {
        if (!masked(i)) return;
        e.preventDefault();
        i.value = (e.clipboardData ? e.clipboardData.getData('text') : '').trim();
        i.dispatchEvent(new Event('change'));
      });
      i.addEventListener('beforeinput', (e) => { if (masked(i) && /^(insert|delete)/.test(e.inputType)) i.value = ''; });
    });
    $$('[data-cdel]').forEach((b) => b.onclick = () => { info.calendars.splice(b.dataset.cdel, 1); ctx.redraw(); });
    $$('[data-cm]').forEach((i) => i.onchange = () => { info.calendars[i.dataset.cm].multiday = i.checked; ctx.touch(); });
    $('#cadd').onclick = () => { info.calendars.push({ name: '', url: '', multiday: true }); ctx.redraw(); };
    $$('[data-ctest]').forEach((b) => b.onclick = async () => {
      const c = info.calendars[b.dataset.ctest]; const out = $('#ctest' + b.dataset.ctest);
      if (!c.url.trim()) { out.textContent = t('Address missing', 'Adresse fehlt'); out.style.color = 'var(--red)'; return; }
      b.disabled = true; out.textContent = t('Fetching …', 'Hole …'); out.style.color = '';
      try { const r = await api('/api/info/calendar-test', { method: 'POST', json: { url: c.url, key: c.key || '' } }); out.textContent = r.message; out.style.color = r.ok ? 'var(--green)' : 'var(--red)'; } catch (e) { out.textContent = e.message; out.style.color = 'var(--red)'; }
      b.disabled = false;
    });
    $$('[data-cw]').forEach((i) => i.onchange = () => {
      const c = info.calendars[i.dataset.cw];
      if (i.value) c.waste = i.value === 'yes'; else delete c.waste;
      ctx.touch();
    });
    // provider → (a pasted link) or town → street (+ number) → iCal link as a new calendar
    const prov = $('#wprov'), town = $('#wtown'), street = $('#wstreet'), nr = $('#wnr'), go = $('#wgo'), out = $('#wout'), hint = $('#whint');
    let provs = [];
    const say = (msg, bad) => { out.textContent = msg; out.style.color = bad ? 'var(--red)' : ''; };
    const fill = (sel, items, first) => { sel.innerHTML = `<option value="">${first}</option>` + items.map((i) => `<option value="${esc(i.id)}">${esc(i.label)}</option>`).join(''); };
    const addCal = (url, note, stored) => {
      if (stored) { say((note ? note + ' · ' : '') + t('This calendar is stored already.', 'Dieser Kalender ist schon eingetragen.')); return; }
      if (!info.calendars.some((c) => c.url === url)) info.calendars.push({ name: t('Waste collection', 'Abfuhrtermine'), url, multiday: false, waste: true });
      ctx.redraw();
      toast((note ? note + ' · ' : '') + t('Added. Save at the top, then it will be fetched.', 'Eingetragen. Oben speichern, dann wird er geholt.'));
    };
    const cur = () => provs.find((x) => x.id === prov.value) || {};
    // a street to choose, or none (an OpenERZ municipality with a single area)
    let needStreet = true;
    const ready = () => { go.disabled = !town.value || (needStreet && !street.value); };
    const pick = async () => {
      const p = cur();
      wasteProvider = p.id || '';
      $('#wlink').hidden = !!p.search; $('#wsearch').hidden = !p.search; nr.hidden = !p.number;
      street.disabled = true; go.disabled = true; hint.textContent = ''; say('');
      fill(street, [], t('Street …', 'Straße …'));
      if (!p.search) return;
      fill(town, [], t('Town …', 'Ort …'));
      say(t('Fetching towns …', 'Hole Orte …'));
      try {
        const towns = await api('/api/info/waste-towns', { method: 'POST', json: { provider: p.id } });
        if (prov.value === p.id) { fill(town, towns.items, t('Town …', 'Ort …')); say(''); }
      } catch (e) { say(e.message, true); }
    };
    (async () => {
      try {
        provs = (await api('/api/info/waste-providers')).providers;
        prov.innerHTML = provs.map((x) => `<option value="${esc(x.id)}">${esc(x.name)}</option>`).join('');
        if (provs.some((x) => x.id === wasteProvider)) prov.value = wasteProvider;
        pick();
      } catch (e) { say(e.message, true); }
    })();
    prov.onchange = pick;
    // the link is tried before it is added; webcal:// is https:// or, failing that, http://
    $('#wadd').onclick = async () => {
      const url = $('#wurl').value.trim();
      if (!/^(https?|webcal):\/\//i.test(url)) { say(t('That is not a link (https://…)', 'Das ist kein Link (https://…)'), true); return; }
      const tries = /^webcal:/i.test(url) ? [url.replace(/^webcal:/i, 'https:'), url.replace(/^webcal:/i, 'http:')] : [url];
      const add = $('#wadd'); add.disabled = true; say(t('Fetching …', 'Hole …'));
      let last = '';
      for (const u of tries) {
        try {
          const r = await api('/api/info/calendar-test', { method: 'POST', json: { url: u } });
          if (r.ok) { add.disabled = false; addCal(u, r.message, r.stored); return; }
          last = r.message;
        } catch (e) { last = e.message; }
      }
      add.disabled = false; say(last, true);
    };
    town.onchange = async () => {
      street.disabled = true; go.disabled = true; hint.textContent = ''; needStreet = true; fill(street, [], t('Street …', 'Straße …'));
      if (!town.value) return;
      say(t('Fetching streets …', 'Hole Straßen …'));
      try {
        const r = await api('/api/info/waste-streets', { method: 'POST', json: { provider: prov.value, town: town.value } });
        needStreet = r.items.length > 0;
        fill(street, r.items, needStreet ? t('Street …', 'Straße …') : t('(none needed)', '(nicht nötig)'));
        street.disabled = !needStreet; hint.textContent = r.hint || ''; say(''); ready();
      } catch (e) { say(e.message, true); }
    };
    street.onchange = ready;
    go.onclick = async () => {
      if (cur().number && !nr.value.trim()) { say(t('House number missing', 'Hausnummer fehlt'), true); return; }
      go.disabled = true; say(t('Searching …', 'Suche …'));
      try {
        const r = await api('/api/info/waste-feed', { method: 'POST', json: { provider: prov.value, town: town.value, street: street.value, number: nr.value } });
        addCal(r.url, '', r.stored);
      } catch (e) { say(e.message, true); go.disabled = false; }
    };
  },
});

// Schule: WebUntis per child
infoPages.schule = () => {
  const schools = {}; // kid index → school search hits
  const down = {}; // kid index → the server's hint when the school search itself is down
  // A pasted WebUntis address (https://example.webuntis.com/WebUntis/?school=example#/…)
  // carries server and login name: no search needed.
  const untisAddress = (s) => {
    if (!/^https?:\/\//i.test(s) && !/webuntis\.\w+/i.test(s)) return null;
    try { const a = new URL(/^https?:\/\//i.test(s) ? s : `https://${s}`); return { server: a.hostname, school: (a.searchParams.get('school') || '').trim() }; } catch { return null; }
  };
  const kidCard = (k, i) => `
    <section class="card" data-kid="${i}">
      <div class="spread"><h2>${esc(k.name || t('Child', 'Kind'))}</h2><button class="icon" data-kdel="${i}" aria-label="${t('Remove', 'Entfernen')}">✕</button></div>
      <label class="field">${t('Name on the frame', 'Name auf dem Rahmen')}<input type="text" data-k="name" data-i="${i}" value="${esc(k.name)}" placeholder="${t('e.g. Mia', 'z. B. Mia')}"></label>
      <div class="row"><input type="text" class="grow" data-ksearch="${i}" placeholder="${t('Search a school, e.g. Goethe-Gymnasium', 'Schule suchen, z. B. Goethe-Gymnasium')}"><button data-kfind="${i}">${t('Search', 'Suchen')}</button></div>
      <div class="list small">${(schools[i] || []).map((sc, j) => `<button class="spread hit" data-kpick="${i}" data-j="${j}"><span>${esc(sc.name)}<span class="muted"> · ${esc(sc.address)}</span></span><span class="muted">${t('choose', 'wählen')}</span></button>`).join('')}</div>
      ${down[i] ? `<p class="small" style="color:var(--red)">${esc(down[i])}</p>` : ''}
      <div class="row"><label class="field grow">${t('School', 'Schule')}<input type="text" data-k="school" data-i="${i}" value="${esc(k.school)}" placeholder="${t('Name or login name of the school', 'Name oder Anmeldename der Schule')}"></label>
        <label class="field grow">${t('WebUntis server', 'WebUntis-Server')} <span class="muted">${t('(found automatically)', '(wird ermittelt)')}</span><input type="text" data-k="server" data-i="${i}" value="${esc(k.server)}" placeholder="${t('empty, or the WebUntis address', 'leer, oder die WebUntis-Adresse')}"></label></div>
      <div class="row"><label class="field grow">${t('User name', 'Benutzername')}<input type="text" data-k="user" data-i="${i}" value="${esc(k.user)}" autocomplete="off"></label>
        <label class="field grow">${t('Password', 'Passwort')}<input type="password" data-k="password" data-i="${i}" value="${esc(k.password)}" autocomplete="new-password"></label></div>
      <details><summary class="small muted">${t('Parent account: whose timetable?', 'Elternzugang: wessen Stundenplan?')}</summary>
        <div class="row"><label class="field grow">${t('Type', 'Typ')}<select data-k="element_type" data-i="${i}">${[[0, t('The account’s own timetable', 'Eigener Plan des Zugangs')], [5, t('Student (Id)', 'Schüler/in (Id)')], [1, t('Class (Id)', 'Klasse (Id)')]].map(([v, l]) => `<option value="${v}" ${Number(k.element_type) === v ? 'selected' : ''}>${l}</option>`).join('')}</select></label>
          <label class="field grow">Id<input type="number" data-k="element_id" data-i="${i}" value="${k.element_id || ''}"></label></div>
        <p class="small muted">${t('The Id is in the address bar of WebUntis when you open the child’s timetable (…elementId=1234).', 'Die Id steht in WebUntis in der Adresszeile, wenn man den Stundenplan des Kindes öffnet (…elementId=1234).')}</p></details>
      <div class="row"><button data-ktest="${i}">${t('Test connection', 'Verbindung testen')}</button><span class="small muted grow" id="ktest${i}"></span></div>
    </section>`;
  return infoPage({
    title: t('School', 'Schule'), status: (x) => x.source === 'untis',
    intro: t('Timetable, substitutions and homework per child from WebUntis. The school is enough: rahmen finds the server and login name itself when testing and saving. Or paste the address of your school’s WebUntis page; that also works while the school search is down.', 'Stundenplan, Vertretungen und Hausaufgaben je Kind aus WebUntis. Schule reicht: Server und Anmeldename ermittelt rahmen beim Testen und Speichern selbst. Oder die Adresse der WebUntis-Seite der Schule einfügen; das geht auch, wenn die Schulsuche ausgefallen ist.'),
    body: ({ s }) => `
      <label class="field" style="flex-direction:row;align-items:center;gap:8px">${t('Fetch at', 'Abruf um')}<input type="time" id="ftime" value="${esc(s.info.untis.fetch_time)}"></label>
      ${s.info.untis.kids.map(kidCard).join('')}
      <button id="kadd">${t('＋ Child', '＋ Kind')}</button>`,
    wire: (ctx) => {
      const u = ctx.s.info.untis;
      $('#ftime').onchange = (e) => { u.fetch_time = e.target.value; ctx.touch(); };
      $$('[data-k]').forEach((i) => i.onchange = () => {
        const k = u.kids[i.dataset.i];
        k[i.dataset.k] = i.dataset.k.startsWith('element') ? Number(i.value || 0) : (i.dataset.k === 'password' ? i.value : i.value.trim());
        ctx.touch();
        if (i.dataset.k === 'name') $('h2', i.closest('[data-kid]')).textContent = k.name || t('Child', 'Kind');
      });
      $$('[data-kdel]').forEach((b) => b.onclick = () => { if (confirm(t('Remove this child?', 'Dieses Kind entfernen?'))) { u.kids.splice(b.dataset.kdel, 1); ctx.redraw(); } });
      $('#kadd').onclick = () => {
        const last = u.kids[u.kids.length - 1] || { server: '', school: '' }; // siblings: same school
        u.kids.push({ name: '', server: last.server, school: last.school, user: '', password: '', element_type: 0, element_id: 0 }); ctx.redraw();
      };
      $$('[data-kfind]').forEach((b) => b.onclick = async () => {
        const i = b.dataset.kfind; const name = $(`[data-ksearch="${i}"]`).value.trim(); if (!name) return;
        const addr = untisAddress(name);
        if (addr) {
          const k = u.kids[i]; k.server = addr.server; k.school = addr.school || k.school;
          delete schools[i]; delete down[i]; ctx.redraw();
          toast(t('School taken from the address. Enter user name and password, then test.', 'Schule aus der Adresse übernommen. Benutzername und Passwort eintragen, dann testen.'));
          return;
        }
        b.disabled = true;
        try {
          const r = await api('/api/info/untis-schools', { method: 'POST', json: { name } });
          schools[i] = r.schools;
          if (r.down) down[i] = r.down; else { delete down[i]; if (!r.schools.length) toast(t('No school found', 'Keine Schule gefunden')); }
          ctx.draw(); $(`[data-ksearch="${i}"]`).value = name;
        } catch (e) { fail(e); b.disabled = false; }
      });
      onEnter('[data-ksearch]', (inp) => $(`[data-kfind="${inp.dataset.ksearch}"]`));
      $$('[data-kpick]').forEach((b) => b.onclick = () => {
        const sc = schools[b.dataset.kpick][b.dataset.j]; const k = u.kids[b.dataset.kpick];
        k.server = sc.server; k.school = sc.login_name; delete schools[b.dataset.kpick]; delete down[b.dataset.kpick]; ctx.redraw();
      });
      $$('[data-ktest]').forEach((b) => b.onclick = async () => {
        const out = $(`#ktest${b.dataset.ktest}`); out.textContent = t('Checking …', 'Prüfe …'); b.disabled = true;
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
  // an application that sent the person here to sign in (OAuth) gets them back
  const next = sessionStorage.getItem('rahmen.next');
  sessionStorage.removeItem('rahmen.next');
  if (next && next.startsWith('/oauth/authorize?')) { location.href = next; return; }
  const back = sessionStorage.getItem('rahmen.back');
  sessionStorage.removeItem('rahmen.back');
  location.hash = back && !back.startsWith('#/anmelden') ? back : '#/jetzt';
}

const b64u = {
  enc: (buf) => btoa(String.fromCharCode(...new Uint8Array(buf))).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, ''),
  dec: (s) => Uint8Array.from(atob(s.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - s.length % 4) % 4)), (c) => c.charCodeAt(0)),
};
const deviceName = () => /iPhone/.test(navigator.userAgent) ? 'iPhone' : /iPad/.test(navigator.userAgent) ? 'iPad' : /Android/.test(navigator.userAgent) ? t('Android phone', 'Android-Handy') : t('Computer', 'Computer');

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
const passkeyError = (e) => e.name === 'NotAllowedError' ? t('Cancelled.', 'Abgebrochen.') : e.name === 'InvalidStateError' ? t('This device already has a passkey for the frame.', 'Auf diesem Gerät gibt es schon einen Passkey für den Rahmen.') : (e.message || String(e));

routes.anmelden = async (_, params) => {
  const a = await api('/api/auth');
  if (a.signed_in) return afterLogin();
  const shared = params.get('geteilt') ? `<div class="warn">${t('What you shared did not arrive because you were not signed in. Please share it again after signing in.', 'Das Geteilte ist nicht angekommen, weil du nicht angemeldet warst. Bitte nach dem Anmelden noch einmal teilen.')}</div>` : '';
  const head = `<div class="login stack"><div style="text-align:center"><img src="/icon.svg" width="72" height="72" alt=""><h1>${t('Photo frame', 'Bilderrahmen')}</h1></div>${shared}`;
  const code = params.get('code') || '';
  if (a.lan && a.setup) {
    view.innerHTML = `${head}<section class="card stack">
      <b>${t('Welcome! First set a password.', 'Willkommen! Lege zuerst ein Passwort fest.')}</b>
      <p class="small muted">${t('Everyone in the household signs in with it on the home Wi-Fi. That is all it takes; only whoever later wants to open the frame from away via Tailscale also sets up a passkey for that.', 'Alle im Haushalt melden sich im WLAN damit an. Mehr braucht es nicht; nur wer den Rahmen später über Tailscale auch von unterwegs öffnen will, richtet dafür zusätzlich einen Passkey ein.')}</p>
      <label class="field">${t('Password (at least 8 characters)', 'Passwort (mindestens 8 Zeichen)')}<input type="password" id="pw1" autocomplete="new-password"></label>
      <label class="field">${t('Once more', 'Noch einmal')}<input type="password" id="pw2" autocomplete="new-password"></label>
      <button class="primary big" id="go">${t('Set and sign in', 'Festlegen und anmelden')}</button></section></div>`;
    $('#go').onclick = async () => {
      if ($('#pw1').value !== $('#pw2').value) return toast(t('The two entries differ.', 'Die beiden Eingaben sind verschieden.'));
      try { await api('/api/auth/setup', { method: 'POST', json: { password: $('#pw1').value } }); toast(t('Password set', 'Passwort festgelegt')); afterLogin(); } catch (e) { fail(e); }
    };
    onEnter('#pw2', () => $('#go'));
  } else if (a.lan) {
    view.innerHTML = `${head}<section class="card stack">
      <label class="field">${t('Password', 'Passwort')}<input type="password" id="pw" autocomplete="current-password" autofocus></label>
      <button class="primary big" id="go">${t('Sign in', 'Anmelden')}</button>
      <p class="small muted">${t('The password was set by whoever set up the frame. You stay signed in on this device.', 'Das Passwort hat festgelegt, wer den Rahmen eingerichtet hat. Du bleibst auf diesem Gerät angemeldet.')}</p></section></div>`;
    $('#go').onclick = async () => {
      try { await api('/api/auth/login', { method: 'POST', json: { password: $('#pw').value } }); afterLogin(); } catch (e) { fail(e); $('#pw').select(); }
    };
    onEnter('#pw', () => $('#go'));
    $('#pw').focus();
  } else if (a.https && window.PublicKeyCredential) {
    view.innerHTML = `${head}<section class="card stack">
      <button class="primary big" id="pk">${t('Sign in with passkey', 'Mit Passkey anmelden')}</button>
      <p class="small muted">${t('When away, you sign in with this device’s passkey (fingerprint, face or screen lock).', 'Von unterwegs meldest du dich mit dem Passkey dieses Geräts an (Fingerabdruck, Gesicht oder Displaysperre).')}</p></section>
      <section class="card stack"><b>${t('Set up a new device', 'Neues Gerät einrichten')}</b>
      <p class="small muted">${t('At home on the Wi-Fi, get a code under Settings › Access, then enter it here.', 'Zu Hause im WLAN unter Einstellungen › Zugang einen Code holen, dann hier eingeben.')}</p>
      <label class="field">${t('Code', 'Code')}<input type="text" id="code" inputmode="numeric" autocomplete="one-time-code" value="${esc(code)}" placeholder="1234 5678"></label>
      <label class="field">${t('Name of this device', 'Name dieses Geräts')}<input type="text" id="pkname" value="${esc(deviceName())}"></label>
      <button class="btn big" id="reg">${t('Create passkey', 'Passkey anlegen')}</button></section></div>`;
    $('#pk').onclick = async () => { try { await passkeyLogin(); afterLogin(); } catch (e) { toast(passkeyError(e), 5000); } };
    $('#reg').onclick = async () => {
      try { await passkeyRegister($('#code').value, $('#pkname').value); toast(t('Passkey created', 'Passkey angelegt')); afterLogin(); } catch (e) { toast(passkeyError(e), 6000); }
    };
    if (code) $('#reg').classList.add('primary');
  } else {
    view.innerHTML = a.lan_url
      ? `${head}<div class="warn">${t('You are here via Tailscale, not via the home Wi-Fi (Tailscale runs on this device and routes the name there). Via Tailscale only a passkey works.', 'Du bist über Tailscale hier, nicht über das WLAN (auf diesem Gerät läuft Tailscale und leitet den Namen dorthin). Über Tailscale geht nur ein Passkey.')}</div><a class="btn big primary" href="${esc(a.lan_url)}/">${t('Open on the Wi-Fi', 'Im WLAN öffnen')}: ${esc(a.lan_url.replace(/^http:\/\//, ''))}</a></div>`
      : `${head}<div class="warn">${t('Signing in is not possible from here. Open the photo frame at home on the Wi-Fi (or, if set up, via the Tailscale HTTPS address).', 'Von hier aus geht keine Anmeldung. Öffne den Bilderrahmen zu Hause im WLAN (oder, falls eingerichtet, über die HTTPS-Adresse von Tailscale).')}</div></div>`;
  }
};

// The way from outside, as Tailscale on the server reports it: what is done, and the one
// next step with its command. Read only; the commands are run by a person on the server.
async function outsideSection(el, check) {
  const o = await api(`/api/auth/outside${check ? '?check=1' : ''}`);
  if (!el.isConnected) return;
  const sudo = o.os === 'linux' ? 'sudo ' : '';
  const cmd = (c) => `<input type="text" class="cmd" readonly value="${esc(c)}">`;
  const p = (html) => `<p class="small">${html}</p>`;
  const link = (u) => `<a href="${esc(u)}" target="_blank" rel="noopener">${esc(u.replace(/^https:\/\//, ''))}</a>`;
  const order = ['missing', 'daemon', 'login', 'approval', 'stopped', 'closed', 'tailnet', 'open'];
  const at = order.indexOf(o.step);
  const funnel = `${sudo}tailscale funnel --bg ${o.port}`;
  const now = {
    missing: () => (o.os === 'linux'
      ? p(t('Tailscale was not found on the server. Run this there (on a NAS, install Tailscale from its package centre instead):', 'Auf dem Server wurde kein Tailscale gefunden. Dort ausführen (auf einem NAS stattdessen Tailscale aus dem Paketzentrum installieren):')) + cmd('curl -fsSL https://tailscale.com/install.sh | sh')
      : p(t(`Tailscale was not found on the server. Install it there from ${link('https://tailscale.com/download')}.`, `Auf dem Server wurde kein Tailscale gefunden. Dort von ${link('https://tailscale.com/download')} installieren.`)))
      + (o.seen ? p(t(`The frame was opened as ${esc(o.seen)} before. If Tailscale runs elsewhere (on the NAS itself, next to a container), rahmen cannot ask it and this list stays here; the address may work all the same.`, `Der Rahmen wurde schon einmal als ${esc(o.seen)} geöffnet. Läuft Tailscale woanders (auf dem NAS selbst, neben einem Container), kann rahmen es nicht fragen und diese Liste bleibt hier stehen; die Adresse kann trotzdem gehen.`)) : ''),
    daemon: () => (o.os === 'linux'
      ? p(t('Tailscale is installed, but its service does not answer. Right after a restart, wait a moment and check again; otherwise start it on the server:', 'Tailscale ist installiert, aber sein Dienst antwortet nicht. Kurz nach einem Neustart einen Moment warten und neu prüfen; sonst auf dem Server starten:')) + cmd('sudo systemctl enable --now tailscaled')
      : p(t('Tailscale is installed, but does not answer. Start the Tailscale app on the server.', 'Tailscale ist installiert, antwortet aber nicht. Die Tailscale-App auf dem Server starten.'))),
    login: () => p(t('Nobody has signed in to Tailscale on the server yet. This prints a link; open it and sign in (the free account is enough):', 'Auf dem Server ist noch niemand bei Tailscale angemeldet. Das hier gibt einen Link aus; öffnen und anmelden (das kostenlose Konto reicht):')) + cmd(`${sudo}tailscale up`),
    approval: () => p(t(`The server is signed in and waits for approval in your Tailscale account: ${link('https://login.tailscale.com/admin/machines')}.`, `Der Server ist angemeldet und wartet auf die Freigabe in eurem Tailscale-Konto: ${link('https://login.tailscale.com/admin/machines')}.`)),
    stopped: () => p(t('Tailscale is switched off on the server. Switch it on:', 'Tailscale ist auf dem Server ausgeschaltet. Einschalten:')) + cmd(`${sudo}tailscale up`),
    closed: () => p(t('Tailscale does not hand the frame on yet. Run this on the server; it stays on after restarts:', 'Tailscale reicht den Rahmen noch nicht weiter. Auf dem Server ausführen; es bleibt nach Neustarts an:')) + cmd(funnel)
      + p(t('The first time the command prints a link instead, to allow Funnel in your Tailscale account. Follow it, then run the command again.', 'Beim ersten Mal gibt der Befehl stattdessen einen Link aus, um Funnel in eurem Tailscale-Konto zu erlauben. Dem folgen, dann den Befehl noch einmal ausführen.'))
      + (o.unsure && o.host ? p(t(`rahmen could not ask Tailscale what it hands on. If you have done this already, try ${link('https://' + o.host)}.`, `rahmen konnte Tailscale nicht fragen, was es weiterreicht. Falls das schon erledigt ist: ${link('https://' + o.host)} ausprobieren.`)) : ''),
  }[o.step];
  const reached = !o.reached ? '' : o.reached.ok
    ? `<div class="hint">${t('The address leads to this server. For the way from the internet, open it once on a phone with Wi-Fi switched off.', 'Die Adresse führt zu diesem Server. Für den Weg aus dem Internet einmal auf einem Handy mit ausgeschaltetem WLAN öffnen.')}</div>`
    : `<div class="warn">${t('The address did not lead to this server', 'Die Adresse hat nicht zu diesem Server geführt')} (${esc(o.reached.error)}).</div>`;
  const offPort = o.url && (new URL(o.url).port || '443');
  const there = !o.url ? '' : (o.step === 'open'
    ? p(t(`Open to the internet at ${link(o.url)}; phones need no Tailscale. Only a passkey gets in.`, `Offen im Internet unter ${link(o.url)}; Handys brauchen kein Tailscale. Hinein kommt nur, wer einen Passkey hat.`))
      + p(`<span class="muted">${t('To switch it off again:', 'Wieder abschalten:')}</span>`) + cmd(`${sudo}tailscale funnel --https=${offPort} off`)
    : p(t(`Reachable at ${link(o.url)} for devices that run Tailscale themselves and are in your tailnet. For phones without Tailscale, open it to the internet instead:`, `Erreichbar unter ${link(o.url)} für Geräte, auf denen selbst Tailscale läuft und die in eurem Tailnet sind. Für Handys ohne Tailscale stattdessen ins Internet öffnen:`)) + cmd(funnel)
      + `<div><button class="btn" id="outagain">${t('Done, check again', 'Erledigt, neu prüfen')}</button></div>`)
    + p(`<span class="muted">${t('Opened at this address, Android also offers “Share → rahmen”, and <a href="#/rahmen">Settings › Frame</a> can set up a small panel by USB itself (Chrome or Edge; on a phone only where its Chrome can talk to USB devices).', 'Unter dieser Adresse geöffnet bietet Android auch „Teilen → rahmen“ an, und <a href="#/rahmen">Einstellungen › Rahmen</a> kann ein kleines Panel per USB selbst einrichten (Chrome oder Edge; am Handy nur, wo dessen Chrome mit USB-Geräten sprechen kann).')}</span>`)
    + `<div><button class="btn" id="outcheck">${t('Test the address', 'Adresse testen')}</button></div>${reached}`;
  // [title, done from this step on, the steps at which it is the next thing to do]
  const steps = [
    [t('Tailscale on the server', 'Tailscale auf dem Server'), 1, ['missing']],
    [t('Signed in and running', 'Angemeldet und eingeschaltet'), 5, ['daemon', 'login', 'approval', 'stopped']],
    [t('The frame handed on to the outside', 'Der Rahmen nach außen weitergereicht'), 6, ['closed']],
  ];
  el.innerHTML = steps.map(([title, from, mine], i) => {
    const done = at >= from, cur = mine.includes(o.step);
    return `<div class="step${done ? ' done' : cur ? '' : ' later'}"><span class="stepno">${done ? '✓' : i + 1}</span><div class="grow stack">
      <b>${title}</b>${i === 1 && done && o.host ? `<span class="small muted">${esc(o.host)}</span>` : ''}${cur ? now() : ''}${i === 2 && done ? there : ''}
      ${cur ? `<div><button class="btn" id="outagain">${t('Done, check again', 'Erledigt, neu prüfen')}</button></div>` : ''}</div></div>`;
  }).join('');
  $$('.cmd', el).forEach((i) => { i.onfocus = () => { i.select(); try { navigator.clipboard.writeText(i.value); toast(t('Copied.', 'Kopiert.')); } catch (_) {} }; });
  const again = (withCheck) => async (e) => { e.target.disabled = true; try { await outsideSection(el, withCheck); } catch (err) { e.target.disabled = false; fail(err); } };
  if ($('#outagain', el)) $('#outagain', el).onclick = again(false);
  if ($('#outcheck', el)) $('#outcheck', el).onclick = again(true);
}

routes.zugang = async () => {
  const [a, z] = await Promise.all([api('/api/auth'), api('/api/auth/access')]);
  const keys = z.passkeys.map((k) => `<div class="spread" style="padding:8px 0;border-top:1px solid var(--line)">
      <span><b>${esc(k.name)}</b>${k.this ? ` <span class="pill">${t('this device', 'dieses Gerät')}</span>` : ''}<br>
      <span class="small muted">${t('set up', 'eingerichtet')} ${fmtDay(k.created_at)}${k.last_used ? t(` · last used ${ago(k.last_used)}`, ` · zuletzt ${ago(k.last_used)}`) : ''}</span></span>
      <button class="btn" data-del="${k.id}">${t('Remove', 'Entfernen')}</button></div>`).join('');
  view.innerHTML = `<div class="spread"><a class="btn" href="#/einstellungen">${t('‹ Settings', '‹ Einstellungen')}</a></div>
    <h1>${t('Access', 'Zugang')}</h1>
    <p class="small muted">${t('At home on the Wi-Fi, you sign in with the shared password. That is enough for everything at home.', 'Zu Hause im WLAN meldet ihr euch mit dem gemeinsamen Passwort an. Das reicht für alles im Haus.')}</p>
    <section class="card stack"><b>${t('When away (optional)', 'Von unterwegs (freiwillig)')}</b>
      <p class="small muted">${t('Only if the frame can be reached via Tailscale: then a passkey gets you in from away too, and Android offers “Share → rahmen”. Without Tailscale everything else works just the same.', 'Nur wenn der Rahmen über Tailscale erreichbar ist: dann kommt ihr mit einem Passkey auch von unterwegs hinein, und Android bietet „Teilen → rahmen“ an. Ohne Tailscale funktioniert alles andere genauso.')}</p>
      <div id="outside"><p class="small muted">${t('Asking Tailscale …', 'Frage Tailscale …')}</p></div>
      <div class="step${z.passkeys.length ? ' done' : ''}"><span class="stepno">${z.passkeys.length ? '✓' : 4}</span><div class="grow stack">
        <b>${t('A passkey on each device that should get in', 'Ein Passkey auf jedem Gerät, das hinein soll')}</b>
        ${keys || `<p class="small muted">${t('None set up yet.', 'Noch keiner eingerichtet.')}</p>`}
        ${a.lan ? `<button class="primary" id="newcode">${t('Set up a device for when away', 'Gerät für unterwegs einrichten')}</button><div id="codebox"></div>` : `<p class="small muted">${t('New passkeys are set up at home on the Wi-Fi.', 'Neue Passkeys richtet ihr zu Hause im WLAN ein.')}</p>`}
      </div></div>
    </section>
    ${a.lan ? `<section class="card stack"><b>${t('Change password', 'Passwort ändern')}</b>
      <label class="field">${t('Current password', 'Bisheriges Passwort')}<input type="password" id="old" autocomplete="current-password"></label>
      <label class="field">${t('New password (at least 8 characters)', 'Neues Passwort (mindestens 8 Zeichen)')}<input type="password" id="new" autocomplete="new-password"></label>
      <button class="btn" id="chpw">${t('Change', 'Ändern')}</button>
      <p class="small muted">${t(`All other devices signed in with the password (currently ${z.password_sessions}) have to sign in again afterwards.`, `Alle anderen Geräte, die mit dem Passwort angemeldet sind (gerade ${z.password_sessions}), müssen sich danach neu anmelden.`)}</p></section>` : ''}
    <section class="card stack" id="tokens"></section>
    <button class="btn big" id="logout">${t('Sign out on this device', 'Auf diesem Gerät abmelden')}</button>`;
  tokenSection($('#tokens')).catch(fail);
  outsideSection($('#outside')).catch(fail);
  $$('[data-del]').forEach((b) => b.onclick = async () => {
    if (!confirm(t('Remove this passkey? That device can then no longer get in from away.', 'Diesen Passkey entfernen? Das Gerät kommt dann von unterwegs nicht mehr hinein.'))) return;
    try { await api(`/api/auth/passkeys/${b.dataset.del}`, { method: 'DELETE' }); toast(t('Removed', 'Entfernt')); route(); } catch (e) { fail(e); }
  });
  if ($('#newcode')) $('#newcode').onclick = async () => {
    try {
      const c = await api('/api/auth/code', { method: 'POST' });
      $('#codebox').innerHTML = `<div class="hint stack">
        <div class="code">${esc(c.code)}</div>
        <div class="small">${t(`Valid for ${c.minutes} minutes, and only once.`, `Gilt ${c.minutes} Minuten und nur einmal.`)}</div>
        ${c.url ? `<div class="qr">${c.qr}</div>
          <div class="small">${t(`On the device that should get the passkey: turn on Tailscale, then scan the QR code or open <a href="${esc(c.url)}">this link</a>. Tap “Create passkey” there.`, `Mit dem Gerät, das den Passkey bekommen soll: Tailscale einschalten, dann den QR-Code scannen oder <a href="${esc(c.url)}">diesen Link</a> öffnen. Dort „Passkey anlegen“ tippen.`)}</div>`
        : `<div class="small">${t('On the device with Tailscale, open the frame’s HTTPS address (…ts.net) and enter the code there. The server does not know a Tailscale address yet: Tailscale is off here or not installed. Without Tailscale you don’t need a passkey.', 'Auf dem Gerät mit Tailscale die HTTPS-Adresse des Rahmens öffnen (…ts.net) und dort den Code eingeben. Der Server kennt noch keine Tailscale-Adresse: Tailscale ist hier aus oder nicht installiert. Ohne Tailscale braucht es keinen Passkey.')}</div>`}
      </div>`;
    } catch (e) { fail(e); }
  };
  if ($('#chpw')) $('#chpw').onclick = async () => {
    try { const r = await api('/api/auth/password', { method: 'POST', json: { old: $('#old').value, new: $('#new').value } }); toast(t(`Password changed${r.signed_out ? `, ${r.signed_out} others signed out` : ''}`, `Passwort geändert${r.signed_out ? `, ${r.signed_out} andere abgemeldet` : ''}`)); route(); } catch (e) { fail(e); }
  };
  $('#logout').onclick = async () => { await api('/api/auth/logout', { method: 'POST' }); location.hash = '#/anmelden'; };
};

// -- Tiles, pages of small panels, access tokens -------------------------------------
// All of it goes through the operations (/api/op/<name>), the same ones scripts and agents use.
const op = (name, args = {}) => api(`/api/op/${name}`, { method: 'POST', json: args });
async function opImage(name, args) {
  const r = await fetch(`/api/op/${name}`, { method: 'POST', headers: { 'content-type': 'application/json', 'x-lang': LANG }, body: JSON.stringify(args) });
  if (!r.ok) throw new Error(((await r.json().catch(() => null)) || {}).error || t(`Error ${r.status}`, `Fehler ${r.status}`));
  return URL.createObjectURL(await r.blob());
}
const previewImg = (src) => `<img src="${src}" alt="" style="width:100%;border:1px solid var(--line);border-radius:8px">`;
const tileKinds = () => ({ number: t('Number', 'Zahl'), list: t('List', 'Liste'), status: t('Status', 'Status'), text: t('Text', 'Text') });
const stateNames = () => ({ ok: 'OK', warning: t('Warning', 'Warnung'), problem: t('Problem', 'Problem'), busy: t('Running', 'Läuft') });
// a list line is a text, or a record from a sender with cells (#51)
const lineText = (l) => (typeof l === 'string' ? l : l.text || '');
const structured = (x) => (x.lines || []).some((l) => typeof l !== 'string');
function tileSummary(x) {
  if (x.kind === 'number') return `${x.value}${x.unit ? ' ' + x.unit : ''}`;
  if (x.summary) return x.summary;
  if (x.kind === 'list') return x.lines.length ? x.lines.map(lineText).join(' · ') : '–';
  if (x.kind === 'status') return `${stateNames()[x.state]}${x.text ? ' · ' + x.text : ''}`;
  return x.text || '–';
}

routes.kacheln = async (_arg, params) => {
  const trash = params && params.get('papierkorb') === '1';
  const { tiles } = await op('tiles_list', { trash });
  const row = (x) => `<a href="#" class="hubrow" data-tile="${esc(x.key)}"><span class="dot" style="background:${x.stale ? 'var(--red)' : x.built_in ? '#C9C4B8' : 'var(--green)'}"></span>
    <span class="grow"><b>${esc(x.label)}</b> <span class="small muted">${esc(tileSummary(x))}</span><br>
    <span class="small muted">${esc(x.key)} · ${tileKinds()[x.kind]}${x.built_in ? t(' · from the server', ' · vom Server') : x.owner ? ` · ${esc(x.owner)}` : ''}${x.built_in ? '' : ` · ${ago(x.updated)}`}${x.stale ? t(' · old', ' · veraltet') : ''}</span></span>
    <span class="muted" aria-hidden="true">›</span></a>`;
  view.innerHTML = `<div class="spread"><a class="btn" href="${trash ? '#/kacheln' : '#/infos'}">${trash ? t('‹ Tiles', '‹ Kacheln') : t('‹ Info', '‹ Infos')}</a>${trash ? '' : `<button class="primary" id="newtile">${t('New tile', 'Neue Kachel')}</button>`}</div>
    <h1>${trash ? t('Deleted tiles', 'Gelöschte Kacheln') : t('Tiles', 'Kacheln')}</h1>
    <p class="small muted">${trash ? t('Kept for 30 days. Tap one to restore it.', 'Bleiben 30 Tage erhalten. Antippen stellt eine wieder her.') : t('Small pieces of information for the pages of a small panel: a number with its course, a list, a status, a text. Fill them here, or let a script or an assistant fill them with an access token (Settings › Access).', 'Kleine Informationen für die Seiten eines kleinen Panels: eine Zahl mit Verlauf, eine Liste, ein Status, ein Text. Hier von Hand füllen, oder ein Skript oder einen Assistenten mit einem Zugangs-Token füllen lassen (Einstellungen › Zugang).')}</p>
    ${tiles.length ? `<section class="card hub">${tiles.map(row).join('')}</section>` : `<div class="hint">${trash ? t('Nothing here.', 'Nichts da.') : t('No tiles yet.', 'Noch keine Kacheln.')}</div>`}
    ${trash ? '' : `<p><a class="small" href="#/kacheln?papierkorb=1">${t('Deleted tiles', 'Gelöschte Kacheln')}</a></p>`}`;
  if ($('#newtile')) $('#newtile').onclick = () => tileSheet(null);
  $$('[data-tile]').forEach((a) => a.onclick = async (e) => {
    e.preventDefault();
    const x = tiles.find((y) => y.key === a.dataset.tile);
    if (trash) {
      if (!confirm(t(`Restore “${x.label}”?`, `„${x.label}“ wiederherstellen?`))) return;
      try { await op('tiles_restore', { key: x.key }); toast(t('Restored', 'Wiederhergestellt')); route(); } catch (err) { fail(err); }
    } else tileSheet(x);
  });
};

/** Editor for one tile (null = a new one). */
function tileSheet(x) {
  const isNew = !x, ro = x && x.built_in;
  const d = x ? { ...x } : { kind: 'number', key: '', label: '', unit: '', good: 'none', lines: [], state: 'ok', text: '' };
  const fields = () => {
    if (d.kind === 'number') return `<label class="field">${t('Value', 'Wert')}<input id="tv" type="number" step="any" value="${esc(d.value ?? '')}"></label>
      <div class="row"><label class="field grow">${t('Unit (optional)', 'Einheit (optional)')}<input type="text" id="tu" maxlength="8" value="${esc(d.unit || '')}"></label>
      <label class="field grow">${t('Good news is', 'Gut ist')}<select id="tg">${[['none', t('neither', 'egal')], ['up', t('more', 'mehr')], ['down', t('less', 'weniger')]].map(([k, l]) => `<option value="${k}" ${d.good === k ? 'selected' : ''}>${l}</option>`).join('')}</select></label></div>`;
    if (d.kind === 'list' && structured(d)) return `<p class="small muted">${t('These lines come from a sender, with marks and values; they are changed there. The preview shows them.', 'Diese Zeilen kommen von einem Sender, mit Markierungen und Werten; geändert werden sie dort. Die Vorschau zeigt sie.')}</p>`;
    if (d.kind === 'list') return `<label class="field">${t('Lines (up to 16, one per line; as many as fit are shown)', 'Zeilen (bis zu 16, eine je Zeile; gezeigt wird, was passt)')}<textarea id="tl" rows="6">${esc((d.lines || []).join('\n'))}</textarea></label>`;
    if (d.kind === 'status') return `<label class="field">${t('State', 'Zustand')}<select id="ts">${Object.entries(stateNames()).map(([k, l]) => `<option value="${k}" ${d.state === k ? 'selected' : ''}>${l}</option>`).join('')}</select></label>
      <label class="field">${t('Explanation (optional)', 'Erklärung (optional)')}<input type="text" id="tt" maxlength="160" value="${esc(d.text || '')}"></label>`;
    return `<label class="field">${t('Text', 'Text')}<textarea id="tt" rows="3" maxlength="160">${esc(d.text || '')}</textarea></label>`;
  };
  const read = (card) => {
    const v = (id) => { const el = $(id, card); return el ? el.value : undefined; };
    const a = { key: isNew ? (v('#tk') || '').trim().toLowerCase() : x.key, kind: d.kind, label: v('#tb') };
    if (d.kind === 'number') { a.value = parseFloat(v('#tv')); a.unit = v('#tu'); a.good = v('#tg'); }
    if (d.kind === 'list') a.lines = structured(d) ? d.lines : v('#tl').split('\n').map((l) => l.trim()).filter(Boolean);
    if (d.kind === 'status') { a.state = v('#ts'); a.text = v('#tt'); }
    if (d.kind === 'text') a.text = v('#tt');
    a.valid_minutes = parseInt(v('#tm'), 10) || 0;
    if (d.kind === 'number' && Number.isNaN(a.value)) throw new Error(t('Please enter a value.', 'Bitte einen Wert eingeben.'));
    return a;
  };
  const draw = (card) => {
    card.innerHTML = `<h2>${isNew ? t('New tile', 'Neue Kachel') : esc(x.label)}</h2>
      ${ro ? `<p class="small muted">${t('This tile comes from the server’s own sources (Info tab) and fills itself.', 'Diese Kachel kommt aus den eigenen Quellen des Servers (Reiter Infos) und füllt sich selbst.')}</p>` : `
      ${isNew ? `<label class="field">${t('Name for scripts (a-z, 0-9, . _ -), e.g. work.open_prs', 'Name für Skripte (a-z, 0-9, . _ -), z. B. work.open_prs')}<input type="text" id="tk" maxlength="64" autocapitalize="off" autocomplete="off" value="${esc(d.key)}"></label>
      <label class="field">${t('Kind', 'Art')}<select id="tkind">${Object.entries(tileKinds()).map(([k, l]) => `<option value="${k}" ${d.kind === k ? 'selected' : ''}>${l}</option>`).join('')}</select></label>` : `<p class="small muted">${esc(x.key)} · ${tileKinds()[x.kind]}</p>`}
      <label class="field">${t('Label', 'Beschriftung')}<input type="text" id="tb" maxlength="60" value="${esc(d.label || '')}"></label>
      ${fields()}
      <label class="field">${t('Show as old after this many minutes without an update (0 = never)', 'Als veraltet zeigen nach so vielen Minuten ohne Aktualisierung (0 = nie)')}<input id="tm" type="number" min="0" value="${d.valid_minutes || 0}"></label>`}
      <div id="tprev"></div>
      <div class="row wrap"><button id="tshow">${t('Preview', 'Vorschau')}</button>${ro ? '' : `<button class="primary" id="tsave">${t('Save', 'Speichern')}</button>`}${!isNew && !ro ? `<button class="danger" id="tdel">${t('Delete', 'Löschen')}</button>` : ''}<button id="tclose">${t('Close', 'Schließen')}</button></div>`;
    if ($('#tkind', card)) $('#tkind', card).onchange = (e) => { d.key = $('#tk', card).value; d.label = $('#tb', card).value; d.kind = e.target.value; draw(card); };
    $('#tclose', card).onclick = closeSheet;
    $('#tshow', card).onclick = async () => {
      try {
        const args = ro ? { key: x.key } : read(card);
        if (!ro) { delete args.valid_minutes; if (!args.key) delete args.key; }
        $('#tprev', card).innerHTML = previewImg(await opImage('tiles_preview', args));
      } catch (e) { fail(e); }
    };
    if ($('#tsave', card)) $('#tsave', card).onclick = async () => {
      try { await op('tiles_set', read(card)); closeSheet(); toast(t('Saved', 'Gespeichert')); route(); } catch (e) { fail(e); }
    };
    if ($('#tdel', card)) $('#tdel', card).onclick = async () => {
      if (!confirm(t('Delete this tile? Pages that show it get an empty place. It can be restored for 30 days.', 'Diese Kachel löschen? Seiten, die sie zeigen, bekommen eine leere Stelle. 30 Tage lang lässt sie sich wiederherstellen.'))) return;
      try { await op('tiles_delete', { key: x.key }); closeSheet(); toast(t('Deleted', 'Gelöscht')); route(); } catch (e) { fail(e); }
    };
  };
  sheet('', draw);
}

// Pages and schedule of one small panel
routes.panel = async (id) => {
  const [p, { tiles }, { tokens }] = await Promise.all([op('panels_get', { id }), op('tiles_list'), op('tokens_list').catch(() => ({ tokens: null }))]);
  if (!p.pages_of_its_own) { view.innerHTML = `<div class="spread"><a class="btn" href="#/rahmen">${t('‹ Frame', '‹ Rahmen')}</a></div><div class="hint">${t('The large frame is set up under Schedule, Info and Settings.', 'Der große Rahmen wird unter Programm, Infos und Einstellungen eingerichtet.')}</div>`; return; }
  const cfg = { mode: p.mode, mirror: { kind: 'photo', title: '', tiles: [], ...p.mirror }, pages: Object.entries(p.pages).map(([name, pg]) => ({ name, ...pg })), schedule: p.schedule.map((e) => ({ ...e })), powered: !!p.powered, redraw: p.redraw_minutes };
  // on mains power (#52): only panels with our firmware say how often they may redraw
  const canPower = p.powered !== undefined, rlim = p.limits.redraw_minutes || { min: 5, default: 5 };
  const floor = () => cfg.powered ? cfg.redraw : rlim.default;
  const days = [['mon', t('Mon', 'Mo')], ['tue', t('Tue', 'Di')], ['wed', t('Wed', 'Mi')], ['thu', t('Thu', 'Do')], ['fri', t('Fri', 'Fr')], ['sat', t('Sat', 'Sa')], ['sun', t('Sun', 'So')]];
  const label = (key) => { const x = tiles.find((y) => y.key === key); return x ? x.label : key; };
  const max = (pg) => pg.kind === 'board' ? (pg.lead ? p.limits.tiles_with_a_lead : p.limits.tiles_on_a_board) : p.limits.tiles_under_a_photo;
  // what a page sends: a lead only on a board
  const pageOut = (pg) => ({ kind: pg.kind, title: pg.kind === 'board' ? pg.title || '' : '', tiles: pg.tiles || [], ...(pg.kind === 'board' && pg.lead ? { lead: true } : {}), ...(pg.owner ? { owner: pg.owner } : {}) });
  // a page a token made (#62): it changes only those; the household can change or remove them too
  const gone = (o) => tokens && !tokens.some((k) => k.name === o);
  const ownerNote = (pg) => pg.owner ? `<div class="small muted">${gone(pg.owner) ? t(`Made by “${esc(pg.owner)}”, which no longer has access.`, `Angelegt von „${esc(pg.owner)}“, das keinen Zugang mehr hat.`) : t(`Made by “${esc(pg.owner)}”. It changes this page and its times; you can too.`, `Angelegt von „${esc(pg.owner)}“. Es ändert diese Seite und ihre Zeiten; ihr könnt das auch.`)}</div>` : '';
  let dirty = false;
  // i === 'mirror': the one page a panel shows that follows the frame's times
  const pageCard = (pg, i) => `<section class="card stack" data-page="${i}">${i === 'mirror' ? '' : ownerNote(pg)}
      <div class="row">${i === 'mirror' ? '' : `<label class="field grow">${t('Name of the page', 'Name der Seite')}<input type="text" data-f="name" maxlength="64" autocapitalize="off" value="${esc(pg.name)}"></label>`}
      <label class="field grow">${t('Shows', 'Zeigt')}<select data-f="kind"><option value="board" ${pg.kind === 'board' ? 'selected' : ''}>${t('Tiles', 'Kacheln')}</option><option value="photo" ${pg.kind === 'photo' ? 'selected' : ''}>${i === 'mirror' ? t('The frame’s photo', 'Das Foto des Rahmens') : t('A photo', 'Ein Foto')}</option></select></label></div>
      ${pg.kind === 'board' ? `<label class="field">${t('Heading (optional)', 'Überschrift (optional)')}<input type="text" data-f="title" maxlength="40" value="${esc(pg.title || '')}"></label>
      <label class="switch"><span>${t('The first tile leads', 'Die erste Kachel führt')}<br><span class="small muted">${t('It gets a column of the full height, for a long list; up to four others beside it.', 'Sie bekommt eine Spalte über die volle Höhe, für eine lange Liste; bis zu vier andere daneben.')}</span></span><input type="checkbox" data-lead ${pg.lead ? 'checked' : ''}></label>` : ''}
      <div class="small muted">${pg.kind === 'board' ? t(`Tiles in reading order (up to ${max(pg)})`, `Kacheln in Lesereihenfolge (bis zu ${max(pg)})`) : t(`Tiles in a strip under the photo (up to ${max(pg)}, optional)`, `Kacheln in einem Streifen unter dem Foto (bis zu ${max(pg)}, freiwillig)`)}</div>
      <div class="row wrap">${(pg.tiles || []).map((k, n) => `<button class="chip on" data-untile="${n}" title="${esc(k)}">${esc(label(k))} ×</button>`).join('')}
        ${(pg.tiles || []).length < max(pg) ? `<select data-addtile><option value="">${t('Add a tile …', 'Kachel hinzufügen …')}</option>${tiles.filter((x) => !(pg.tiles || []).includes(x.key)).map((x) => `<option value="${esc(x.key)}">${esc(x.label)} (${esc(x.key)})</option>`).join('')}</select>` : ''}</div>
      <div data-prev></div>
      <div class="row"><button data-preview>${t('Preview', 'Vorschau')}</button>${i === 'mirror' ? '' : `<button class="danger" data-delpage>${t('Remove page', 'Seite entfernen')}</button>`}</div></section>`;
  const entryCard = (e, i) => `<section class="card stack" data-entry="${i}">${e.owner ? `<div class="small muted">${t(`Set by “${esc(e.owner)}”.`, `Eingetragen von „${esc(e.owner)}“.`)}</div>` : ''}
      <div class="row"><label class="field grow">${t('Page', 'Seite')}<select data-f="page">${cfg.pages.map((pg) => `<option ${pg.name === e.page ? 'selected' : ''}>${esc(pg.name)}</option>`).join('')}</select></label>
      <label class="field">${e.every_minutes ? t('From', 'Von') : t('At', 'Um')}<input type="time" data-f="from" value="${esc(e.from)}"></label></div>
      <div class="chips">${days.map(([k, l]) => `<button class="chip ${!(e.days || []).length || e.days.includes(k) ? 'on' : ''}" data-day="${k}">${l}</button>`).join('')}</div>
      <label class="switch"><span>${t('Check again during the day', 'Tagsüber wieder nachsehen')}<br><span class="small muted">${t('The panel only redraws when the page has changed.', 'Das Panel zeichnet nur neu, wenn sich die Seite geändert hat.')}</span></span><input type="checkbox" data-repeat ${e.every_minutes ? 'checked' : ''}></label>
      ${e.every_minutes ? `<div class="row"><label class="field grow">${t('Every … minutes', 'Alle … Minuten')}<input type="number" min="${floor()}" step="1" data-f="every_minutes" value="${e.every_minutes}"></label><label class="field">${t('Until', 'Bis')}<input type="time" data-f="until" value="${esc(e.until || '18:00')}"></label></div>` : ''}
      <div class="row"><button class="danger" data-delentry>${t('Remove', 'Entfernen')}</button></div></section>`;
  const draw = () => {
    view.innerHTML = `<div class="spread"><a class="btn" href="#/rahmen">${t('‹ Frame', '‹ Rahmen')}</a><button class="primary" id="psave" ${dirty ? '' : 'disabled'}>${t('Save', 'Speichern')}</button></div>
      <h1>${esc(p.name || p.id)}</h1>
      <p class="small muted">${esc(p.model)} · ${p.width} × ${p.height}${p.next_wake ? t(` · wakes ${when(p.next_wake)}`, ` · wacht auf ${when(p.next_wake)}`) : ''}. ${t('Changes show when it wakes next.', 'Änderungen zeigen sich beim nächsten Aufwachen.')}</p>
      <section class="card stack"><div class="seg"><button data-mode="mirror" class="${cfg.mode === 'mirror' ? 'on' : ''}">${t('Like the frame', 'Wie der Rahmen')}</button><button data-mode="own" class="${cfg.mode === 'own' ? 'on' : ''}">${t('Its own pages', 'Eigene Seiten')}</button></div>
        <div class="small muted">${cfg.mode === 'mirror' ? t('It wakes at the frame’s times. Below you choose what it shows then: the frame’s photo, the photo with a strip of tiles, or only tiles.', 'Es wacht zu den Zeiten des Rahmens auf. Unten wählst du, was es dann zeigt: das Foto des Rahmens, das Foto mit einem Kachelstreifen oder nur Kacheln.') : t('Its own schedule: each time names a page.', 'Ein eigener Zeitplan: jede Zeit nennt eine Seite.')}</div>
        ${canPower ? `<label class="switch"><span>${t('On mains power', 'Am Dauerstrom')}<br><span class="small muted">${t('Looks every minute and shows changes within minutes; every redraw wears the screen a little, so two are kept a few minutes apart. If its battery runs down, it goes back to the normal times.', 'Schaut jede Minute nach und zeigt Änderungen nach wenigen Minuten; jedes Neuzeichnen nutzt den Bildschirm etwas ab, daher liegen zwischen zweien einige Minuten. Leert sich sein Akku, gelten wieder die normalen Zeiten.')}</span></span><input type="checkbox" id="ppower" ${cfg.powered ? 'checked' : ''}></label>
          ${cfg.powered ? `<label class="field">${t(`New picture at most every … minutes (at least ${rlim.min})`, `Neues Bild höchstens alle … Minuten (mindestens ${rlim.min})`)}<input type="number" id="predraw" min="${rlim.min}" max="1440" step="1" value="${cfg.redraw}"></label>` : ''}
          ${p.on_battery ? `<div class="hint">${t('Its battery is running down: until it charges again it gets the normal times.', 'Sein Akku leert sich: Bis er wieder lädt, bekommt es die normalen Zeiten.')}</div>` : ''}` : ''}
        <div id="pnow"></div><button id="pshow">${t('What it shows now', 'Was es jetzt zeigt')}</button></section>
      ${cfg.mode === 'mirror' ? pageCard(cfg.mirror, 'mirror') : ''}
      ${cfg.mode === 'own' ? `<h2>${t('Pages', 'Seiten')}</h2>${cfg.pages.map(pageCard).join('')}<button id="addpage">${t('Add a page', 'Seite hinzufügen')}</button>
        <h2>${t('Schedule', 'Zeitplan')}</h2>${cfg.pages.length ? cfg.schedule.map(entryCard).join('') + `<button id="addentry">${t('Add a time', 'Zeit hinzufügen')}</button>` : `<div class="hint">${t('Add a page first.', 'Zuerst eine Seite hinzufügen.')}</div>`}` : ''}`;
    const touch = (redraw) => { dirty = true; if (redraw) draw(); else $('#psave').disabled = false; };
    $$('[data-mode]').forEach((b) => b.onclick = () => { cfg.mode = b.dataset.mode; touch(true); });
    // off mains power, repeats go back to what the panel allows on battery
    if ($('#ppower')) $('#ppower').onchange = (ev) => { cfg.powered = ev.target.checked; if (!cfg.powered) cfg.schedule.forEach((e) => { if (e.every_minutes) e.every_minutes = Math.max(e.every_minutes, rlim.default); }); touch(true); };
    if ($('#predraw')) $('#predraw').onchange = (ev) => { cfg.redraw = Math.max(rlim.min, parseInt(ev.target.value, 10) || rlim.default); touch(true); };
    $('#pshow').onclick = async () => { try { $('#pnow').innerHTML = previewImg(await opImage('panels_preview', { id })) + (dirty ? `<div class="small muted">${t('As saved; your changes are not in yet.', 'Wie gespeichert; deine Änderungen sind noch nicht drin.')}</div>` : ''); } catch (e) { fail(e); } };
    $$('[data-page]').forEach((el) => {
      const mirror = el.dataset.page === 'mirror', pg = mirror ? cfg.mirror : cfg.pages[+el.dataset.page];
      $$('[data-f]', el).forEach((inp) => inp.onchange = () => {
        const f = inp.dataset.f, old = pg.name;
        pg[f] = f === 'name' ? inp.value.trim().toLowerCase() : inp.value;
        // what it shows changed by you: the page is yours now (#62)
        if (f === 'kind') delete pg.owner;
        if (f === 'name') cfg.schedule.forEach((e) => { if (e.page === old) e.page = pg.name; });
        if (f === 'kind') pg.tiles = (pg.tiles || []).slice(0, max(pg));
        // only tiles, like the frame: start with what the frame's column tells
        if (f === 'kind' && mirror && pg.kind === 'board' && !pg.tiles.length) pg.tiles = ['rahmen.weather', 'rahmen.today', 'rahmen.tomorrow'].filter((k) => tiles.some((x) => x.key === k));
        touch(f !== 'title');
      });
      $$('[data-untile]', el).forEach((b) => b.onclick = () => { pg.tiles.splice(+b.dataset.untile, 1); delete pg.owner; touch(true); });
      const lead = $('[data-lead]', el);
      if (lead) lead.onchange = () => { pg.lead = lead.checked; pg.tiles = (pg.tiles || []).slice(0, max(pg)); touch(true); };
      const add = $('[data-addtile]', el);
      if (add) add.onchange = () => { if (add.value) { pg.tiles = [...(pg.tiles || []), add.value]; delete pg.owner; touch(true); } };
      $('[data-preview]', el).onclick = async () => { try { $('[data-prev]', el).innerHTML = previewImg(await opImage('panels_preview', { id, draft: pageOut(pg) })); } catch (e) { fail(e); } };
      if (!mirror) $('[data-delpage]', el).onclick = () => { cfg.schedule = cfg.schedule.filter((e) => e.page !== pg.name); cfg.pages.splice(+el.dataset.page, 1); touch(true); };
    });
    $$('[data-entry]').forEach((el) => {
      const e = cfg.schedule[+el.dataset.entry];
      // a time you changed is yours (#62): the token that set it can no longer take it away
      $$('[data-f]', el).forEach((inp) => inp.onchange = () => { const f = inp.dataset.f; e[f] = f === 'every_minutes' ? Math.max(floor(), parseInt(inp.value, 10) || 30) : inp.value; const had = !!e.owner; delete e.owner; touch(had); });
      $$('[data-day]', el).forEach((b) => b.onclick = () => {
        const all = days.map(([k]) => k), on = new Set((e.days || []).length ? e.days : all);
        if (on.has(b.dataset.day)) on.delete(b.dataset.day); else on.add(b.dataset.day);
        e.days = on.size === 7 || on.size === 0 ? [] : all.filter((k) => on.has(k));
        delete e.owner;
        touch(true);
      });
      $('[data-repeat]', el).onchange = (ev) => { if (ev.target.checked) { e.every_minutes = 30; e.until = e.until || '18:00'; } else { delete e.every_minutes; delete e.until; } delete e.owner; touch(true); };
      $('[data-delentry]', el).onclick = () => { cfg.schedule.splice(+el.dataset.entry, 1); touch(true); };
    });
    if ($('#addpage')) $('#addpage').onclick = () => { let n = 1; while (cfg.pages.some((pg) => pg.name === `page${n}`)) n++; cfg.pages.push({ name: `page${n}`, kind: 'board', title: '', tiles: [] }); touch(true); };
    if ($('#addentry')) $('#addentry').onclick = () => { cfg.schedule.push({ days: [], from: '08:00', page: cfg.pages[0].name }); touch(true); };
    $('#psave').onclick = async () => {
      try {
        if (cfg.mode === 'own' && !cfg.schedule.length) throw new Error(t('Its own pages need at least one time in the schedule.', 'Eigene Seiten brauchen mindestens eine Zeit im Zeitplan.'));
        const names = cfg.pages.map((pg) => pg.name);
        if (new Set(names).size !== names.length || names.some((n) => !/^[a-z0-9._-]{1,64}$/.test(n))) throw new Error(t('Page names: a-z, 0-9, . _ - and each only once.', 'Seitennamen: a-z, 0-9, . _ - und jeder nur einmal.'));
        const pages = Object.fromEntries(cfg.pages.map(({ name, ...pg }) => [name, pageOut(pg)]));
        // owners go back as they came (#62): the server takes a person's config as it is sent
        const schedule = cfg.schedule.map((e) => ({ ...(e.every_minutes ? { days: e.days || [], from: e.from, until: e.until, every_minutes: e.every_minutes, page: e.page } : { days: e.days || [], from: e.from, page: e.page }), ...(e.owner ? { owner: e.owner } : {}) }));
        const mirror = pageOut(cfg.mirror);
        await op('panels_configure', { id, mode: cfg.mode, mirror, pages, schedule, ...(canPower ? { powered: cfg.powered, redraw_minutes: cfg.powered && cfg.redraw !== rlim.default ? cfg.redraw : null } : {}) });
        toast(t('Saved', 'Gespeichert')); routes.panel(id);
      } catch (e) { fail(e); }
    };
  };
  draw();
};

/** Section of Settings › Access: tokens for scripts and assistants. */
async function tokenSection(el) {
  const [{ tokens }, access, { panels }] = await Promise.all([op('tokens_list'), api('/api/auth/access').catch(() => ({})), op('panels_list').catch(() => ({ panels: [] }))]);
  // grants (#54): a token may arrange the pages of one small panel, with its own tiles
  const small = panels.filter((x) => x.pages_of_its_own && x.approved);
  const panelName = (id) => { const x = panels.find((y) => y.id === id); return x ? esc(x.name || x.id) : t(`${esc(id)} (gone)`, `${esc(id)} (nicht mehr da)`); };
  const grants = (k) => k.scope === 'upload' || k.scope === 'all' ? '' : `<div class="row wrap" style="margin-top:4px">${(k.grants || []).map((g) => `<button class="chip on" data-ungrant="${g.id}" data-token="${k.id}" title="${t('Take away', 'Entziehen')}">${t('arranges', 'richtet ein')} ${panelName(g.target)} ×</button>`).join('')}
      ${small.some((x) => !(k.grants || []).some((g) => g.target === x.id)) ? `<select data-grant="${k.id}"><option value="">${t('May arrange a panel …', 'Darf ein Panel einrichten …')}</option>${small.filter((x) => !(k.grants || []).some((g) => g.target === x.id)).map((x) => `<option value="${esc(x.id)}">${esc(x.name || x.id)}</option>`).join('')}</select>` : ''}</div>`;
  const scopes = { values: t('update tiles', 'Kacheln aktualisieren'), tiles: t('create and manage tiles', 'Kacheln anlegen und verwalten'), all: t('everything without secrets', 'alles ohne Geheimnisse') };
  const labels = { ...scopes, upload: t('only add pictures', 'nur Bilder hinzufügen') };
  el.innerHTML = `<b>${t('Scripts and assistants', 'Skripte und Assistenten')}</b>
    <p class="small muted">${t('An access token lets a script or an AI assistant fill tiles. With “everything without secrets” it also sets up the pages of a panel, manages pictures and the programme and changes settings. It works from away too. No token gets at calendar links or school logins, or can change the password, passkeys or tokens. Assistants that speak MCP can also connect to <code>/mcp</code> and ask you here for permission; those show up in this list as well.', 'Mit einem Zugangs-Token füllt ein Skript oder ein KI-Assistent Kacheln. Mit „alles ohne Geheimnisse“ richtet es auch die Seiten eines Panels ein, verwaltet Bilder und Programm und ändert Einstellungen. Es gilt auch von unterwegs. Kein Token kommt an Kalender-Links oder Schul-Logins und keines kann Passwort, Passkeys oder Tokens ändern. Assistenten, die MCP sprechen, können sich auch mit <code>/mcp</code> verbinden und fragen dann hier um Erlaubnis; auch sie stehen in dieser Liste.')}</p>
    ${tokens.map((k) => `<div class="spread" style="padding:8px 0;border-top:1px solid var(--line)"><span><b>${esc(k.name)}</b>${k.client_id ? ` <span class="pill">${t('signed in itself', 'selbst angemeldet')}</span>` : ''}<br>
      <span class="small muted">${labels[k.scope] || esc(k.scope)}${k.prefix ? t(`, only ${esc(k.prefix)}…`, `, nur ${esc(k.prefix)}…`) : ''} · ${t('since', 'seit')} ${fmtDay(k.created_at)}${k.last_used ? t(` · last used ${ago(k.last_used)}`, ` · zuletzt ${ago(k.last_used)}`) : t(' · never used', ' · nie benutzt')}</span>${grants(k)}</span>
      <button class="btn" data-revoke="${k.id}">${t('Revoke', 'Widerrufen')}</button></div>`).join('') || `<p class="small muted">${t('None yet.', 'Noch keins.')}</p>`}
    <div class="row wrap"><label class="field grow">${t('Name, e.g. work laptop', 'Name, z. B. Arbeitslaptop')}<input type="text" id="tkname" maxlength="40"></label>
      <label class="field">${t('May', 'Darf')}<select id="tkscope">${Object.entries(scopes).map(([k, l]) => `<option value="${k}" ${k === 'tiles' ? 'selected' : ''}>${l}</option>`).join('')}</select></label></div>
    <label class="field">${t('Only tiles whose name starts with (optional), e.g. work.', 'Nur Kacheln, deren Name so beginnt (optional), z. B. work.')}<input type="text" id="tkprefix" maxlength="40" autocapitalize="off"></label>
    <div class="row wrap"><button class="primary" id="tkmake">${t('Create token', 'Token anlegen')}</button><button id="tkios">${t('Share from iPhone', 'Vom iPhone teilen')}</button></div><div id="tkbox"></div>`;
  $$('[data-grant]', el).forEach((sel) => sel.onchange = async () => {
    if (!sel.value) return;
    const who = (tokens.find((k) => k.id === +sel.dataset.grant) || {}).name || '', where = (small.find((x) => x.id === sel.value) || {}).name || sel.value;
    if (!confirm(t(`Let “${who}” arrange “${where}”? It may add pages of its own with times that show them, set how it hangs and its mains power. Your pages and times stay, and switching the mode stays with you while your own pages are scheduled. Its pages show only tiles it fills itself: no photos and none of your appointments. Its times hold until the next time in the schedule.`, `„${who}“ erlauben, „${where}“ einzurichten? Es darf eigene Seiten mit Zeiten dazu anlegen und festlegen, wie es hängt und ob es am Dauerstrom ist. Eure Seiten und Zeiten bleiben, und den Modus wechselt ihr selbst, solange eure eigenen Seiten im Zeitplan stehen. Seine Seiten zeigen nur Kacheln, die es selbst füllt: keine Fotos und keine eurer Termine. Seine Zeiten gelten bis zur nächsten Zeit im Zeitplan.`))) { sel.value = ''; return; }
    try { await op('tokens_grant', { id: +sel.dataset.grant, grant: 'panel.pages', target: sel.value }); toast(t('Allowed', 'Erlaubt')); tokenSection(el); } catch (e) { fail(e); }
  });
  $$('[data-ungrant]', el).forEach((b) => b.onclick = async () => {
    try { await op('tokens_ungrant', { id: +b.dataset.token, grant_id: +b.dataset.ungrant }); toast(t('Taken away', 'Entzogen')); tokenSection(el); } catch (e) { fail(e); }
  });
  $$('[data-revoke]', el).forEach((b) => b.onclick = async () => {
    if (!confirm(t('Revoke this token? Whatever uses it stops working at once.', 'Dieses Token widerrufen? Was es benutzt, funktioniert sofort nicht mehr.'))) return;
    try { await op('tokens_revoke', { id: +b.dataset.revoke }); toast(t('Revoked', 'Widerrufen')); tokenSection(el); } catch (e) { fail(e); }
  });
  $('#tkmake', el).onclick = async () => {
    try {
      const r = await op('tokens_create', { name: $('#tkname', el).value, scope: $('#tkscope', el).value, prefix: $('#tkprefix', el).value.trim().toLowerCase() });
      await tokenSection(el);
      const here = location.origin;
      $('#tkbox', el).innerHTML = `<div class="hint stack"><div><b>${t('The token, shown only now:', 'Das Token, nur jetzt zu sehen:')}</b></div>
        <div class="code" style="font-size:14px;word-break:break-all;user-select:all">${esc(r.secret)}</div>
        <button id="tkcopy">${t('Copy', 'Kopieren')}</button>
        <div class="small">${t('Fill a tile from a shell:', 'Eine Kachel aus einer Shell füllen:')}<br><code style="word-break:break-all">curl -X PUT ${esc(here)}/api/tiles/work.open -H "Authorization: Bearer …" -d '{"kind":"number","label":"Open PRs","value":12}'</code></div>
        <div class="small">${t('With the rahmen program:', 'Mit dem rahmen-Programm:')} <code>RAHMEN_URL=${esc(here)} RAHMEN_TOKEN=… rahmen api</code></div>
        <div class="small">${t('For an assistant (MCP):', 'Für einen Assistenten (MCP):')} <code>${esc(here)}/mcp</code></div></div>`;
      $('#tkcopy', el).onclick = async () => { try { await navigator.clipboard.writeText(r.secret); toast(t('Copied', 'Kopiert')); } catch { toast(t('Please copy it by hand.', 'Bitte von Hand kopieren.')); } };
    } catch (e) { fail(e); }
  };
  // an upload-only key for the iPhone Shortcut (docs/iphone-shortcut.md): it adds pictures
  // and reaches nothing else, so it may live on a phone
  $('#tkios', el).onclick = async () => {
    try {
      // "iPhone", or "iPhone 2" when there is one already
      const base0 = $('#tkname', el).value.trim() || t('iPhone', 'iPhone');
      const taken = new Set(tokens.map((k) => k.name));
      let name = base0;
      for (let n = 2; taken.has(name); n++) name = `${base0} ${n}`;
      const r = await op('tokens_create', { name, scope: 'upload' });
      await tokenSection(el);
      // from away the Shortcut needs the Funnel address; at home the address of this page does
      const base = access.remote_host ? `https://${access.remote_host}` : location.origin;
      const url = `${base}/api/photos`;
      const doc = 'https://github.com/ultraschuppi/rahmen/blob/main/docs/iphone-shortcut.md';
      $('#tkbox', el).innerHTML = `<div class="hint stack"><div><b>${t(`Key for “${esc(r.token.name)}”, shown only now:`, `Schlüssel für „${esc(r.token.name)}“, nur jetzt zu sehen:`)}</b></div>
        <div class="code" style="font-size:14px;word-break:break-all;user-select:all">${esc(r.secret)}</div>
        <button id="tkcopy">${t('Copy', 'Kopieren')}</button>
        <div class="small">${t('It can only add pictures (one per request, 100 a day): it sees no pictures, settings or tiles. Do not share or export the Shortcut, it holds the key. Revoke it here if the phone is lost or the key leaks.', 'Er kann nur Bilder hinzufügen (eines je Anfrage, 100 am Tag): Er sieht keine Bilder, Einstellungen oder Kacheln. Den Kurzbefehl nicht teilen oder exportieren, er enthält den Schlüssel. Geht das Handy verloren oder der Schlüssel in falsche Hände, hier widerrufen.')}</div>
        <div class="small"><b>${t('In the Shortcuts app on the iPhone:', 'In der Kurzbefehle-App auf dem iPhone:')}</b><ol style="margin:4px 0 0 18px;padding:0">
          <li>${t('New shortcut › ⓘ › “Show in Share Sheet”, accepting images.', 'Neuer Kurzbefehl › ⓘ › „Im Share-Sheet anzeigen“, Eingabe: Bilder.')}</li>
          <li>${t('“Repeat with Each” item in the Shortcut Input; inside it “Convert Image” to JPEG (rahmen does not read HEIC).', '„Wiederholen mit jedem“ Element der Kurzbefehleingabe; darin „Bild konvertieren“ in JPEG (HEIC liest rahmen nicht).')}</li>
          <li>${t('Then “Get Contents of URL”:', 'Danach „Inhalte von URL abrufen“:')} <code style="word-break:break-all">${esc(url)}</code>${t(', method POST, request body “Form”, a field of type File, key <code>file</code> = Converted Image.', ', Methode POST, Anfragetext „Formular“, ein Feld vom Typ Datei, Schlüssel <code>file</code> = Konvertiertes Bild.')}</li>
          <li>${t('Header <code>Authorization</code> with the value <code>Bearer</code>, a space and the key.', 'Header <code>Authorization</code> mit dem Wert <code>Bearer</code>, einem Leerzeichen und dem Schlüssel.')}</li>
          <li>${t('Optional: “Show Notification” with the result, so you see “added”.', 'Optional: „Mitteilung anzeigen“ mit dem Ergebnis, dann steht dort „added“.')}</li></ol></div>
        ${access.remote_host ? '' : `<div class="small">${t('This address works on the home Wi-Fi only. With Tailscale Funnel it works from away too.', 'Diese Adresse geht nur im WLAN zu Hause. Mit Tailscale Funnel geht es auch von unterwegs.')}</div>`}
        <div class="small"><a href="${doc}" target="_blank" rel="noopener">${t('Step by step', 'Schritt für Schritt')}</a></div></div>`;
      $('#tkcopy', el).onclick = async () => { try { await navigator.clipboard.writeText(r.secret); toast(t('Copied', 'Kopiert')); } catch { toast(t('Please copy it by hand.', 'Bitte von Hand kopieren.')); } };
    } catch (e) { fail(e); }
  };
}

// last: every route above must exist before the first one runs (a direct link to #/infos)
if ('serviceWorker' in navigator && window.isSecureContext) navigator.serviceWorker.register('/sw.js').catch(() => {});
route();
