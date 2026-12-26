// Run via chrome99-e2e.js. Fixtures live only inside the disposable CDP target.
module.exports = async function ({ mode, send, evaluate, goto, sleep, expect }) {
  const wait = async (condition, label, timeout = 8000) => {
    const until = Date.now() + timeout;
    while (Date.now() < until) {
      if (await evaluate(condition)) return expect(true, label);
      await sleep(100);
    }
    throw new Error('Timed out: ' + label);
  };

  if (mode === 'account') {
    await goto('/daily', 1000);
    await wait("document.querySelector('.daily-page .track, .daily-page .empty-card') != null", 'daily result rendered', 30000);
    await goto('/library', 1000);
    await wait("!!document.querySelector('.library-page .tabs')", 'account library rendered', 30000);
    const hasPlaylists = await evaluate("fetch('/api/user/playlists?limit=1').then(r=>r.json()).then(p=>p.total>0)");
    if (hasPlaylists) await wait("!!document.querySelector('.library-page .cover-row .item')", 'library playlists rendered', 30000);
    await goto('/', 1000);
    await wait("!!document.querySelector('.fm img.cover')", 'personal FM metadata rendered', 30000);
    return;
  }

  await send('Page.addScriptToEvaluateOnNewDocument', {
    source: '(' + installFixtures.toString() + ')()',
  });

  await checkArtwork({ send, evaluate, goto, expect, wait });

  await goto('/daily?case=empty', 700);
  await wait("window.release && !!document.querySelector('.daily-page .page-loading')", 'daily loading indicator');
  await evaluate('release()');
  await wait("!!document.querySelector('.daily-page .empty-card')", 'daily empty state');
  const requests = await evaluate('mixRequests');
  await sleep(400);
  expect((await evaluate('mixRequests')) === requests, 'empty mix does not trigger a request loop');
  await goto('/daily?case=error', 700);
  await wait("document.querySelector('.daily-page .error-box')?.textContent.includes('test-error')", 'daily failure message');

  await goto('/?case=missing', 700);
  await wait("mixItems === 2 && !!document.querySelector('.fm .cover')", 'FM skips a missing Mix and uses the next one');
  await goto('/library', 700);
  await wait("document.querySelectorAll('.library-page .cover-row .item').length === 2", 'library includes both playlist pages');
  for (const [tab, kind, selector] of [[1, 'album', '.cover-row .item'], [2, 'artist', '.cover-row .item'], [3, 'video', '.mv-row .mv']]) {
    await evaluate("document.querySelectorAll('.library-page .tab')[" + tab + "].click()");
    await wait("document.querySelectorAll('.library-page " + selector + "').length === 2", kind + ' pages rendered');
    expect(await evaluate("offsets." + kind + ".join(',') === '0,100'"), kind + ' consumes missing source items');
  }
  await goto('/playlist/favorite?case=liked', 700);
  const heart = ".playlist-info .buttons button:nth-child(2)";
  await wait("document.querySelector('" + heart + " use')?.getAttribute('href') === '#icon-heart-solid'", 'saved playlist uses collection IDs');
  await evaluate("document.querySelector('" + heart + "').click()");
  await wait("window.likeChange === 'kind=playlist&id=favorite&like=false' && document.querySelector('" + heart + " use')?.getAttribute('href') === '#icon-heart'", 'unsave updates the playlist heart');
  await goto('/settings?case=late', 700);
  await wait("!!window.release && !!document.querySelector('.settings-page .user button')", 'requests pending before logout');
  await evaluate("document.querySelector('.settings-page .user button').click()");
  await wait("window.signedOut && !!document.querySelector('.home .fm')", 'logout returned to home');
  await evaluate('release()');
  await sleep(500);
  expect(await evaluate("!document.querySelector('.fm .cover') && !mixItems"), 'late Mix results discarded after logout');

  await goto('/settings?case=switch', 700);
  await wait("mixRequests > 0 && !!document.querySelector('.settings-page .user button')", 'old account requests pending');
  await evaluate("document.querySelector('.settings-page .user button').click()");
  await wait("window.signedOut && !!document.querySelector('.fm .cover')", 'new account Mix rendered');
  await evaluate('release()');
  await sleep(500);
  expect(await evaluate("mixItems === 1 && !!document.querySelector('.fm .cover')"), 'old account Mix cannot overwrite the new one');

  await goto('/playlist/one-list', 700);
  const rows = "document.querySelectorAll('.page-playlist .track.playlist')";
  const more = "document.querySelector('.load-more button')";
  await wait(rows + '.length === 1 && !!' + more, 'mixed first page rendered');
  await evaluate(more + '.click()');
  await wait("offsets.playlist.join(',') === '100' && !" + more + '?.disabled && !!' + more, 'video-only page keeps load more');
  await evaluate(more + '.click()');
  await wait(rows + ".length === 3 && !" + more, 'last page includes the repeated track');
  expect(await evaluate("offsets.playlist.join(',') === '100,200'"), 'page offsets include all videos');
  const row = rows + '[1]';
  const menu = "Array.from(document.querySelectorAll('.menu .item'))";
  const action = label => menu + ".find(e => e.textContent === '" + label + "')";
  const context = async () => {
    await evaluate(row + ".dispatchEvent(new MouseEvent('contextmenu', {bubbles:true}))");
    await wait("!!document.querySelector('.menu .item')", 'context menu opened');
  };
  await context();
  await evaluate(action('从歌单中删除') + '.click()');
  await wait("window.removed === 'id=one-list&index=200&trackId=7'", 'deletion sends exact position and ID');
  await evaluate(row + ".dispatchEvent(new MouseEvent('dblclick', {bubbles:true}))");
  await wait("JSON.parse(localStorage.getItem('nypm4tidal.player'))?.index === 1", 'double click selects the second occurrence');
  await wait("document.querySelector('.player .play use')?.getAttribute('href')?.includes('pause')", 'browser plays local silent audio');
  await evaluate("document.querySelector('.player [title=\"随机播放\"]').click()");
  await wait("JSON.parse(localStorage.getItem('nypm4tidal.player')).shuffled_list.slice().sort().join(',') === '7,7,9'", 'shuffle preserves repeats');
  await context();
  await evaluate(action('下载') + '.click()');
  await wait("!!document.querySelector('.player [title^=\"已下载\"]')", 'local test audio saved in IndexedDB');
  await goto('/downloads?case=offline', 850);
  await wait("!!document.querySelector('.downloads-page .downloads-toolbar .blue')", 'download page ready');
  await send('Network.enable');
  await send('Network.emulateNetworkConditions', { offline: true, latency: 0, downloadThroughput: 0, uploadThroughput: 0 });
  await evaluate("document.querySelector('.downloads-page .downloads-toolbar .blue').click()");
  await wait("document.querySelector('.player .play use')?.getAttribute('href')?.includes('pause')", 'offline playback starts from IndexedDB');
  expect(await evaluate('!playbackRequests'), 'offline playback uses no playback API');
};

