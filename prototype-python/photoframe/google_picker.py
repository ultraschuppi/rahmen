"""Import photos from Google Photos with the Picker API.

Since 31 March 2025 Google lets third-party apps see only photos the user picks.
Flow:
 1. Connect once (OAuth). Two ways, because the Pi has no public https address:
    - device flow ("TVs and Limited Input devices" client): enter a code at google.com/device;
    - paste flow ("Desktop app" client): sign in, the browser lands on an http://localhost
      page that fails to load, and you paste that address back into the web UI.
 2. "Pick photos" creates a picking session; open its link on the phone and choose photos
    or albums in the Google Photos app.
 3. A background thread waits for the selection, downloads the photos straight away
    (their download links expire after about an hour) and adds them to the library.
"""
import json
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

SCOPE = "https://www.googleapis.com/auth/photospicker.mediaitems.readonly"
AUTH_URL = "https://accounts.google.com/o/oauth2/v2/auth"
TOKEN_URL = "https://oauth2.googleapis.com/token"
DEVICE_URL = "https://oauth2.googleapis.com/device/code"
PICKER = "https://photospicker.googleapis.com/v1"
LOOPBACK = "http://localhost"


class GoogleError(Exception):
    pass


def _http(method, url, data=None, headers=None, form=False, timeout=60):
    headers = dict(headers or {})
    body = None
    if data is not None:
        if form:
            body = urllib.parse.urlencode(data).encode()
            headers["Content-Type"] = "application/x-www-form-urlencoded"
        else:
            body = json.dumps(data).encode()
            headers["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=body, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            raw = r.read()
            ctype = r.headers.get("Content-Type", "")
            return (json.loads(raw or b"{}") if "json" in ctype else raw), r.status
    except urllib.error.HTTPError as e:
        raw = e.read()
        try:
            return json.loads(raw), e.code
        except Exception:
            return {"error": raw[:300].decode(errors="replace")}, e.code


def _duration_s(v, default):
    try:
        return float(str(v).rstrip("s"))
    except Exception:
        return default


class GooglePhotos:
    def __init__(self, db, settings, library):
        self.db = db
        self.settings = settings
        self.lib = library
        self._lock = threading.Lock()
        self._worker = None

    # -- status shown in the web UI ---------------------------------------
    def state(self):
        return self.db.get_setting("google_state", {}) or {}

    def _set_state(self, **kw):
        st = self.state()
        st.update(kw)
        self.db.set_setting("google_state", st)

    def configured(self):
        g = self.settings.get("google")
        return bool(g.get("client_id"))

    def connected(self):
        return bool((self.db.get_setting("google_token") or {}).get("refresh_token"))

    def disconnect(self):
        self.db.set_setting("google_token", None)
        self._set_state(device=None, message="Disconnected.")

    # -- OAuth -------------------------------------------------------------
    def _client(self):
        g = self.settings.get("google")
        if not g.get("client_id"):
            raise GoogleError("Enter the OAuth client ID first (Settings).")
        return g["client_id"], g.get("client_secret", "")

    def _store_token(self, tok):
        if "access_token" not in tok:
            raise GoogleError(f"Google refused: {tok.get('error_description') or tok.get('error') or tok}")
        old = self.db.get_setting("google_token") or {}
        self.db.set_setting("google_token", {
            "access_token": tok["access_token"],
            "refresh_token": tok.get("refresh_token") or old.get("refresh_token"),
            "expires_at": time.time() + float(tok.get("expires_in", 3600)) - 60,
        })

    def start_device_flow(self):
        cid, _ = self._client()
        res, code = _http("POST", DEVICE_URL, {"client_id": cid, "scope": SCOPE}, form=True)
        if code != 200:
            raise GoogleError(f"Device sign-in not available: {res.get('error_description') or res.get('error')}. "
                              "Try the 'paste the address' sign-in instead.")
        self._set_state(device={"user_code": res["user_code"], "url": res.get("verification_url") or res.get("verification_uri"),
                                "until": time.time() + float(res.get("expires_in", 1800))},
                        message="Waiting for you to enter the code at Google…")
        threading.Thread(target=self._poll_device, args=(res,), daemon=True).start()
        return res

    def _poll_device(self, res):
        cid, secret = self._client()
        interval = float(res.get("interval", 5))
        until = time.time() + float(res.get("expires_in", 1800))
        while time.time() < until:
            time.sleep(interval)
            tok, _ = _http("POST", TOKEN_URL, {"client_id": cid, "client_secret": secret, "device_code": res["device_code"],
                                               "grant_type": "urn:ietf:params:oauth:grant-type:device_code"}, form=True)
            err = tok.get("error")
            if err == "authorization_pending":
                continue
            if err == "slow_down":
                interval += 5
                continue
            if err:
                self._set_state(device=None, message=f"Sign-in failed: {tok.get('error_description') or err}")
                return
            self._store_token(tok)
            self._set_state(device=None, message="Connected to Google Photos.")
            return
        self._set_state(device=None, message="The sign-in code expired. Start again.")

    def paste_flow_url(self):
        cid, _ = self._client()
        q = {"client_id": cid, "redirect_uri": LOOPBACK, "response_type": "code", "scope": SCOPE,
             "access_type": "offline", "prompt": "consent"}
        return AUTH_URL + "?" + urllib.parse.urlencode(q)

    def finish_paste_flow(self, pasted):
        cid, secret = self._client()
        q = urllib.parse.parse_qs(urllib.parse.urlparse(pasted.strip()).query)
        if "error" in q:
            raise GoogleError(f"Google says: {q['error'][0]}")
        code = (q.get("code") or [pasted.strip() if "://" not in pasted else ""])[0]
        if not code:
            raise GoogleError("That address has no ?code=… in it.")
        tok, _ = _http("POST", TOKEN_URL, {"client_id": cid, "client_secret": secret, "code": code,
                                           "redirect_uri": LOOPBACK, "grant_type": "authorization_code"}, form=True)
        self._store_token(tok)
        self._set_state(message="Connected to Google Photos.")

    def access_token(self):
        tok = self.db.get_setting("google_token") or {}
        if tok.get("access_token") and time.time() < tok.get("expires_at", 0):
            return tok["access_token"]
        if not tok.get("refresh_token"):
            raise GoogleError("Not connected to Google Photos.")
        cid, secret = self._client()
        res, _ = _http("POST", TOKEN_URL, {"client_id": cid, "client_secret": secret,
                                           "refresh_token": tok["refresh_token"], "grant_type": "refresh_token"}, form=True)
        if res.get("error") == "invalid_grant":
            self.db.set_setting("google_token", None)
            raise GoogleError("Google ended the connection (an app in 'Testing' mode gets 7-day sign-ins). Connect again.")
        self._store_token(res)
        return self.db.get_setting("google_token")["access_token"]

    # -- picking -----------------------------------------------------------
    def start_picking(self):
        with self._lock:
            if self._worker and self._worker.is_alive():
                return self.state().get("session")
            auth = {"Authorization": "Bearer " + self.access_token()}
            res, code = _http("POST", PICKER + "/sessions", {}, headers=auth)
            if code != 200:
                raise GoogleError(f"Could not start picking: {res.get('error', res)}")
            sess = {"id": res["id"], "uri": res["pickerUri"], "started": time.time()}
            self._set_state(session=sess, message="Open the link and choose photos in Google Photos.")
            self._worker = threading.Thread(target=self._wait_and_import, args=(res,), daemon=True)
            self._worker.start()
            return sess

    def _wait_and_import(self, sess):
        try:
            poll = _duration_s((sess.get("pollingConfig") or {}).get("pollInterval"), 5)
            timeout = _duration_s((sess.get("pollingConfig") or {}).get("timeoutIn"), 1800)
            until = time.time() + timeout
            while time.time() < until:
                time.sleep(max(2, poll))
                res, code = _http("GET", f"{PICKER}/sessions/{sess['id']}", headers=self._auth())
                if code != 200:
                    raise GoogleError(f"session check failed: {res.get('error', res)}")
                if res.get("mediaItemsSet"):
                    break
                poll = _duration_s((res.get("pollingConfig") or {}).get("pollInterval"), poll)
            else:
                self._set_state(session=None, message="Picking timed out. Start again.")
                return
            added = skipped = failed = 0
            token = ""
            while True:
                q = {"sessionId": sess["id"], "pageSize": 100}
                if token:
                    q["pageToken"] = token
                res, code = _http("GET", f"{PICKER}/mediaItems?" + urllib.parse.urlencode(q), headers=self._auth())
                if code != 200:
                    raise GoogleError(f"listing failed: {res.get('error', res)}")
                for item in res.get("mediaItems", []):
                    if item.get("type") not in (None, "PHOTO"):
                        skipped += 1
                        continue
                    mf = item.get("mediaFile") or {}
                    try:
                        data, c = _http("GET", mf["baseUrl"] + "=w4096-h4096", headers=self._auth(), timeout=120)
                        if c != 200 or not isinstance(data, (bytes, bytearray)):
                            raise GoogleError(f"download HTTP {c}")
                        name = mf.get("filename") or (item["id"] + ".jpg")
                        pid, created = self.lib.add_bytes(bytes(data), name, "google")
                        if created and item.get("createTime"):
                            self.db.run("UPDATE photos SET taken_at=COALESCE(taken_at, ?) WHERE id=?",
                                        (item["createTime"][:19], pid))
                        added += created
                        skipped += not created
                    except Exception as e:
                        failed += 1
                        self.db.event("warn", f"Google Photos: {mf.get('filename')}: {e}")
                    self._set_state(message=f"Importing… {added} added, {skipped} skipped, {failed} failed")
                token = res.get("nextPageToken")
                if not token:
                    break
            _http("DELETE", f"{PICKER}/sessions/{sess['id']}", headers=self._auth())
            msg = f"Imported from Google Photos: {added} new, {skipped} already there or not photos, {failed} failed."
            self.db.event("info", msg)
            self._set_state(session=None, message=msg)
        except Exception as e:
            self.db.event("error", f"Google Photos import: {e}")
            self._set_state(session=None, message=f"Import failed: {e}")

    def _auth(self):
        return {"Authorization": "Bearer " + self.access_token()}
