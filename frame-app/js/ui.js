/*
 * The only DOM code: paints a frame image or a status page into #panel.
 * Status pages use black on white with large type: they are drawn rarely
 * and must read at a distance on a 32" wall panel.
 *
 */
(function (root) {
  'use strict';
  function UI(doc, opts) {
    this.doc = doc;
    this.panel = doc.getElementById('panel');
    this.statusEl = doc.getElementById('status');
    this.debug = !!(opts && opts.debug);
    // Frames arrive already rotated by Tesserae; status pages are HTML and get
    // the same clockwise turn so they read upright on a portrait mount.
    this.pageRotate = ((opts && opts.rotation) || 0) % 360;
  }

  UI.prototype.clear = function () {
    while (this.panel.firstChild) this.panel.removeChild(this.panel.firstChild);
  };

  /**
   * Resolve once the image has decoded and replaced the old one, plus settleMs.
   * Uses a data: URL: blob: URLs do not load from a packaged Tizen app's
   * file:// origin. The decoded image goes in with one DOM change so the
   * e-paper refreshes once.
   */
  UI.prototype.showImage = function (bytes, env, settleMs) {
    var self = this;
    var fmt = (env && env.format) || 'png';
    var type = fmt === 'bmp' ? 'image/bmp' : (fmt === 'jpg' || fmt === 'jpeg' ? 'image/jpeg' : 'image/png');
    return new Promise(function (resolve, reject) {
      var reader = new FileReader();
      reader.onerror = function () { reject(new Error('could not read the frame bytes')); };
      reader.onload = function () {
        var img = self.doc.createElement('img');
        img.className = 'frame';
        img.onload = function () {
          var exact = img.naturalWidth === self.panel.clientWidth && img.naturalHeight === self.panel.clientHeight;
          if (!exact) img.classList.add('scaled');
          self.clear();
          self.panel.appendChild(img);
          self.status('painted ' + (env.render_id || '') + ' ' + img.naturalWidth + 'x' + img.naturalHeight + ' on ' + self.panel.clientWidth + 'x' + self.panel.clientHeight + (exact ? ' (1:1)' : ' (scaled)'), true);
          setTimeout(resolve, settleMs || 0);
        };
        img.onerror = function () { reject(new Error('the frame did not decode as an image (format ' + fmt + ')')); };
        img.src = reader.result;
      };
      reader.readAsDataURL(new Blob([bytes], { type: type }));
    });
  };

  UI.prototype.showPage = function (page) {
    var d = this.doc;
    this.clear();
    var box = d.createElement('div');
    box.className = 'page page-' + page.kind + (this.pageRotate ? ' rot' + this.pageRotate : '');
    var h = d.createElement('h1');
    h.textContent = page.title;
    box.appendChild(h);
    (page.lines || []).forEach(function (l) {
      var p = d.createElement('p'); p.textContent = l; box.appendChild(p);
    });
    var foot = d.createElement('p');
    foot.className = 'foot';
    foot.textContent = 'Tesserae for Samsung EM32DX';
    box.appendChild(foot);
    this.panel.appendChild(box);
    this.status('page ' + page.kind, true);
    return new Promise(function (r) { setTimeout(r, 50); });
  };

  /**
   * Log a status line. The debug bar on the panel changes only with a paint
   * (onPaint true, same task as the DOM swap): any other DOM change makes the
   * e-paper run a full refresh, and a bar ticking every poll would flash the
   * panel every 30 s. Between paints, read the console.
   */
  UI.prototype.status = function (msg, onPaint) {
    if (typeof console !== 'undefined') console.log('[tesserae] ' + msg);
    if (onPaint && this.debug && this.statusEl) this.statusEl.textContent = new Date().toISOString().slice(11, 19) + ' ' + msg;
  };

  root.TesseraeUI = UI;
})(this);
