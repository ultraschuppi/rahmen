"""Settings with defaults, stored as JSON in the database and edited in the web UI."""
import copy
import hashlib
import json

# The six Spectra 6 inks. The panel is sent pure colours (PNG palette below);
# dithering is done against MEASURED colours, i.e. what the inks really look like
# (darker and more muted than pure RGB). The measured values are a starting point
# from community measurements of Spectra 6 panels; tune them in Settings.
INKS = ["black", "white", "yellow", "red", "blue", "green"]
PURE = {
    "black": [0, 0, 0], "white": [255, 255, 255], "yellow": [255, 255, 0],
    "red": [255, 0, 0], "blue": [0, 0, 255], "green": [0, 255, 0],
}
MEASURED = {
    "black": [25, 30, 33], "white": [232, 232, 232], "yellow": [239, 222, 68],
    "red": [178, 19, 24], "blue": [33, 87, 186], "green": [18, 95, 32],
}

MOUNTS = {
    # name: (label, logical width, logical height, PIL transpose to native or None)
    "landscape": ("Landscape (as on a desk)", 2560, 1440, None),
    "landscape_flipped": ("Landscape, upside down", 2560, 1440, "ROTATE_180"),
    "portrait_ccw": ("Portrait, panel turned anticlockwise (as tesserae.em32dx)", 1440, 2560, "ROTATE_270"),
    "portrait_cw": ("Portrait, panel turned clockwise", 1440, 2560, "ROTATE_90"),
}

DEFAULTS = {
    "schedule": {
        "times": ["07:00", "12:00"],
        "timezone": "Europe/Berlin",
        # A panel that checks in this many minutes before a slot gets that slot's
        # photo. It wakes a little early on purpose (boot + Wi-Fi), and its clock drifts.
        "early_minutes": 20,
        "paused": False,
    },
    "display": {
        "mount": "portrait_ccw",
        "default_fit": "auto",        # auto | fill | fit
        "auto_crop_limit": 0.35,      # auto: crop if at most this share of the photo is lost, else fit
        "background": "#ffffff",      # around a fitted photo
    },
    "tone": {
        "autocontrast": True,
        "exposure": 1.05,
        "contrast": 1.10,
        "saturation": 1.45,
        "scurve": 0.25,               # 0 = off, 1 = strong
        "sharpen": 0.6,               # 0 = off
        "dither": "floyd",            # floyd | none
        "measured": MEASURED,
    },
    "selection": {
        "favorite_weight": 3,
        "avoid_recent_share": 0.5,    # don't repeat any of the last N shown, N = share * pool size
        "avoid_same_day": True,       # don't follow a photo with one taken the same day
    },
    "google": {
        "client_id": "",
        "client_secret": "",
    },
}


def _merge(base, over):
    out = copy.deepcopy(base)
    for k, v in (over or {}).items():
        if isinstance(v, dict) and isinstance(out.get(k), dict):
            out[k] = _merge(out[k], v)
        else:
            out[k] = v
    return out


class Settings:
    def __init__(self, db):
        self.db = db

    def get(self, group):
        return _merge(DEFAULTS[group], self.db.get_setting(group, {}))

    def set(self, group, values):
        merged = _merge(self.get(group), values)
        self.db.set_setting(group, merged)
        return merged

    def render_hash(self):
        """Changes whenever a setting that affects the rendered image changes."""
        d, t = self.get("display"), self.get("tone")
        key = json.dumps({"d": d, "t": t, "v": 1}, sort_keys=True)
        return hashlib.sha1(key.encode()).hexdigest()[:10]
