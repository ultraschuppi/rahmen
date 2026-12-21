/*
 * Tesserae v1 REST device API client.
 * https://docs.tesserae.ink/dev/client-protocol/
 *
 * Plain script (no bundler): loads in the Tizen web engine as a global
 * (window.TesseraeClient) and in Node tests via require().
 *
 * Every method resolves to a plain object; HTTP failures reject with an
 * HttpError carrying the status, a short server message and Retry-After.
 */
(function (root, factory) {
  if (typeof module === 'object' && module.exports) module.exports = factory();
  else root.TesseraeClient = factory();
})(typeof self !== 'undefined' ? self : this, function () {
  'use strict';

  var DEVICE_ID_RE = /^[a-z][a-z0-9_-]{1,31}$/;

  function HttpError(status, body, retryAfterS) {
    this.name = 'HttpError';
    this.status = status;
    this.body = body || '';
    this.retryAfterS = retryAfterS || 0;
    var msg = serverMessage(this.body);
    this.message = 'Tesserae returned HTTP ' + status + (msg ? ': ' + msg : '');
  }
  HttpError.prototype = Object.create(Error.prototype);
  HttpError.prototype.constructor = HttpError;

  function isAuthError(err) {
    return !!err && err.name === 'HttpError' && (err.status === 401 || err.status === 403);
  }

  function serverMessage(body) {
    body = String(body || '').trim();
    if (!body) return '';
    try {
      var j = JSON.parse(body);
      if (j && (j.error || j.message)) return String(j.error || j.message);
    } catch (e) { /* not JSON */ }
    if (body.charAt(0) === '<') return 'the server answered with HTML, not JSON; check the server URL';
    return body.length > 160 ? body.slice(0, 160) + '…' : body;
  }

  function parseRetryAfter(v) {
    if (!v) return 0;
    var n = parseInt(v, 10);
    if (!isNaN(n) && String(n) === String(v).trim()) return Math.max(0, n);
    var t = Date.parse(v);
    return isNaN(t) ? 0 : Math.max(0, Math.round((t - Date.now()) / 1000));
  }

  function stripSlash(s) { return String(s || '').replace(/\/+$/, ''); }

  function absolute(base, u) {
    if (/^https?:\/\//i.test(u)) return u;
    return stripSlash(base) + (u.charAt(0) === '/' ? '' : '/') + u;
  }

  function quoteETag(e) {
    if (!e) return '';
    if (/^W\//.test(e) || e.charAt(0) === '"') return e;
    return '"' + e + '"';
  }

  function unquoteETag(e) { return String(e || '').replace(/^W\//, '').replace(/^"|"$/g, ''); }

  /**
   * @param {object} opts
   * @param {function} [opts.fetch]   fetch implementation (defaults to global fetch)
   * @param {number}   [opts.timeoutMs]
   * @param {string}   [opts.userAgent] sent as X-Tesserae-Client (browsers forbid setting User-Agent)
   */
  function Client(opts) {
    opts = opts || {};
    this.fetch = opts.fetch || (typeof fetch === 'function' ? fetch.bind(typeof self !== 'undefined' ? self : globalThis) : null);
    if (!this.fetch) throw new Error('no fetch implementation available');
    this.timeoutMs = opts.timeoutMs || 45000;
    this.clientName = opts.userAgent || 'tesserae-em32dx';
  }

  Client.prototype._request = function (method, url, headers, body, timeoutMs) {
    var self = this;
    var ctl = typeof AbortController === 'function' ? new AbortController() : null;
    var timer = null;
    var init = { method: method, headers: headers || {}, cache: 'no-store', redirect: 'follow' };
    init.headers['X-Tesserae-Client'] = self.clientName;
    if (body !== undefined) {
      init.body = typeof body === 'string' ? body : JSON.stringify(body);
      init.headers['Content-Type'] = 'application/json';
    }
    if (ctl) init.signal = ctl.signal;
    var p = self.fetch(url, init);
    var limit = timeoutMs || self.timeoutMs;
    var timeout = new Promise(function (_, reject) {
      timer = setTimeout(function () {
        if (ctl) ctl.abort();
        reject(new Error('timed out after ' + Math.round(limit / 1000) + ' s: ' + method + ' ' + url));
      }, limit);
    });
    return Promise.race([p, timeout]).then(function (resp) {
      clearTimeout(timer);
      return resp;
    }, function (err) {
      clearTimeout(timer);
      throw err;
    });
  };

  // Read a body as text, but never on 204/304 (no body; some stacks block).
  function readText(resp) {
    if (resp.status === 204 || resp.status === 304) return Promise.resolve('');
    return resp.text();
  }

  function fail(resp, text) {
    return new HttpError(resp.status, text, parseRetryAfter(resp.headers.get('Retry-After')));
  }

  Client.prototype._pair = function (base, path, identity, code) {
    if (!identity || !identity.device_id || !identity.mac) {
      return Promise.reject(new Error('device id and MAC address are required to pair'));
    }
    var headers = {};
    if (code) headers['X-Pairing-Code'] = code;
    return this._request('POST', stripSlash(base) + path, headers, identity).then(function (resp) {
      return readText(resp).then(function (text) {
        if (resp.status !== 200 && resp.status !== 201) throw fail(resp, text);
        var out;
        try { out = JSON.parse(text || '{}'); } catch (e) { throw new Error('could not decode the pairing response'); }
        out.status = out.status || resp.status;
        if (out.device_token) out.registered = true;
        var hdrId = resp.headers.get('X-Tesserae-Device-Id');
        if (hdrId) {
          out.device_id = hdrId;
          out.device_id_changed = String(resp.headers.get('X-Tesserae-Device-Id-Changed')).toLowerCase() === 'true';
        }
        if (!out.device_id) out.device_id = identity.device_id;
        if (!(out.retry_after_s > 0)) out.retry_after_s = 30;
        return out;
      });
    });
  };

  /** Announce the device. Resolves {registered:false, retry_after_s} until the admin clicks Register. */
  Client.prototype.discover = function (base, identity) {
    return this._pair(base, '/api/v1/device/discover', identity, '');
  };

  /** Pair with a 6-digit code minted in Settings -> Devices -> Pair new device. */
  Client.prototype.register = function (base, identity, code) {
    code = String(code || '').trim();
    if (!/^\d{6}$/.test(code)) return Promise.reject(new Error('a pairing code has six digits'));
    return this._pair(base, '/api/v1/device/register', identity, code);
  };

  /**
   * Ask whether the server knows a device kind, without pairing.
   * /register validates the kind before the code, so a dummy code answers
   * 400 "unknown device kind" for a missing kind and 403 for a known one.
   * Resolves 'exists' | 'missing' | 'unknown'.
   */
  Client.prototype.probeKind = function (base, identity) {
    return this._pair(base, '/api/v1/device/register', identity, '000000').then(function () {
      return 'exists';
    }, function (err) {
      if (!err || err.name !== 'HttpError') return 'unknown';
      if (err.status === 400 && /unknown device kind/i.test(err.body)) return 'missing';
      if (err.status === 429 || err.status >= 500) return 'unknown';
      return 'exists';
    });
  };

  function authHeaders(session) {
    return { Authorization: 'Bearer ' + session.token };
  }

  function devicePath(session, leaf) {
    return stripSlash(session.base) + '/api/v1/device/' + encodeURIComponent(session.deviceId) + '/' + leaf;
  }

  /**
   * Poll for the current frame.
   * Resolves {status:200, etag, envelope} | {status:304} | {status:204}.
   * @param {object} [query] e.g. {button:'refresh', button_event_id: 7}
   */
  Client.prototype.frame = function (session, etag, query) {
    var url = devicePath(session, 'frame');
    if (query) {
      var qs = Object.keys(query).filter(function (k) { return query[k] !== undefined && query[k] !== null && query[k] !== ''; })
        .map(function (k) { return encodeURIComponent(k) + '=' + encodeURIComponent(query[k]); }).join('&');
      if (qs) url += '?' + qs;
    }
    var headers = authHeaders(session);
    if (etag) headers['If-None-Match'] = quoteETag(etag);
    return this._request('GET', url, headers).then(function (resp) {
      return readText(resp).then(function (text) {
        var out = { status: resp.status, etag: unquoteETag(resp.headers.get('ETag')) };
        if (resp.status === 304 || resp.status === 204) return out;
        if (resp.status !== 200) throw fail(resp, text);
        var env;
        try { env = JSON.parse(text); } catch (e) { throw new Error('could not decode the frame envelope'); }
        if (!env || !env.url) throw new Error('frame envelope has no url');
        env.url = absolute(session.base, env.url);
        out.envelope = env;
        if (!out.etag) out.etag = env.render_id || '';
        return out;
      });
    });
  };

  /** Heartbeat. Resolves the server's {next_poll_s, wake_at?, server_time, config, ...}. */
  Client.prototype.status = function (session, body) {
    return this._request('POST', devicePath(session, 'status'), authHeaders(session), body || {}).then(function (resp) {
      return resp.text().then(function (text) {
        if (resp.status !== 200) throw fail(resp, text);
        try { return JSON.parse(text || '{}'); } catch (e) { throw new Error('could not decode the status response'); }
      });
    });
  };

  /** Forward a line to Settings -> Events. Advisory: callers should ignore failures. */
  Client.prototype.log = function (session, level, msg) {
    if (!session || !session.token) return Promise.reject(new Error('not paired'));
    return this._request('POST', devicePath(session, 'log'), authHeaders(session), { level: level, msg: String(msg).slice(0, 2000) }, 15000)
      .then(function (resp) {
        return resp.text().then(function (text) { if (resp.status !== 200) throw fail(resp, text); return true; });
      });
  };

  /** Download a frame artefact. Frame URLs are unauthenticated on the LAN: never send the token. */
  Client.prototype.download = function (url, maxBytes) {
    maxBytes = maxBytes || 32 * 1024 * 1024;
    return this._request('GET', url, {}, undefined, 120000).then(function (resp) {
      if (resp.status !== 200) return resp.text().then(function (t) { throw fail(resp, t); });
      var len = parseInt(resp.headers.get('Content-Length') || '0', 10);
      if (len > maxBytes) throw new Error('frame is ' + len + ' bytes, over the ' + maxBytes + '-byte limit');
      return resp.arrayBuffer().then(function (buf) {
        if (buf.byteLength > maxBytes) throw new Error('frame is over the size limit');
        if (len && buf.byteLength !== len) throw new Error('frame download truncated (' + buf.byteLength + ' of ' + len + ' bytes)');
        return { bytes: buf, contentType: resp.headers.get('Content-Type') || '' };
      });
    });
  };

  return {
    Client: Client,
    HttpError: HttpError,
    isAuthError: isAuthError,
    DEVICE_ID_RE: DEVICE_ID_RE,
    _internal: { serverMessage: serverMessage, parseRetryAfter: parseRetryAfter, absolute: absolute, quoteETag: quoteETag, unquoteETag: unquoteETag }
  };
});
