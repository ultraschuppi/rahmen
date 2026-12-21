/*
 * Browser simulator platform: runs the app in desktop Chrome so the whole
 * flow can be exercised against a real or mock Tesserae server before the
 * device arrives. "Deep sleep" is a setTimeout with the panel left as-is,
 * compressed by ?timescale=N (e.g. 60 = one minute of sleep per second).
 */
(function (root) {
  'use strict';
  var qs = new URLSearchParams(location.search);
  var timescale = Number(qs.get('timescale') || 1);

  function sim(ui) {
    return {
      name: 'browser-sim',
      identity: function () {
        return Promise.resolve({ mac: qs.get('mac') || '02:00:00:E3:2D:01', model: 'EM32DX (simulator)', firmware: 'sim' });
      },
      telemetry: function () {
        var t = { ip: '127.0.0.1', rssi: -55 };
        if (navigator.getBattery) {
          return navigator.getBattery().then(function (b) {
            t.battery_pct = Math.round(b.level * 100); t.charging = b.charging; return t;
          }, function () { return t; });
        }
        return Promise.resolve(t);
      },
      onExternalPower: function () { return Promise.resolve(qs.get('mains') === '1'); },
      showFrame: function (bytes, env) { return ui.showImage(bytes, env, 1500 / timescale); },
      showPage: function (page) { return ui.showPage(page); },
      sleep: function (plan, wake) {
        var ms = Math.max(1000, plan.sleepS * 1000 / (plan.stayAwake ? 1 : timescale));
        ui.status('sleep ' + plan.sleepS + ' s (' + plan.reason + ')' + (plan.stayAwake ? ', awake' : ', deep sleep simulated') + ', next wake in ' + Math.round(ms / 1000) + ' s real time');
        setTimeout(function () { wake({ reason: plan.stayAwake ? 'poll' : 'timer' }); }, ms);
        return Promise.resolve();
      },
      storage: window.localStorage
    };
  }
  root.TesseraePlatforms = root.TesseraePlatforms || {};
  root.TesseraePlatforms.sim = sim;
})(this);