async function checkArtwork({ send, evaluate, goto, expect, wait }) {
  const theme = value => send('Emulation.setEmulatedMedia', {
    features: [{ name: 'prefers-color-scheme', value }],
  });
  await send('Network.enable');
  await send('Network.setBlockedURLs', { urls: ['*resources.tidal.com/images/*'] });
  await send('Emulation.setDeviceMetricsOverride', { width: 800, height: 720, deviceScaleFactor: 1, mobile: false });
  await theme('dark');
  await goto('/?case=artwork', 700);
  await wait("!!document.querySelector('.home .cover-row img') && imageErrors.length > 0", 'artwork fixture rendered');
  await evaluate("document.querySelector('.daily-recommend-card').scrollIntoView({block:'center'})");
  await wait("document.querySelector('.daily-recommend-card img').naturalWidth > 0", 'daily cover decoded');
  await wait("[...document.querySelectorAll('.cover-row img')].every(i => i.complete && i.naturalWidth)", 'all artwork retries settled');
  expect(await evaluate(`(() => {
    const ids = Array.from(document.querySelectorAll('.artist-row .item .title a'), a => a.pathname);
    return ids.sort().join(',') === '/artist/1,/artist/2';
  })()`), 'top albums and tracks supply distinct artists when the dedicated list is absent');
  expect(await evaluate("imageErrors.some(u => u.endsWith('/test/artist/750x750.jpg'))"),
    'a later credit can supply a missing portrait for the same artist');
  expect(await evaluate(`(() => {
    const covers = [...document.querySelectorAll('.cover-row .cover img')];
    return covers.length > 0 && covers.every(i => i.nextElementSibling.style.backgroundImage.includes(i.currentSrc) && i.src.endsWith(
      i.closest('.artist') ? '/img/default-avatar.svg' : '/img/default-cover.svg'));
  })()`), 'failed artwork uses local placeholders');
  expect(await evaluate(`imageErrors.filter(u => u.includes('/test/cover/')).map(u => u.split('/').pop()).join(',') === '640x640.jpg,320x320.jpg'`),
    'a failed cover retries one smaller image and stops');
  expect(await evaluate(`[...document.querySelectorAll('.cover-row .cover-container')].every(c => {
    const img = c.querySelector('img'), mask = c.firstElementChild;
    const a = img.getBoundingClientRect(), b = mask.getBoundingClientRect();
    return ['left','top','right','bottom'].every(k => a[k] === b[k]) &&
      getComputedStyle(mask).borderRadius === getComputedStyle(img).borderRadius &&
      getComputedStyle(mask).backgroundColor === 'rgba(0, 0, 0, 0.38)';
  })`), 'dark overlays fit the complete rounded or circular artwork');
  expect(await evaluate(`(() => {
    const card = document.querySelector('.daily-recommend-card'), img = card.querySelector('img');
    const animation = img.getAnimations()[0];
    animation.pause();
    animation.currentTime = animation.effect.getTiming().duration;
    return img.getBoundingClientRect().bottom >= card.getBoundingClientRect().bottom;
  })()`), 'daily image covers the bottom of a narrow card at the end of its animation');
  await theme('light');
  await wait("document.body.dataset.theme === 'light'", 'system appearance change applied');
  expect(await evaluate(`document.body.dataset.theme === 'light' && document.documentElement.dataset.theme === 'light' &&
    getComputedStyle(document.querySelector('.cover-row .cover-container').firstElementChild).backgroundColor === 'rgba(0, 0, 0, 0)'`),
    'automatic appearance follows system changes without reloading');
  await send('Emulation.clearDeviceMetricsOverride');
  await send('Emulation.setEmulatedMedia', { features: [] });
  await send('Network.setBlockedURLs', { urls: [] });
}

