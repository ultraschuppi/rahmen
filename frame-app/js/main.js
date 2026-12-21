/*
 * Boot and wake loop. Chooses the platform (Tizen on the device, the browser
 * simulator elsewhere), loads config, then runs: wake -> cycle -> sleep.
 *
 * Config sources, later wins:
 *   Cycle.DEFAULTS < config.json (packaged with the app) < saved settings < ?query (simulator only)
 */
(function () {
  'use strict';
  var qs = new URLSearchParams(location.search);
  var running = false, pending = null, platform, cycle, ui;

  function loadPackagedConfig() {
    return fetch('config.json', { cache: 'no-store' }).then(function (r) { return r.ok ? r.json() : {}; }).catch(function () { return {}; });
  }

  function pickPlatform() {
    var P = window.TesseraePlatforms || {};
    var forced = qs.get('platform');
    if (forced && P[forced]) return forced;
    if (P.tizen && window.tizen) return 'tizen';
    return 'sim';
  }

  function wake(trigger) {
    if (running) { pending = trigger; return; }
    running = true;
    cycle.runWake(trigger).then(function (plan) {
      running = false;
      if (pending) { var t = pending; pending = null; return wake(t); }
      if (plan.reason === 'unconfigured') { openSettings(); return; }
      forwardNotes();
      return platform.sleep(plan, wake);
    }, function (err) {
      // runWake never rejects by design; this is a last-ditch guard.
      running = false;
      ui.status('unexpected: ' + (err && err.message));
      return platform.sleep({ sleepS: 300, reason: 'unexpected error', stayAwake: false }, wake);
    });
  }

  // Send platform findings (privileged calls that failed) to Tesserae's Events page once each.
  var sentNotes = 0;
  function forwardNotes() {
    var notes = platform.notes || [];
    var st = cycle.state();
    if (!st.token || sentNotes >= notes.length) return;
    var batch = notes.slice(sentNotes);
    sentNotes = notes.length;
    var session = { base: st.serverUrl, deviceId: st.deviceId, token: st.token };
    cycle.client.log(session, 'warn', '[' + platform.name + '] ' + batch.join(' | ')).catch(function () {});
  }

  // ---- settings overlay ------------------------------------------------
  function openSettings() {
    var st = cycle.state();
    document.getElementById('server-url').value = st.serverUrl || '';
    document.getElementById('settings-info').textContent = st.token ? ('Paired as ' + st.deviceId) : 'Not paired';
    document.getElementById('settings').classList.add('open');
    document.getElementById('server-url').focus();
  }
  function closeSettings() { document.getElementById('settings').classList.remove('open'); }

  function bindSettings() {
    document.getElementById('save').onclick = function () {
      var url = document.getElementById('server-url').value.trim().replace(/\/+$/, '');
      if (!/^https?:\/\/[^/]+/.test(url)) { document.getElementById('settings-info').textContent = 'Enter a URL like http://192.168.1.4:8765'; return; }
      var st = cycle.state();
      if (st.serverUrl !== url) cycle.save({ serverUrl: url, token: '', etag: '', screen: '', pairingSince: null });
      closeSettings();
      wake({ reason: 'settings' });
    };
    document.getElementById('pair-code').onclick = function () {
      var code = document.getElementById('code').value;
      cycle.pairWithCode(code).then(function (plan) { closeSettings(); platform.sleep(plan, wake); },
        function (e) { document.getElementById('settings-info').textContent = e.message; });
    };
    document.getElementById('forget').onclick = function () { cycle.unpair('forgotten from settings'); closeSettings(); wake({ reason: 'forget' }); };
    document.getElementById('cancel').onclick = closeSettings;
    // Top-right corner tap or a remote/keyboard key opens settings; R = refresh.
    document.addEventListener('click', function (e) {
      if (e.clientX > window.innerWidth * 0.85 && e.clientY < window.innerHeight * 0.1) openSettings();
    });
    document.addEventListener('keydown', function (e) {
      if (document.getElementById('settings').classList.contains('open')) return;
      if (e.key === 'r' || e.key === 'R') wake({ reason: 'button', button: 'refresh' });
      else if (e.key === 's' || e.key === 'Enter') openSettings();
    });
  }

  loadPackagedConfig().then(function (pkg) {
    var cfg = Object.assign({}, pkg);
    ['panelW', 'panelH', 'rotation'].forEach(function (k) { if (qs.has(k)) cfg[k] = Number(qs.get(k)); });
    ui = new window.TesseraeUI(document, { debug: qs.has('debug') || !!cfg.debug, rotation: cfg.rotation === undefined ? window.TesseraeCycle.DEFAULTS.rotation : cfg.rotation });
    var name = pickPlatform();
    platform = window.TesseraePlatforms[name](ui, cfg);
    var store = new window.TesseraeStore(platform.storage || window.localStorage);
    var client = new window.TesseraeClient.Client({ userAgent: 'tesserae-em32dx/' + (cfg.fwVersion || '0.1.0') + ' (' + platform.name + ')' });
    cycle = new window.TesseraeCycle({
      client: client, store: store, platform: platform, config: cfg,
      log: function (lvl, msg) { ui.status(lvl + ': ' + msg); }
    });
    // Seed the server URL from config.json or ?server= on first run.
    var seed = qs.get('server') || cfg.serverUrl;
    if (seed && !cycle.state().serverUrl) cycle.save({ serverUrl: seed.replace(/\/+$/, '') });
    if (qs.has('reset')) { store.clear(); if (seed) cycle.save({ serverUrl: seed }); }
    // Every start is a fresh, blank page (and after a cold boot the launcher has
    // drawn over the glass), so never trust a persisted "frame is showing".
    cycle.save({ screen: '' });
    bindSettings();
    ui.status('platform ' + platform.name);
    var start = platform.start ? platform.start(wake) : Promise.resolve({ reason: 'launch' });
    return start.then(function (trigger) { wake(trigger || { reason: 'launch' }); });
  });
})();
