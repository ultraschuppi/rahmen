"""The photo catalogue on disk: originals, thumbnails, rendered frames."""
import datetime as dt
import hashlib
import os
import shutil
import time
from pathlib import Path

from PIL import Image, ImageOps

from . import render

IMAGE_EXT = {".jpg", ".jpeg", ".png", ".webp", ".heic", ".heif", ".tif", ".tiff", ".bmp"}


class Library:
    def __init__(self, db, data_dir):
        self.db = db
        self.data = Path(data_dir)
        self.originals = self.data / "originals"
        self.thumbs = self.data / "thumbs"
        self.renders = self.data / "renders"
        self.inbox = self.data / "inbox"
        self.install = self.data / "install"
        for p in (self.originals, self.thumbs, self.renders, self.inbox, self.install):
            p.mkdir(parents=True, exist_ok=True)

    # -- adding ------------------------------------------------------------
    def add_bytes(self, data, filename, source):
        """Add one image. Returns (photo id, created?). Raises ValueError if it isn't an image."""
        sha1 = hashlib.sha1(data).hexdigest()
        existing = self.db.one("SELECT id FROM photos WHERE sha1=?", (sha1,))
        if existing:
            return existing["id"], False
        ext = Path(filename).suffix.lower() or ".jpg"
        if ext not in IMAGE_EXT:
            ext = ".jpg"
        stored = sha1 + ext
        path = self.originals / stored
        tmp = path.with_suffix(ext + ".part")
        tmp.write_bytes(data)
        try:
            with Image.open(tmp) as im:
                taken = _taken_at(im)
                im = ImageOps.exif_transpose(im)
                w, h = im.size
        except Exception as e:
            tmp.unlink(missing_ok=True)
            raise ValueError(f"{filename}: not an image the server can read ({e.__class__.__name__})")
        os.replace(tmp, path)
        pid = self.db.run(
            "INSERT INTO photos(sha1, filename, stored, source, width, height, taken_at, added_at) "
            "VALUES(?,?,?,?,?,?,?,?)",
            (sha1, Path(filename).name[:200], stored, source, w, h, taken, time.time()))
        return pid, True

    def import_inbox(self):
        """Move every image in data/inbox (and subfolders) into the library."""
        added, skipped, failed = 0, 0, []
        for p in sorted(self.inbox.rglob("*")):
            if not p.is_file() or p.suffix.lower() not in IMAGE_EXT or p.name.startswith("."):
                continue
            if time.time() - p.stat().st_mtime < 30:
                continue  # may still be copying in
            try:
                _, created = self.add_bytes(p.read_bytes(), p.name, "folder")
                added += created
                skipped += not created
                p.unlink()
            except ValueError as e:
                failed.append(str(e))
        return added, skipped, failed

    # -- reading -----------------------------------------------------------
    def path(self, photo):
        return self.originals / photo["stored"]

    def thumb(self, photo):
        t = self.thumbs / f"{photo['id']}.jpg"
        if not t.exists():
            t.write_bytes(render.thumbnail_bytes(self.path(photo)))
        return t

    def delete(self, photo_id):
        photo = self.db.one("SELECT * FROM photos WHERE id=?", (photo_id,))
        if not photo:
            return False
        self.db.run("UPDATE slots SET photo_id=NULL WHERE photo_id=? AND served_at IS NULL", (photo_id,))
        self.db.run("DELETE FROM photos WHERE id=?", (photo_id,))
        for p in [self.path(photo), self.thumbs / f"{photo_id}.jpg", *self.renders.glob(f"p{photo_id}-*")]:
            Path(p).unlink(missing_ok=True)
        return True

    def disk_usage(self):
        total = sum(f.stat().st_size for f in self.originals.iterdir() if f.is_file())
        free = shutil.disk_usage(self.data).free
        return total, free


def _taken_at(im):
    try:
        exif = im.getexif()
        raw = exif.get_ifd(0x8769).get(0x9003) or exif.get(0x0132)  # DateTimeOriginal, DateTime
        if raw:
            return dt.datetime.strptime(str(raw).strip()[:19], "%Y:%m:%d %H:%M:%S").isoformat()
    except Exception:
        pass
    return None
