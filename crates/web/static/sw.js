/* Only the app shell lives here. Downloads stay in IndexedDB across updates. */
const CACHE = 'nypm4tidal-shell-__BUILD_VERSION__';
const ENTRY = '/nypm4tidal.js?v=__BUILD_VERSION__';
const CORE = [
  ['/', ['text/html']],
  ['/styles.css?v=__BUILD_VERSION__', ['text/css'], 'sha256-__CSS_SHA256__'],
  [ENTRY, ['text/javascript', 'application/javascript', 'text/ecmascript', 'application/ecmascript']],
  ['/nypm4tidal_bg.wasm?v=__BUILD_VERSION__', ['application/wasm'], 'sha256-__WASM_SHA256__'],
];
const EXTRAS = [
  '/manifest.webmanifest',
  '/icons/logo.png',
  '/icons/favicon-32x32.png',
  '/img/default-avatar.svg',
  '/img/default-cover.svg',
  '/fonts/Barlow-Regular.woff2',
  '/fonts/Barlow-Medium.woff2',
  '/fonts/Barlow-SemiBold.woff2',
  '/fonts/Barlow-Bold.woff2',
  '/fonts/Barlow-ExtraBold.woff2',
  '/fonts/Barlow-Black.woff2',
];

async function installShell() {
  const cache = await caches.open(CACHE);
  // A 200 can be an HTML maintenance page or an asset from a different
  // deployment. Verify MIME, versioned links and binary integrity first.
  try {
    for (const [path, types, integrity = ''] of CORE) {
      const response = await fetch(new Request(path, { cache: 'reload', integrity }));
      const type = (response.headers.get('content-type') || '').split(';')[0].trim().toLowerCase();
      if (response.status !== 200 || !types.includes(type)) {
        throw new Error(`Invalid shell response: ${path} (${response.status}, ${type})`);
      }
      if (path === '/') {
        const html = await response.clone().text();
        if (!html.includes(ENTRY) || !html.includes('/styles.css?v=__BUILD_VERSION__')) {
          throw new Error('Offline shell version mismatch');
        }
      }
      if (path === ENTRY && !(await response.clone().text()).includes('"nypm4tidal_bg.wasm?v=__BUILD_VERSION__"')) {
        throw new Error('Offline JS/WASM version mismatch');
      }
      await cache.put(path, response);
    }
  } catch (error) {
    await caches.delete(CACHE);
    throw error;
  }
  // A missing icon or font must not block the player.
  await Promise.all(EXTRAS.map(async path => {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 1500);
    try {
      const response = await fetch(new Request(path, { signal: controller.signal, cache: 'reload' }));
      if (response.ok && response.status === 200) await cache.put(path, response);
    } catch {
      // Optional artwork and fonts never block core installation.
    } finally {
      clearTimeout(timer);
    }
  }));
  await self.skipWaiting();
}

self.addEventListener('install', event => event.waitUntil(installShell()));

self.addEventListener('activate', event => {
  event.waitUntil((async () => {
    const keys = await caches.keys();
    await Promise.all(keys
      .filter(key => key.startsWith('nypm4tidal-shell-') && key !== CACHE)
      .map(key => caches.delete(key)));
    await self.clients.claim();
  })());
});

async function navigate(request, url) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 3500);
  let response;
  try {
    response = await fetch(request, { signal: controller.signal });
    // Do not replace access control, redirects, or 404 pages.
    if (response.status < 500) return response;
  } catch {
    // A disconnected origin may still report navigator.onLine === true.
  } finally {
    clearTimeout(timer);
  }
  const shell = await caches.match('/', { cacheName: CACHE });
  if (!shell) return response || Response.error();
  // The installed PWA starts at /. Home requires the remote catalog.
  // Leave deep links (including download filters and groups) untouched.
  if (url.pathname === '/' || url.pathname === '/index.html') {
    return Response.redirect(new URL('/downloads', url.origin));
  }
  return shell;
}

self.addEventListener('fetch', event => {
  const request = event.request;
  if (request.method !== 'GET') return;
  const url = new URL(request.url);
  if (url.origin !== self.location.origin || url.pathname.startsWith('/api')) return;
  if (request.mode === 'navigate') {
    event.respondWith(navigate(request, url));
    return;
  }
  // Only respond from our own version. In particular, don't cache arbitrary
  // same-origin requests, API responses or assets from an incoming release.
  const path = url.pathname + url.search;
  if (CORE.some(([corePath]) => corePath === path) || EXTRAS.includes(path)) {
    event.respondWith(caches.match(request, { cacheName: CACHE })
      .then(cached => cached || fetch(request)));
  }
});