function installFixtures() {
  const test = new URL(location.href).searchParams.get('case');
  if (test === 'artwork') {
    window.imageErrors = [];
    document.addEventListener('error', e => {
      if (e.target instanceof HTMLImageElement) imageErrors.push(e.target.src);
    }, true);
  }
  const native = window.fetch.bind(window);
  const result = (data, status = 200) => new Response(JSON.stringify(data), { status });
  const user = { id: 8, nickname: 'Test' };
  const track = (id, index) => ({ id, index, title: 'Test ' + id, duration: 10, streamReady: true, allowStreaming: true });
  const playlist = (id, title) => ({ id, title, creator: user, public: true });
  window.offsets = { album: [], artist: [], video: [], playlist: [] };
  window.mixRequests = window.mixItems = window.playbackRequests = 0;
  window.confirm = () => true;
  const pending = new Promise(resolve => { window.release = resolve; });
  window.fetch = async (input, options) => {
    const url = new URL(typeof input === 'string' ? input : input.url, location.href);
    const path = url.pathname;
    if (!path.startsWith('/api/')) return native(input, options);
    const offset = Number(url.searchParams.get('offset'));
    const kind = url.searchParams.get('kind');
    const page = (items, limit, total, loadedItems) => result({ items, limit, total, loadedItems, offset });
    switch (path) {
      case '/api/account':
        return result(test === 'offline' ? {} : { loggedIn: true, canPlay: true, user, logins: ['device'] });
      case '/api/auth/logout':
        window.signedOut = true;
        if (test === 'switch') return result({ loggedIn: true, user: { id: 9, nickname: 'New' }, logins: ['hires'] });
        return result({ loggedIn: false, logins: [] });
      case '/api/liked/ids': return result({ tracks: [], playlists: test === 'liked' ? ['favorite'] : [] });
      case '/api/like':
        window.likeChange = await input.text();
        return result(null);
      case '/api/explore/links': return result([]);
      case '/api/page': {
        if (test !== 'artwork') return result({ modules: [], title: 'Home' });
        const artist = { id: 1, name: 'One', picture: 'test/artist' };
        const modules = url.searchParams.get('name') === 'pages/home'
          ? [{ kind: 'PLAYLIST_LIST', title: 'From our editors', total: 1,
              items: [{ playlist: { ...playlist('art', 'Art'), cover: 'test/cover' } }] }]
          : [{ kind: 'TRACK_LIST', title: 'Tracks', total: 1, items: [
               { track: { ...track(5), artists: [{ id: 1, name: 'One' }] } },
             ] },
             { kind: 'ALBUM_LIST', title: 'Albums', total: 1, items: [
               { album: { id: 7, title: 'Album', artists: [artist, { id: 2, name: 'Two' }] } },
             ] }];
        return result({ modules, title: 'Home' });
      }
      case '/api/mixes':
        window.mixRequests++;
        if (test === 'switch') {
          if (window.signedOut) return result([playlist('new-user', 'New')]);
          await pending;
          return result([playlist('old-user', 'Old')]);
        }
        if (test === 'missing') return result([playlist('mix-one', 'Test 1'), playlist('mix-two', 'Test 2')]);
        if (test === 'error') return result({ message: 'test-error' }, 503);
        if (test === 'empty' || test === 'late') await pending;
        return result(test === 'late' ? [playlist('daily-mix', 'My Daily Discovery')] : []);
      case '/api/mix/items':
        window.mixItems++;
        if (test === 'missing' && window.mixItems === 1) return result({ message: 'gone' }, 404);
        return page([{ track: track(7) }], 1, 1, 1);
      case '/api/liked':
        offsets[kind].push(offset);
        return page([{ [kind]: { id: 1 + offset, title: kind, name: kind } }], 100, 101, offset ? 1 : 100);
      case '/api/user/playlists':
        return page([playlist('playlist-' + offset, 'Test')], 50, 51, offset ? 1 : 50);
      case '/api/playlist':
        if (test === 'liked') return result({ id: 'favorite', title: 'Saved', creator: { id: 2 } });
        return result({ ...playlist('one-list', 'Mixed'), loadedItems: 100, total: 202, tracks: [track(7, 4)] });
      case '/api/playlist/items':
        offsets.playlist.push(offset);
        return page(offset === 100 ? Array.from({ length: 100 }, (_, id) => ({ video: { id } })) :
          [{ track: track(7, 200) }, { track: track(9, 201) }], 100, 202, offset === 100 ? 100 : 2);
      case '/api/playlist/tracks/remove':
        window.removed = await input.text();
        return result({ message: 'conflict' }, 409);
      case '/api/tracks': return result([track(7)]);
      case '/api/track': return result(track(7));
      case '/api/lyric': return result({ lrc: { lyric: '[00:00.00]Test' } });
      case '/api/playback': {
        window.playbackRequests++;
        if (test === 'offline') throw new Error('offline');
        // Ten seconds of unsigned 8-bit PCM silence. No remote media.
        const bytes = new Uint8Array(80044).fill(128);
        bytes.set([82,73,70,70,164,56,1,0,87,65,86,69,102,109,116,32,16,0,0,0,1,0,1,0,
          64,31,0,0,64,31,0,0,1,0,8,0,100,97,116,97,128,56,1,0]);
        return result({ kind: 'file', audioQuality: 'LOW', mime: 'audio/wav', codecs: '',
          url: URL.createObjectURL(new Blob([bytes], { type: 'audio/wav' })) });
      }
      default: return result({}, 404);
    }
  };
}
