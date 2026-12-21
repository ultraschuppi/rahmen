/*
 * One wake of the Tesserae client: decide what to do, do it, and return the
 * sleep plan. Device-specific work goes through an injected `platform`:
 *
 *   platform.identity()            -> Promise<{mac, model, firmware}>
 *   platform.telemetry()           -> Promise<{battery_pct?, battery_mv?, charging?, rssi?, ip?}>
 *   platform.showFrame(bytes, env) -> Promise   paint a downloaded frame (PNG etc.)
 *   platform.showPage(page)        -> Promise   draw a status page {kind, title, lines[]}
 *   platform.onExternalPower()     -> Promise<boolean>
 *
 * Sleeping is NOT done here: runWake resolves a plan {sleepS, reason, stayAwake}
 * and main.js hands it to platform.sleep(). That keeps this file pure enough
 * to unit-test in Node with fakes.
 *
 * Persistent state (store.get()/store.set(obj)) survives deep sleep and app
 * restarts: server URL, token, device id, ETag, backoff stage, what is on the glass.
 */
(function (root, factory) {
  if (typeof module === 'object' && module.exports) module.exports = factory(require('./tesserae-client.js'));
  else root.TesseraeCycle = factory(root.TesseraeClient);
})(typeof self !== 'undefined' ? self : this, function (TC) {
  'use strict';

  var DEFAULTS = {
    kind: 'samsung_em32dx',
    fallbackKind: 'circuitpython_generic',
    deviceId: 'em32dx',
    name: 'Samsung EM32DX',
    fwVersion: '0.1.0',
    panelW: 2560,            // native framebuffer: the Tizen page is 2560x1440 landscape
    panelH: 1440,
    rotation: 270,            // portrait mount, panel turned 90° anticlockwise from its desk position (confirmed on the panel 2026-12-11); Tesserae turns the frame server-side
    gamut: 'spectra_6',
    sleepMinS: 60,
    sleepMaxS: 7 * 24 * 3600,
    sleepDefaultS: 900,
    backoffS: [60, 120, 300, 900, 1800],
    pairPollS: 30,
    pairAwakeBudgetS: 600,    // on battery, stay awake polling /discover this long, then sleep between tries
    pairSleepS: 300,
    wakeLeadS: 20,            // wake this much early to cover boot + Wi-Fi association
    maxFrameBytes: 32 * 1024 * 1024
  };

  function clamp(n, lo, hi) { return Math.max(lo, Math.min(hi, n)); }

  function merge(a, b) {
    var o = {}, k;
    for (k in a) if (Object.prototype.hasOwnProperty.call(a, k)) o[k] = a[k];
    for (k in b) if (Object.prototype.hasOwnProperty.call(b, k) && b[k] !== undefined) o[k] = b[k];
    return o;
  }

  function slugify(s) {
    s = String(s || '').toLowerCase().replace(/[^a-z0-9_-]+/g, '_').replace(/^[^a-z]+/, '');
    return s.slice(0, 32);
  }

  /** Default device id: em32dx_<last 6 hex of MAC>, so two panels never collide. */
  function defaultDeviceId(base, mac) {
    var tail = String(mac || '').replace(/[^0-9a-f]/gi, '').slice(-6).toLowerCase();
    var id = slugify(base + (tail ? '_' + tail : ''));
    return TC.DEVICE_ID_RE.test(id) ? id : 'em32dx';
  }

  function Cycle(opts) {
    this.client = opts.client;
    this.store = opts.store;
    this.platform = opts.platform;
    this.cfg = merge(DEFAULTS, opts.config || {});
    this.now = opts.now || function () { return Date.now(); };
    this.log = opts.log || function () {};
  }

  Cycle.DEFAULTS = DEFAULTS;
  Cycle.defaultDeviceId = defaultDeviceId;

  Cycle.prototype.state = function () { return this.store.get() || {}; };
  Cycle.prototype.save = function (patch) { this.store.set(merge(this.state(), patch)); };

  Cycle.prototype.identity = function (dev, kind) {
    var st = this.state();
    return {
      device_id: st.deviceId || defaultDeviceId(this.cfg.deviceId, dev.mac),
      kind: kind,
      panel_w: this.cfg.panelW,
      panel_h: this.cfg.panelH,
      rotation: this.cfg.rotation,
      gamut: this.cfg.gamut,
      name: this.cfg.name,
      fw_version: this.cfg.fwVersion,
      mac: dev.mac,
      format: 'png'
    };
  };

  Cycle.prototype.session = function () {
    var st = this.state();
    return { base: st.serverUrl, deviceId: st.deviceId, token: st.token };
  };

  /**
   * Run one wake. Never rejects: every failure becomes a sleep plan.
   * @param {object} [trigger] {reason, button, dropETag}
   * @returns {Promise<{sleepS:number, reason:string, stayAwake:boolean}>}
   */
  Cycle.prototype.runWake = function (trigger) {
    var self = this;
    trigger = trigger || { reason: 'timer' };
    var st = self.state();
    if (!st.serverUrl) {
      return self.platform.showPage({ kind: 'setup', title: 'Set the Tesserae server address', lines: ['Open the app settings and enter the server URL, e.g. http://192.168.1.4:8765'] })
        .then(function () { return { sleepS: 0, reason: 'unconfigured', stayAwake: true }; });
    }
    var job = st.token ? self.refresh(trigger) : self.pair();
    return job.catch(function (err) { return self.failWake(err); });
  };

  // ---- pairing ---------------------------------------------------------

  Cycle.prototype.pair = function () {
    var self = this, cfg = self.cfg, st = self.state(), dev, kind, fallback = false;
    return self.platform.identity().then(function (d) {
      dev = d;
      return self.client.probeKind(st.serverUrl, self.identity(dev, cfg.kind));
    }).then(function (probe) {
      fallback = probe === 'missing';
      kind = fallback ? cfg.fallbackKind : cfg.kind;
      if (fallback) self.log('info', 'server has no "' + cfg.kind + '" kind installed; announcing as ' + kind);
      return self.client.discover(st.serverUrl, self.identity(dev, kind));
    }).then(function (res) {
      if (res.registered) return self.completePairing(res, kind, fallback);
      var since = self.state().pairingSince;
      var startedAt = (typeof since === 'number') ? since : self.now();
      self.save({ pairingSince: startedAt });
      var id = self.identity(dev, kind);
      var page = {
        kind: 'pairing',
        title: 'Register me in Tesserae',
        lines: [
          'Settings → Devices → Discovered → Register',
          'Device id: ' + id.device_id,
          'MAC: ' + dev.mac,
          'Server: ' + st.serverUrl
        ]
      };
      var drawn = self.state().screen === 'pairing' ? Promise.resolve() : self.platform.showPage(page);
      return drawn.then(function () {
        self.save({ screen: 'pairing' });
        return self.platform.onExternalPower();
      }).then(function (mains) {
        var awakeFor = (self.now() - startedAt) / 1000;
        if (mains || awakeFor < cfg.pairAwakeBudgetS) {
          return { sleepS: res.retry_after_s || cfg.pairPollS, reason: 'pairing', stayAwake: true };
        }
        return { sleepS: cfg.pairSleepS, reason: 'pairing (sleeping between tries)', stayAwake: false };
      });
    });
  };

  Cycle.prototype.completePairing = function (res, kind, fallback) {
    var self = this;
    self.save({
      token: res.device_token,
      deviceId: res.device_id,
      pairedKind: kind,
      kindFallback: !!fallback,
      pairingSince: null,
      etag: '',
      backoffStage: 0
    });
    self.log('info', 'paired as ' + res.device_id + ' (kind ' + kind + ')');
    // Go straight into a refresh so a bound dashboard appears without another wake.
    return self.refresh({ reason: 'paired', dropETag: true });
  };

  /** Pair with a code typed on the device (fallback when Register can't be clicked). */
  Cycle.prototype.pairWithCode = function (code) {
    var self = this, st = self.state();
    return self.platform.identity().then(function (dev) {
      return self.client.register(st.serverUrl, self.identity(dev, self.cfg.kind), code);
    }).then(function (res) { return self.completePairing(res, self.cfg.kind, false); });
  };

  Cycle.prototype.unpair = function (why) {
    this.log('warn', 'unpairing: ' + why);
    this.save({ token: '', etag: '', screen: '', kindFallback: false, pairingSince: null });
  };

  // ---- steady state ----------------------------------------------------

  Cycle.prototype.healKind = function (dev) {
    // While paired under the fallback kind keep announcing the real one; the
    // server moves the instance as soon as the catalog entry is installed.
    var self = this, st = self.state(), id = self.identity(dev, self.cfg.kind);
    return self.client.probeKind(st.serverUrl, id).then(function (probe) {
      if (probe !== 'exists') return false;
      return self.client.discover(st.serverUrl, id).then(function (res) {
        if (!res.registered) return false;
        self.save({ kindFallback: false, pairedKind: self.cfg.kind, token: res.device_token || st.token, deviceId: res.device_id || st.deviceId });
        self.log('info', 'server now knows ' + self.cfg.kind + '; device moved to it');
        return true;
      });
    }).catch(function () { return false; });
  };

  Cycle.prototype.refresh = function (trigger) {
    var self = this, cfg = self.cfg, dev, tele, frameRes, download, healed = false;
    var st = self.state();
    return self.platform.identity().then(function (d) {
      dev = d;
      return st.kindFallback ? self.healKind(dev) : false;
    }).then(function (h) {
      healed = h;
      st = self.state();
      var etag = (trigger.dropETag || healed || st.screen !== 'frame') ? '' : st.etag;
      var query = null;
      if (trigger.button) {
        var n = (st.buttonEventId || 0) + 1;
        self.save({ buttonEventId: n });
        query = { button: trigger.button, button_event_id: n };
        if (trigger.button === 'refresh') etag = '';
      }
      return self.client.frame(self.session(), etag, query);
    }).then(function (fr) {
      frameRes = fr;
      if (fr.status !== 200) return null;
      return self.client.download(fr.envelope.url, cfg.maxFrameBytes).then(function (d) { download = d; });
    }).then(function () {
      return self.platform.telemetry();
    }).then(function (t) {
      tele = t || {};
      var body = {
        mac: dev.mac, model: dev.model || cfg.name, fw_version: cfg.fwVersion,
        panel_w: cfg.panelW, panel_h: cfg.panelH
      };
      ['battery_pct', 'battery_mv', 'charging', 'rssi', 'ip'].forEach(function (k) {
        if (tele[k] !== undefined && tele[k] !== null) body[k] = tele[k];
      });
      return self.client.status(self.session(), body);
    }).then(function (status) {
      var paint;
      if (frameRes.status === 200) {
        paint = self.platform.showFrame(download.bytes, frameRes.envelope).then(function () {
          self.save({ etag: frameRes.etag, screen: 'frame', lastPaintAt: self.now() });
        });
      } else if (frameRes.status === 204) {
        paint = self.state().screen === 'noframe' ? Promise.resolve() : self.platform.showPage({
          kind: 'noframe', title: 'Paired. Waiting for a dashboard',
          lines: ['In Tesserae, bind a dashboard to ' + self.state().deviceId + ' and press Send.']
        }).then(function () { self.save({ screen: 'noframe' }); });
      } else {
        paint = Promise.resolve(); // 304: what is on the glass is current
      }
      return paint.then(function () {
        self.save({ backoffStage: 0, lastOkAt: self.now(), lastConfig: status.config || null });
        return { sleepS: self.plannedSleep(status), reason: 'refresh (' + frameRes.status + ')', stayAwake: !!(status.config && status.config.always_on && tele.charging), serverTime: status.server_time };
      });
    }).catch(function (err) {
      if (TC.isAuthError(err)) {
        self.unpair('the server rejected the device token');
        return { sleepS: cfg.pairPollS, reason: 're-pair', stayAwake: true };
      }
      throw err;
    });
  };

  /** Turn the server's schedule into a local sleep: the server decides, the client only clamps. */
  Cycle.prototype.plannedSleep = function (status) {
    var cfg = this.cfg, s = 0;
    if (status && status.wake_at > 0) {
      var serverNow = status.server_time > 0 ? status.server_time : this.now() / 1000;
      s = status.wake_at - serverNow; // use the server's clock so device clock drift can't skew it
    }
    if (!(s > 0) && status && status.next_poll_s > 0) s = status.next_poll_s;
    if (!(s > 0) && status && status.config && status.config.sleep_interval_s > 0) s = Number(status.config.sleep_interval_s);
    if (!(s > 0)) s = cfg.sleepDefaultS;
    return Math.round(clamp(s, cfg.sleepMinS, cfg.sleepMaxS));
  };

  Cycle.prototype.failWake = function (err) {
    var self = this, cfg = self.cfg, st = self.state();
    var stage = Math.min((st.backoffStage || 0), cfg.backoffS.length - 1);
    var sleepS = cfg.backoffS[stage];
    if (err && err.retryAfterS > sleepS) sleepS = Math.min(err.retryAfterS, 24 * 3600);
    var msg = (err && err.message) || String(err);
    self.save({ backoffStage: stage + 1, lastError: msg, lastErrorAt: self.now() });
    self.log('error', msg);
    // Only draw an error page once the outage looks persistent, and never over a
    // good frame: the last dashboard on the glass is more useful than an error.
    var persistent = (stage + 1) >= 4;
    var draw = (persistent && st.screen !== 'frame' && st.screen !== 'error')
      ? self.platform.showPage({ kind: 'error', title: 'Cannot reach Tesserae', lines: [msg, 'Retrying every ' + Math.round(sleepS / 60) + ' min'] })
        .then(function () { self.save({ screen: 'error' }); }, function () {})
      : Promise.resolve();
    // Best effort: tell the server what went wrong (it may be reachable even if one call failed).
    var forward = st.token ? self.client.log(self.session(), 'error', msg).catch(function () {}) : Promise.resolve();
    return Promise.all([draw, forward]).then(function () {
      return { sleepS: sleepS, reason: 'retry after error', stayAwake: false };
    });
  };

  return Cycle;
});
