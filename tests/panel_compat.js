#!/usr/bin/env node
/*
 * Runs the real tesserae.em32dx app logic (its client and wake cycle) against this server,
 * with the Samsung-specific parts faked. Checks pairing, frame download, 304 and the sleep plan.
 *
 *   TESSERAE_APP=/path/to/tesserae.em32dx/app node tests/panel_compat.js http://localhost:8765
 * Approve the panel in the web UI (or let this script do it via the UI route) when asked.
 */
'use strict';
const path = require('path');
const appDir = process.env.TESSERAE_APP;
if (!appDir) { console.error('set TESSERAE_APP to the app/ folder of a tesserae.em32dx checkout'); process.exit(2); }
const TC = require(path.join(appDir, 'js/tesserae-client.js'));
const Cycle = require(path.join(appDir, 'js/cycle.js'));
const base = process.argv[2] || 'http://localhost:8765';

let state = { serverUrl: base };
const store = { get: () => state, set: (s) => { state = s; } };
const painted = [];
const platform = {
  identity: async () => ({ mac: 'a4:30:7a:12:34:56', model: 'EM32DX', firmware: 'S-RSEDWWC-1061.0' }),
  telemetry: async () => ({ battery_pct: 83, charging: false, rssi: -58 }),
  showFrame: async (bytes, env) => { painted.push({ bytes: bytes.byteLength, env }); },
  showPage: async (page) => { console.log('  page:', page.title); },
  onExternalPower: async () => true,
};
const cycle = new Cycle({ client: new TC.Client({ timeoutMs: 60000 }), store, platform, config: { fwVersion: '0.1.7' }, log: (l, m) => console.log('  log', l, m) });

function check(cond, msg) { if (!cond) { console.error('FAIL:', msg); process.exit(1); } console.log('ok  ', msg); }

(async () => {
  let plan = await cycle.runWake({ reason: 'boot' });
  check(plan.reason === 'pairing', 'first wake: waits for approval (' + plan.reason + ')');
  const id = Cycle.defaultDeviceId('em32dx', 'a4:30:7a:12:34:56');
  const r = await fetch(base + '/api/panels/' + id + '/approve', { method: 'POST', redirect: 'manual', headers: process.env.PF_AUTH ? { Authorization: process.env.PF_AUTH } : {} });
  check(r.status === 200, 'approved ' + id + ' through the web UI route');
  plan = await cycle.runWake({ reason: 'timer' });
  check(state.token && painted.length === 1, 'second wake: paired and painted a frame (' + plan.reason + ')');
  check(painted[0].env.native_w === 2560 && painted[0].bytes > 1000, 'frame is ' + painted[0].bytes + ' bytes for 2560x1440');
  const wakeIn = plan.sleepS;
  check(wakeIn >= 60 && wakeIn <= 24 * 3600, 'sleeps ' + Math.round(wakeIn / 60) + ' min until the next slot');
  plan = await cycle.runWake({ reason: 'timer' });
  check(painted.length === 1 && /304/.test(plan.reason), 'third wake: same slot -> 304, no repaint (' + plan.reason + ')');
  console.log('panel app compatibility: all good');
})().catch((e) => { console.error('FAIL:', e); process.exit(1); });
