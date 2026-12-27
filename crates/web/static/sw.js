/* Only the app shell lives here. Downloads stay in IndexedDB across updates. */
const CACHE = 'nypm4tidal-shell-__BUILD_VERSION__';
const ENTRY = '/nypm4tidal.js?v=__BUILD_VERSION__';
const CORE = [
  '/',
  '/styles.css?v=__BUILD_VERSION__',
  ENTRY,
  '/nypm4tidal_bg.wasm?v=__BUILD_VERSION__',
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
  // A broken update must NOT activate and delete the last working shell.
  // Refresh even immutable URLs in case a proxy served stale entry points.
  await cache.addAll(CORE.map(path => new Request(path, { cache: 'reload' })));
  const index = await cache.match('/');
  if (!(await index.text()).includes(ENTRY)) {
    throw new Error('Offline shell version mismatch');
  }
  // A missing icon or font must not block the player.
  await Promise.allSettled(EXTRAS.map(path => cache.add(path)));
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
  if (CORE.includes(path) || EXTRAS.includes(path)) {
    event.respondWith(caches.match(request, { cacheName: CACHE })
      .then(cached => cached || fetch(request)));
  }
});
