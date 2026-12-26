/* nypm4tidal service worker: cache static shell, never cache /api.
 *
 * This worker only manages Cache Storage entries named `nypm4tidal-shell-*`.
 * User song downloads live in IndexedDB (database `nypm4tidal`) and are never
 * touched here: they survive app upgrades by design. */
var CACHE = 'nypm4tidal-shell-__BUILD_VERSION__';
var SHELL = [
  '/',
  '/styles.css',
  '/nypm4tidal.js?v=__BUILD_VERSION__',
  '/nypm4tidal_bg.wasm?v=__BUILD_VERSION__',
  '/manifest.webmanifest',
  '/icons/logo.png',
  '/icons/favicon-32x32.png',
  '/img/default-avatar.svg',
  '/img/default-cover.svg',
];

self.addEventListener('install', function (event) {
  event.waitUntil(
    caches.open(CACHE).then(function (cache) {
      return cache.addAll(SHELL).catch(function () {});
    })
  );
  self.skipWaiting();
});

self.addEventListener('activate', function (event) {
  event.waitUntil(
    caches.keys().then(function (keys) {
      return Promise.all(
        keys
          .filter(function (k) {
            return k.startsWith('nypm4tidal-shell-') && k !== CACHE;
          })
          .map(function (k) {
            return caches.delete(k);
          })
      );
    })
  );
  self.clients.claim();
});

self.addEventListener('fetch', function (event) {
  var request = event.request;
  if (request.method !== 'GET') return;
  var url = new URL(request.url);
  if (url.origin !== self.location.origin) return;
  if (url.pathname.indexOf('/api') === 0) return;

  if (request.mode === 'navigate') {
    event.respondWith(
      fetch(request).catch(function () {
        return caches.match('/');
      })
    );
    return;
  }

  event.respondWith(
    caches.match(request).then(function (cached) {
      if (cached) return cached;
      return fetch(request).then(function (response) {
        if (response && response.status === 200) {
          var copy = response.clone();
          caches.open(CACHE).then(function (cache) {
            cache.put(request, copy);
          });
        }
        return response;
      });
    })
  );
});
