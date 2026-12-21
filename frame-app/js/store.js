/* Persistent state in localStorage (survives app restart and deep sleep on Tizen). */
(function (root, factory) {
  if (typeof module === 'object' && module.exports) module.exports = factory();
  else root.TesseraeStore = factory();
})(typeof self !== 'undefined' ? self : this, function () {
  'use strict';
  var KEY = 'tesserae.em32dx.state.v1';
  function Store(storage) { this.storage = storage; }
  Store.prototype.get = function () {
    try { return JSON.parse(this.storage.getItem(KEY) || '{}'); } catch (e) { return {}; }
  };
  Store.prototype.set = function (obj) { this.storage.setItem(KEY, JSON.stringify(obj)); };
  Store.prototype.clear = function () { this.storage.removeItem(KEY); };
  return Store;
});
