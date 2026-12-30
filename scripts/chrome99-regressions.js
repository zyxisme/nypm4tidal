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

  if (mode === 'settings') {
    // Only run against a disposable, empty --data-dir. All TIDAL calls stay stubbed.
    await goto('/settings?case=preferences', 700);
    const read = "fetch('/api/settings').then(r=>r.json())";
    const initial = await evaluate(read);
    if (initial.initialized !== false) throw new Error('settings test needs an empty test instance');
    expect(await evaluate('settingsWrites === 0'), 'opening the app does not write defaults');
    const cacheKey = 'nypm4tidal.settings.cache.v1';
    const cached = `JSON.parse(localStorage.getItem('${cacheKey}'))`;
    await wait(`${cached}?.appearance === 'auto' && !('player' in ${cached})`, 'server preferences cached without player data');
    await evaluate(`localStorage.setItem('${cacheKey}', JSON.stringify({appearance:'dark', volume:2}))`);
    await evaluate(`localStorage.setItem('nypm4tidal.settings', JSON.stringify({
      themeColor:'ocean', lang:'tr', lyricsBackground:'blur', musicQuality:'hires', volume:1,
      downloadQuality:'obsolete', retiredOption:true, showLyricsTranslation:false, lyricSource:'qq'
    }));
    localStorage.setItem('nypm4tidal.player', JSON.stringify({
      current:{id:7,title:'Test 7',duration:10}, list:[7,7,9], index:1, repeat_mode:'One',
      playing:true, loading:true, volume:0.35, time:3.5, duration:10
    }));
    localStorage.setItem('other.app','untouched')`);
    await goto('/settings?case=unavailable', 700);
    await wait("!!document.querySelector('.settings-page') && settingsWrites === 0 && !!localStorage.getItem('nypm4tidal.player')", 'failed settings read preserves legacy data without saving defaults');
    expect(await evaluate("document.querySelector('.settings-page option[value=auto]').selected"), 'invalid cached preferences fall back to defaults');
    await goto('/settings?case=preferences', 700);
    const clean = "!localStorage.getItem('nypm4tidal.settings') && !localStorage.getItem('nypm4tidal.player')";
    await wait(clean + " && localStorage.getItem('other.app') === 'untouched'", 'one-time migration removes only legacy keys');
    expect(await evaluate(read + ".then(({settings:s})=>s.lang==='tr' && s.downloadConcurrency===3 && s.downloadQuality==='high' && !('retiredOption' in s))"), 'invalid legacy fields do not discard other preferences');
    expect(await evaluate("document.querySelector('#show-lyrics-translation')?.checked === false && document.querySelector('#show-lyrics-romaji')?.checked === true"), 'legacy translation choice and default romaji switch');
    const volume = "document.querySelector('.player .volume-slider')";
    await wait(volume + "?.value === '0.35' && document.querySelector('.player .play use')?.getAttribute('href') === '#icon-play'", 'restored queue is paused with its real volume');
    const select = (option, value) => evaluate(`(() => {
      const el = document.querySelector('.settings-page option[value="${option}"]').parentElement;
      el.value = '${value}';
      el.dispatchEvent(new Event('change',{bubbles:true}));
    })()`);
    await select('dark', 'dark');
    await select('dynamic', 'dynamic');
    expect(await evaluate(priorityOrder + " === 'qq,tidal,netease,lrclib'"), 'legacy source moves to the front');
    await moveFirst(evaluate, 'netease');
    expect(await evaluate(priorityOrder + " === 'netease,qq,tidal,lrclib'"), 'raise a source without dropping others');
    await evaluate("document.querySelector('.lyric-priority .move-down').click()");
    expect(await evaluate(priorityOrder + " === 'qq,netease,tidal,lrclib'"), 'lower a source');
    await moveFirst(evaluate, 'netease');
    await select('36', '36');
    await evaluate(`(() => {
      const download = [...document.querySelectorAll('.settings-page select')].filter(el => el.querySelector('option[value=lossless]'))[1];
      download.value = 'lossless';
      download.dispatchEvent(new Event('change',{bubbles:true}));
      const limit = document.querySelector('#download-concurrency');
      limit.value = '2';
      limit.dispatchEvent(new Event('change', { bubbles: true }));
      document.querySelectorAll('.settings-page input[type=checkbox]').forEach(el=>el.click());
    })()`);
    await evaluate(`(() => {
      const el = ${volume};
      el.value = '0.47';
      el.dispatchEvent(new Event('input',{bubbles:true}));
    })()`);
    await evaluate("document.querySelector('.player [title=静音]').click()");
    await evaluate("document.querySelector('.player .expand-player').click()");
    await wait(lyricSwitch(), 'the only visibility switch is beside the playback buttons');
    await evaluate("document.querySelector('.toggle-lyrics').click()");
    await wait("!!document.querySelector('.lyrics-page.cover-only')", 'hide lyrics before reload');
    await evaluate("document.querySelector('.lyrics-page .close-button button').click()");
    await wait(read + ".then(({settings:s})=>!s.showLyrics && s.lyricSourcePriority.join() === 'netease,qq,tidal,lrclib')",
      'visibility and full priority order persist together');
    await wait(read + ".then(({settings:s,player:p})=>s.downloadConcurrency===2 && s.appearance==='dark' && s.lyricsBackground==='dynamic' && s.volume===0 && s.volumeBeforeMute===0.47 && p.index===1 && p.time===3.5)", 'server retains rapid edits and migrated progress');
    await evaluate("localStorage.setItem('nypm4tidal.settings', JSON.stringify({appearance:'light'}))");
    await goto('/settings?case=preferences', 700);
    await wait(clean + " && settingsWrites === 0 && document.body.dataset.theme === 'dark'", 'stale settings cannot overwrite the server');
    await evaluate("localStorage.clear()");
    await goto('/settings?case=preferences', 700);
    await wait(`document.querySelector('.settings-page option[value=dynamic]')?.selected &&
      document.querySelector('.settings-page option[value=ocean]')?.selected &&
      document.querySelector('.settings-page option[value=tr]')?.selected &&
      ${volume}?.value === '0'`, 'empty browser restores appearance, language, lyrics and mute');
    expect(await evaluate(`${priorityOrder} === 'netease,qq,tidal,lrclib' &&
      [...document.querySelectorAll('.settings-page select')].map(e=>e.value).join() === 'tr,dark,ocean,hires,browser,dynamic,36,lossless,2' &&
      !document.querySelector('#show-lyrics, .settings-page .toggle-lyrics, .settings-page .lyric-source') &&
      document.querySelector('#show-lyrics-translation')?.checked && !document.querySelector('#show-lyrics-romaji')?.checked &&
      [...document.querySelectorAll('.settings-page input[type=checkbox]:not(#show-lyrics-translation):not(#show-lyrics-romaji)')].map(e=>Number(e.checked)).join() === '1,1,1,1,0'`), 'all settings controls match their saved values');
    await evaluate("document.querySelector('.player .expand-player').click()");
    await wait("!!document.querySelector('.lyrics-page.cover-only') && !window.lyricRequests", 'hidden lyrics skip lookup even with a restored paused track');
    await evaluate("document.querySelector('.lyrics-page .toggle-lyrics').click()");
    await wait("document.querySelector('#lyric-line-0')?.textContent.includes('时钟') && !document.querySelector('#lyric-line-0 .romaji') && !playbackRequests", 'show lyrics on paused track using restored source and switches');
    await evaluate("document.querySelector('.lyrics-page .close-button button').click()");
    await evaluate("document.querySelector('.player [title=静音]').click()");
    await wait(volume + "?.value === '0.47'", 'unmute recovers the saved volume');
    await evaluate("document.querySelector('.player .play').click()");
    await wait("document.querySelector('.player .play use')?.getAttribute('href') === '#icon-pause' && +document.querySelector('.player .progress-bar input').value > 3.8", 'resume advances beyond the restored position', 2500);
    await evaluate("document.querySelector('.player .play').click()");
    await wait(read + ".then(({settings:s,player:p})=>s.volume===0.47 && p.time>3.5 && p.time<10)", 'pause saves progress');
    await goto('/explore?case=preferences', 700);
    await evaluate("document.querySelector('.explore-page .more').click()");
    await evaluate("document.querySelectorAll('.explore-page .cats span')[1].click()");
    await wait(read + ".then(({settings:s})=>s.enabledPlaylistCategories.join()==='pages/home')", 'explore category edits reach the server');
    await goto('/library?case=preferences', 700);
    await evaluate("document.querySelector('.tab.dropdown .icon').click()");
    await evaluate("document.querySelectorAll('.library-page .menu .item')[1].click()");
    await wait(read + ".then(({settings:s})=>s.playlistFilter==='mine')", 'library filter saved');
    await goto('/downloads?case=preferences', 700);
    await evaluate(`(() => {
      const el = document.querySelector('.download-sort select');
      el.value = '专辑名';
      el.dispatchEvent(new Event('change',{bubbles:true}));
    })()`);
    await wait(read + ".then(({settings:s})=>s.downloadSort==='album' && s.downloadAscending)", 'download sorting saved');
    await goto('/downloads?case=preferences', 700);
    await wait("document.querySelector('.download-sort select')?.value==='专辑名' && document.querySelector('.download-sort button')?.textContent==='↑'", 'download order restored');
    await goto('/settings?case=preferences', 700);
    await evaluate('window.failNextSave = true');
    await select('light', 'light');
    await wait("settingsWrites === 1 && document.body.dataset.theme === 'light'", 'local edits still work during a write failure');
    await select('forest', 'forest');
    await wait(read + ".then(({settings:s})=>s.appearance==='light' && s.themeColor==='forest' && s.musicQuality==='hires')", 'retry combines pending edits after temporary failure');

    const textMode = (paper, ink) => `(() => {
      const style = getComputedStyle(document.body);
      return style.backgroundColor === '${paper}' && style.color === '${ink}' &&
        !document.querySelector('#app img[src], #app svg, video, .nyancat, .lyrics-background, .gradient-background') &&
        [...document.querySelectorAll('#app img, .graphics-only, .shadow')].every(el => !el.getClientRects().length) &&
        [...document.querySelectorAll('#app *')].every(el => getComputedStyle(el).backgroundImage === 'none');
    })()`;
    const white = 'rgb(255, 255, 255)', black = 'rgb(0, 0, 0)';
    await select('dark', 'text-light');
    await wait(textMode(white, black), 'text-only light removes artwork, animated progress and lyrics backgrounds');
    expect(await evaluate("document.querySelector('.player .play').innerText === '播放' && document.querySelector('nav .account-menu').innerText === '菜单'"), 'player and account controls have readable labels');
    await evaluate("document.querySelector('.player .expand-player').click()");
    await wait("document.querySelector('#lyric-line-0')?.textContent.includes('时钟') && " + textMode(white, black), 'lyrics remain readable without the cover');
    await wait(lyricSwitch(), 'the switch is reachable in text-only mode');
    await evaluate("document.querySelector('.lyrics-page .close-button button').click()");
    await select('dark', 'text-dark');
    await wait(read + ".then(({settings:s})=>s.appearance==='text-dark' && s.themeColor==='forest' && s.lyricsBackground==='dynamic' && s.nyancatStyle)", 'text appearance saves without overwriting graphics preferences');
    await goto('/library?case=preferences', 700);
    await wait("document.querySelector('.cover-row .play-button')?.innerText === '播放' && " + textMode(black, white), 'text-only dark persists across reload with playable library entries');
    await goto('/login/device?case=preferences', 700);
    await wait("document.querySelector('.qr-code-info')?.innerText.includes('TEST-CODE') && !!document.querySelector('.section-2 a') && " + textMode(black, white), 'device login provides a link and code instead of a QR image');
    await goto('/mv/1?case=preferences', 700);
    await wait("document.querySelector('.mv-page')?.innerText.includes('纯文字模式') && !window.videoRequested && " + textMode(black, white), 'text mode does not load video or poster');
    await evaluate("document.querySelector('nav .account-menu').click()");
    await wait("document.querySelector('.menu .item')?.innerText === '设置'", 'text menu still opens settings');
    await evaluate("document.querySelector('.menu .item').click()");
    await wait("!!document.querySelector('.settings-page')", 'can leave text mode through the account menu');
    await select('dark', 'light');
    await wait("!!document.querySelector('nav img.avatar[src]') && !!document.querySelector('.player .play svg') && !!document.querySelector('.nyancat') && !!document.querySelector('.dynamic-background')", 'switching back restores images, icons and graphics preferences');
    expect(await evaluate(clean), 'legacy storage keys stay removed');
    await wait(read + ".then(s => s.settings.appearance === 'light')", 'last online edit saved');

    // A settings patch must refresh unrelated fields changed by another client.
    const preferred = await evaluate(read + '.then(s => s.settings.cacheEnabled)');
    await evaluate(`fetch('/api/settings', {
      method: 'POST', headers: {'x-nypm4tidal': '1'},
      body: new URLSearchParams({settings: JSON.stringify({cacheEnabled: ${!preferred}})})
    }).then(r => r.json())`);
    await select('light', 'dark');
    await wait(`${cached}?.appearance === 'dark' && ${cached}.cacheEnabled === ${!preferred}`,
      'save response refreshes merged server preferences');

    // Losing contact with just the server need not fire a browser offline event.
    await evaluate('window.disconnectNextSave = true');
    await select('dark', 'light');
    await wait(`${cached}?.appearance === 'light' && !window.disconnectNextSave`, 'disconnected edits cached locally');
    await wait(`document.body.dataset.theme === 'dark' && ${cached}?.appearance === 'dark'`,
      'transport failure recovers with server preferences instead of replaying local edits');

    await wait('!!navigator.serviceWorker.controller', 'settings page controlled before going offline');
    await send('Network.enable');
    const network = offline => send('Network.emulateNetworkConditions', {
      offline, latency: 0, downloadThroughput: -1, uploadThroughput: -1,
    });
    await network(true);
    await goto('/settings?case=preferences', 850);
    const theme = value => `document.querySelector('.settings-page option[value="${value}"]')?.selected &&
      document.body.dataset.theme === '${value}' && ${cached}?.appearance === '${value}'`;
    await wait(priorityOrder + " === 'netease,qq,tidal,lrclib'", 'offline settings restore the full source order');
    await wait(theme('dark'), 'offline startup restores the cached theme');
    await select('dark', 'light');
    await wait(theme('light') + ' && settingsWrites === 0', 'offline change updates only local preferences');
    await goto('/settings?case=preferences', 850);
    await wait(theme('light'), 'offline edits survive a reload');
    await network(false);
    await wait(theme('dark') + ' && settingsWrites === 0', 'reconnect replaces local edits without a write');
    expect(await evaluate(read + ".then(s => s.settings.appearance === 'dark')"), 'server preferences remain authoritative');
    return;
  }

  await checkPlaybackTarget({ evaluate, goto, wait, expect });
  await checkParallelDownloads({ send, evaluate, goto, wait, expect, sleep });
  await checkArtwork({ send, evaluate, goto, expect, wait });
  await checkSearch({ send, evaluate, goto, wait, sleep, expect });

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
  for (const width of [768, 701, 700, 375, 320]) {
    await viewport(send, width);
    expect(await evaluate(`(() => {
      const card = document.querySelector('.fm');
      card.scrollIntoView({ block: 'center' });
      const bounds = card.getBoundingClientRect(), buttons = card.querySelectorAll('button');
      return buttons.length === 3 && [...buttons].every(button => {
        const b = button.getBoundingClientRect();
        return b.left >= bounds.left && b.right <= bounds.right && b.bottom <= bounds.bottom &&
          button.contains(document.elementFromPoint(b.x + b.width / 2, b.y + b.height / 2));
      });
    })()`), 'FM controls fit and remain clickable at ' + width);
  }
  await send('Emulation.clearDeviceMetricsOverride');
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
  expect(await evaluate(rows + "[0].querySelector('.quality-badge')?.textContent === 'Hi-Res Lossless'"),
    'catalog tier is shown without inventing bit depth or sample rate');
  await evaluate(more + '.click()');
  await wait("offsets.playlist.join(',') === '100' && !" + more + '?.disabled && !!' + more, 'video-only page keeps load more');
  await evaluate(more + '.click()');
  await wait(rows + ".length === 3 && !" + more, 'last page includes the repeated track');
  expect(await evaluate("offsets.playlist.join(',') === '100,200'"), 'page offsets include all videos');
  const row = rows + '[1]';
  const menu = "Array.from(document.querySelectorAll('.menu .item'))";
  const action = label => menu + ".find(e => e.textContent === '" + label + "')";
  const context = async (target = row) => {
    await evaluate(target + ".dispatchEvent(new MouseEvent('contextmenu', {bubbles:true}))");
    await wait("!!document.querySelector('.menu .item')", 'context menu opened');
  };
  await context();
  await evaluate(action('从歌单中删除') + '.click()');
  await wait("window.removed === 'id=one-list&index=200&trackId=7'", 'deletion sends exact position and ID');
  await evaluate(row + ".dispatchEvent(new MouseEvent('dblclick', {bubbles:true}))");
  await wait("savedPlayer?.index === 1", 'double click selects the second occurrence');
  await wait("document.querySelector('.player .play use')?.getAttribute('href')?.includes('pause')", 'browser plays local silent audio');
  const actualQuality = "document.querySelector('.player .quality-badge')?.textContent === 'Lossless · 8 bit · 8 kHz'";
  await wait(actualQuality, 'player shows the resolved stream rather than the catalog tier');
  for (const width of [768, 600, 375, 320]) {
    await viewport(send, width);
    const fit = await evaluate(`(() => {
      const main = document.querySelector('main');
      const controls = document.querySelectorAll('nav a, nav button, nav input, nav img, .player img, .player button, .player .volume-slider');
      const bad = [...controls].map(el => {
        const r = el.getBoundingClientRect();
        return { label: el.title || el.getAttribute('href') || el.className || el.tagName, x: Math.round(r.x),
          y: Math.round(r.y), right: Math.round(r.right), bottom: Math.round(r.bottom), width: Math.round(r.width),
          clickable: el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)),
          top: document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)?.className || '' };
      }).filter(e => e.width > 0 && (e.x < 0 || e.right > innerWidth || !e.clickable));
      return { ok: main.scrollWidth === main.clientWidth && document.querySelector('.player .track-info').offsetWidth > 0 && bad.length === 0, bad };
    })()`);
    if (!fit.ok) console.log('layout failure ' + width, JSON.stringify(await evaluate(`(() => ({
      bad: ${JSON.stringify(fit.bad)},
      nav: [...document.querySelectorAll('nav > *')].map(e => {
        const r = e.getBoundingClientRect(), s = getComputedStyle(e);
        return { class: e.className, x: Math.round(r.x), width: Math.round(r.width), right: Math.round(r.right),
          flex: s.flex, overflow: s.overflow };
      }),
      links: [...document.querySelectorAll('nav a')].map(e => {
        const r = e.getBoundingClientRect();
        return { href: e.getAttribute('href'), x: Math.round(r.x), width: Math.round(r.width) };
      })
    }))()`)));
    expect(fit.ok, 'navigation, playlist and player controls fit and remain clickable at ' + width);
  }
  await send('Emulation.clearDeviceMetricsOverride');
  await evaluate("window.lyricScenario = 'missing-first'; document.querySelector('.player .expand-player').click()");
  const first = "document.querySelector('.lyrics-page:not(.lyrics-hidden) #lyric-line-0')";
  await wait(first + "?.textContent.includes('時計')", 'open lyrics from player');
  await wait(first + "?.textContent.includes('时钟') && " + first + ".textContent.includes('tokei')", 'translation and reading match their timestamps, including reordered lines');
  expect(await evaluate("lyricSources.join() === 'tidal,netease'"), 'stop at the first provider with usable lyrics');
  await wait(lyricSwitch(), 'only the inline lyrics switch remains');
  const centered = `(() => {
    const box = document.querySelector('#lyrics-container').getBoundingClientRect();
    const line = document.querySelector('#lyrics-container .highlight')?.getBoundingClientRect();
    return line && Math.abs(line.y + line.height / 2 - box.y - box.height / 2) < 2;
  })()`;
  await evaluate("window.progressInput = document.querySelector('.lyrics-slider')");
  await wait(centered, 'active lyric centered within its own scroll area');
  const reopenLyrics = async () => {
    await evaluate("document.querySelector('.lyrics-page .close-button button').click()");
    await wait("document.querySelector('.lyrics-page.lyrics-hidden')?.getBoundingClientRect().top >= innerHeight - 1", 'lyrics page fully closed');
    await evaluate("document.querySelector('.player .expand-player').click()");
    await wait("Math.abs(document.querySelector('.lyrics-page').getBoundingClientRect().top) < 1", 'lyrics page fully reopened');
  };
  const visibleLine = `(() => {
    const line = document.querySelector('#lyrics-container .highlight .content, #lyrics-container .untimed .content');
    if (!line?.textContent.trim()) return false;
    const r = line.getBoundingClientRect();
    return line.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
  })()`;
  await reopenLyrics();
  await wait(visibleLine + ' && ' + centered, 'same track reopens with a visible centered lyric');
  expect(await evaluate('lyricRequests === 2'), 'successful result reused on reopen');
  for (const width of [768, 320]) {
    await viewport(send, width);
    await wait(lyricSwitch(), 'media controls and switch are clickable at ' + width);
  }
  await evaluate("document.querySelector('.lyrics-page .toggle-lyrics')?.click()");
  await wait("document.querySelector('.lyrics-page .right-side').offsetWidth === 0 && document.querySelector('.lyrics-page .left-side').offsetWidth > 0", 'hide lyrics to show cover and controls', 1500);
  expect(await evaluate(lyricSwitch()), 'can restore lyrics even when the lyric column is hidden');
  expect(await evaluate(`[...document.querySelectorAll('.lyrics-page .left-side img, .lyrics-page .left-side button')].every(el => {
    const r = el.getBoundingClientRect();
    return r.left >= 0 && r.right <= innerWidth && r.bottom <= innerHeight;
  })`), 'cover mode keeps artwork and controls on screen in portrait');
  await viewport(send, 768);
  await evaluate("document.querySelector('.lyrics-page .toggle-lyrics').click()");
  await wait("document.querySelector('.lyrics-page .right-side').offsetWidth > 0 && lyricRequests === 2", 'restore lyrics without losing data or fetching twice');
  await send('Emulation.clearDeviceMetricsOverride');
  const openLyricSettings = async () => {
    await evaluate("document.querySelector('.lyrics-page .close-button button').click()");
    await evaluate("if (location.pathname !== '/settings') { history.pushState(null, '', '/settings'); dispatchEvent(new PopStateEvent('popstate')); }");
    await wait("!!document.querySelector('.lyric-priority')", 'lyric preferences in settings');
  };
  const expand = () => evaluate("document.querySelector('.player .expand-player').click()");
  await openLyricSettings();
  await evaluate("document.querySelector('#show-lyrics-translation').click()");
  await expand();
  await wait("!" + first + ".textContent.includes('时钟') && " + first + ".textContent.includes('tokei')", 'hide translation independently');
  await openLyricSettings();
  await evaluate("document.querySelector('#show-lyrics-romaji').click()");
  await expand();
  await wait(first + ".textContent === '時計です'", 'original lyrics only');
  await wait(centered, 'active lyric re-centered after hiding translation and reading');
  expect(await evaluate("progressInput?.isConnected"), 'playback and lyric updates keep the seek slider mounted');
  expect(await evaluate('lyricRequests === 2'), 'display preferences do not re-fetch lyrics');
  await openLyricSettings();
  await evaluate("document.querySelector('#show-lyrics-translation').click(); document.querySelector('#show-lyrics-romaji').click()");
  await moveFirst(evaluate, 'qq');
  await evaluate("window.lyricScenario = ''; window.lyricSources = []");
  await expand();
  await wait("!!window.releaseLyrics", 'slow source request started');
  await openLyricSettings();
  await wait("window.pendingLyricSignal?.aborted", 'closing the page cancels pending failover');
  await moveFirst(evaluate, 'tidal');
  await expand();
  await wait(first + "?.textContent === 'Original only'", 'switch to TIDAL without stale translation or reading');
  await evaluate("releaseLyrics()");
  await sleep(200);
  expect(await evaluate(first + "?.textContent === 'Original only'"), 'late provider response cannot overwrite current selection');
  expect(await evaluate("lyricSources.join() === 'qq,tidal'"), 'do not continue a stale chain or replace valid plain lyrics');
  await openLyricSettings();
  await moveFirst(evaluate, 'lrclib');
  await evaluate("window.lyricScenario = 'empty'; window.lyricSources = []");
  await expand();
  await wait("!!document.querySelector('.lyrics-page .lyrics-empty') && !" + first, 'a missing manual match never substitutes another provider');
  expect(await evaluate("lyricSources.join() === 'lrclib,tidal,qq,netease'"), 'empty responses exhaust providers once in order');
  await evaluate("window.lyricScenario = 'mixed'; window.lyricSources = []");
  await reopenLyrics();
  await wait(visibleLine, 'reopen retries after all sources were empty');
  expect(await evaluate("lyricSources.join() === 'lrclib,tidal,qq,netease'"), 'skip unavailable, invalid and failed providers');
  await evaluate("window.lyricScenario = ''");
  await wait(first + "?.textContent.includes('tokei') && playbackRequests === 1", 'changing lyrics provider leaves audio playing');
  await checkQueueEnd({ evaluate, wait, expect });
  await evaluate("document.querySelector('.lyrics-page .close-button button').click()");
  await wait("!!document.querySelector('.lyrics-page.lyrics-hidden')", 'close lyrics');
  await evaluate("document.querySelector('.player [title=\"随机播放\"]').click()");
  await wait("savedPlayer.shuffled_list.slice().sort().join(',') === '7,7,9'", 'shuffle preserves repeats');
  // Interrupt an actual download after the audio arrives, then abort another
  // transaction after its first successful request. Neither may leave a song.
  await evaluate("history.back()");
  await wait(rows + ".length > 0", 'return from settings to the playlist');
  const download = async () => {
    await context(rows + "[0]");
    await evaluate(action('下载') + '.click()');
  };
  const stores = '(' + downloadState.toString() + ')()';
  await evaluate('window.holdDownloadLyrics = true');
  await download();
  await wait('!!window.releaseDownloadLyrics', 'downloading side resources');
  await evaluate("document.querySelector('nav a[href=\"/downloads\"]').click()");
  await wait("!!document.querySelector('[title=取消下载]')", 'download is cancellable');
  await evaluate("document.querySelector('[title=取消下载]').click()");
  await wait("!document.querySelector('.download-task-row') && " + stores + ".then(s => s === '0,0,0,0')",
    'cancelled download leaves no task or file');
  expect(await evaluate('window.downloadLyricSignal?.aborted === true'), 'cancel stops pending lyric fetch without waiting for a response');
  await evaluate('releaseDownloadLyrics()');
  await goto('/playlist/one-list', 700);
  await wait(rows + '.length === 1', 'playlist ready to retry interrupted download');
  // Let a lyric request stay pending even after its signal fires. The audio
  // must still reach IndexedDB, where this first transaction will be aborted.
  await evaluate('window.holdDownloadLyrics = true');
  await evaluate('(' + abortNextPut.toString() + ")('audio')");
  await evaluate(rows + "[0].dispatchEvent(new MouseEvent('contextmenu', {bubbles:true}))");
  await wait('!!' + action('下载'), 'download action available after cancel');
  await evaluate(action('下载') + '.click()');
  await wait("window.didAbort && window.downloadLyricSignal?.aborted && " + stores + ".then(s => s === '0,0,0,1')", 'aborted commit is retryable, with no orphan download data', 15000);
  await goto('/downloads?view=songs&case=stream-first', 700);
  await wait("!!document.querySelector('.download-task-row.failed [title=重试]')", 'failed task survives reload');
  // A stuck album lookup must not discard lyrics that already arrived.
  await evaluate('window.holdDownloadAlbum = true');
  await evaluate("document.querySelector('[title=重试]').click()");
  await wait('window.downloadAlbumSignal && document.querySelector(".download-task-row .fill")?.style.width === "80%"',
    'audio is ready while optional album data is pending');
  await wait("document.querySelector('.track.downloads .download-meta')?.textContent.includes('Lossless · 8 bit · 8 kHz')",
    'retried download commits and shows stored resolution', 15000);
  expect(await evaluate('window.downloadAlbumSignal.aborted'), 'expired album request is aborted');
  await wait("(" + cachedLyric.toString() + ")(7).then(p => p?.lrc?.lyric?.includes('時計'))",
    'retried download commits lyrics to the local cache');
  await evaluate("document.querySelector('.track.downloads').dispatchEvent(new MouseEvent('contextmenu',{bubbles:true}))");
  await wait('!!' + action('播放'), 'download context action available with an empty queue');
  await evaluate(action('播放') + '.click()');
  await wait(actualQuality + " && +document.querySelector('.player .progress-bar input')?.value > 0",
    'right-click plays local quality and advances');
  expect(await evaluate('playbackRequests === 1'), 'only the retry requested playback, not the local selection');
  await evaluate('(' + seedDownloads.toString() + ')()');
  await wait("navigator.serviceWorker.controller && caches.match('/').then(Boolean)", 'offline app shell ready');
  await goto('/downloads?case=stream-first', 700);
  await wait("!!document.querySelector('.downloads-page .group-play')", 'downloads loaded with local preference disabled');
  await evaluate("document.querySelector('.downloads-toolbar .blue').click()");
  await wait("+document.querySelector('.player .progress-bar input')?.value > 0", 'explicit download playback advances even when streaming is preferred');
  expect(await evaluate("!playbackRequests"), 'explicit download playback never streams');
  await send('Network.enable');
  // HTTP cache hits must not hide a missing script or WASM in the worker.
  await send('Network.clearBrowserCache');
  await send('Network.emulateNetworkConditions', { offline: true, latency: 0, downloadThroughput: 0, uploadThroughput: 0 });
  await goto('/?case=offline', 850);
  await wait("location.pathname === '/downloads' && !!document.querySelector('.downloads-page .group-play')", 'offline PWA start opens the downloaded library');
  await goto('/downloads?case=offline', 850);
  await wait("document.querySelectorAll('.downloads-page .cover-row .item').length === 3", 'downloads open as albums, keeping same-title releases separate');
  expect(await evaluate("!navigator.onLine && !settingsWrites && !localStorage.getItem('nypm4tidal.player')"), 'offline launch does not persist defaults');
  await checkDownloads({ send, evaluate, wait, expect });
  await wait("document.querySelector('.player .play use')?.getAttribute('href')?.includes('pause')", 'offline playback starts from IndexedDB');
  expect(await evaluate('!playbackRequests'), 'offline playback uses no playback API');
  await evaluate("document.querySelector('.player .expand-player').click()");
  await wait(first + "?.textContent.includes('駅') && " + first + ".textContent.includes('车站') && " + first + ".textContent.includes('eki')", 'untimed lyrics with translation and reading work offline');
  expect(await evaluate("!document.querySelector('.lyrics-page .highlight')"), 'plain text has no invented playback time');
  await wait(`(() => {
    const art = document.querySelector('.lyrics-page .cover img');
    const layers = [...document.querySelectorAll('.lyrics-page .dynamic-background > div')];
    return art?.naturalWidth && art.currentSrc.startsWith('blob:') && layers.length === 2 &&
      layers.every(layer => {
        const style = getComputedStyle(layer);
        return style.backgroundImage.includes(art.currentSrc) && style.animationName === 'lyrics-rotate';
      });
  })()`, 'offline rotating layers use the decoded local cover');
  await reopenLyrics();
  await wait(visibleLine + ' && !lyricRequests', 'offline plain lyrics remain visible after reopening without network requests');
  await evaluate("document.querySelector('.lyrics-page .close-button button').click()");
  await evaluate("document.querySelector('.player [title=下一首]').click()");
  await wait("savedPlayer.current?.id === 10", 'offline queue advances before reopening saved lyrics');
  await evaluate("document.querySelector('.player [title=下一首]').click()");
  await evaluate("document.querySelector('.player .expand-player').click()");
  await wait("savedPlayer.current?.id === 7 && document.querySelector('#lyric-line-0')?.textContent.includes('时钟')", 'saved downloads retain extra lyrics after going offline');
  await openLyricSettings();
  await moveFirst(evaluate, 'tidal');
  await expand();
  await wait(first + "?.textContent === 'Original only' && !lyricRequests",
    'offline priority changes use the other saved version without a request');
};

async function checkPlaybackTarget({ evaluate, goto, wait, expect }) {
  await goto('/settings?case=proxy', 700);
  await wait("document.querySelector('.player .play') && document.querySelector('option[value=proxy]')", 'proxy settings ready');
  await evaluate(`(() => {
    const choose = (el, value) => {
      el.value = value;
      el.dispatchEvent(new Event('change', { bubbles:true }));
    };
    window.changeTarget = value => choose(document.querySelector('option[value=proxy]').parentElement, value);
    changeTarget('proxy');
    choose(document.querySelector('input[aria-label="LuCI 代理地址"]'), location.origin + '/proxy');
    document.querySelector('.player .play').click();
  })()`);
  expect(await evaluate("!playbackRequests && !proxyCalls.length"), 'no fallback without a control key');
  await evaluate(`(() => {
    const key = document.querySelector('input[aria-label="代理控制密钥"]');
    key.value = proxyKey;
    key.dispatchEvent(new Event('change', { bubbles:true }));
    document.querySelector('.player .play').click();
  })()`);
  await wait("proxyCalls.includes('play') && proxyCalls.includes('status') && document.querySelector('.player .play.active')", 'proxy plays and polls');
  expect(await evaluate("!playbackRequests && !JSON.stringify(localStorage).includes(proxyKey) && !keySaved"), 'proxy key stays in memory');
  await evaluate("document.querySelector('.player .play').click()");
  await wait("proxyCalls.includes('pause') && !document.querySelector('.player .play.active')", 'proxy pauses');
  await evaluate("document.querySelector('.player .play').click()");
  await wait("proxyCalls.includes('resume') && document.querySelector('.player .play.active')", 'proxy resumes');
  await evaluate("changeTarget('browser')");
  await wait("proxyCalls.includes('stop') && !document.querySelector('.player .play.active')", 'switching target stops proxy');
  await evaluate("document.querySelector('.player .play').click()");
  await wait("playbackRequests > 0", 'browser playback restored');
}

async function checkQueueEnd({ evaluate, wait, expect }) {
  // Seek close to the end, then let the browser deliver the real ended event.
  const finish = () => evaluate(`(async () => {
    const slider = document.querySelector('.player .progress-bar input');
    const controls = [...document.querySelectorAll('.player .controls *, .lyrics-slider')];
    slider.value = Number(slider.max) - 0.5;
    slider.dispatchEvent(new Event('input', { bubbles: true }));
    await new Promise(requestAnimationFrame);
    return controls.every(el => el.isConnected);
  })()`);
  const playing = "document.querySelector('.player .play.active')";
  const lastRequest = (await evaluate('playbackRequests')) + 1;
  await finish();
  await wait(`savedPlayer.index === savedPlayer.list.length - 1 && playbackRequests === ${lastRequest} && ${playing}
    && +document.querySelector('.lyrics-slider').value > 0`, 'queue advances to the last track');
  await evaluate(`window.lastSliders = [...document.querySelectorAll('.player .progress-bar input, .lyrics-slider')]`);
  expect(await finish(), 'progress changes do not rebuild playback controls');
  await wait(`!${playing} && +document.querySelector('.lyrics-slider').value === +document.querySelector('.lyrics-slider').max`,
    'non-repeating queue stops at the end');
  expect(await evaluate(`lastSliders.length === 2 && lastSliders.every(s => s.isConnected && +s.value === +s.max)`),
    'progress updates and stopping retain both player controls');
  expect(await evaluate(`!navigator.mediaSession || navigator.mediaSession.playbackState === 'paused'`),
    'system media controls stop with the queue');
  expect(await evaluate(`(() => {
    const page = document.querySelector('.lyrics-page:not(.lyrics-hidden)');
    const play = page?.querySelector('#play');
    if (!play || !page.querySelector('.controls .title')?.textContent.trim()) return false;
    const r = play.getBoundingClientRect();
    return r.width > 0 && play.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
  })()`), 'last track and replay button stay visible after the queue ends');
  await evaluate("document.querySelector('.lyrics-page #play').click()");
  await wait(`${playing} && +document.querySelector('.lyrics-slider').value > 0
    && +document.querySelector('.lyrics-slider').value < +document.querySelector('.lyrics-slider').max`,
    'replay starts the last track again');
  expect(await evaluate('playbackRequests') === lastRequest, 'replay reuses the finished source');
}

async function viewport(send, width) {
  await send('Emulation.setDeviceMetricsOverride', { width, height: 720, deviceScaleFactor: 1, mobile: false });
}

const priorityOrder = "[...document.querySelectorAll('.lyric-priority li')].map(row => row.dataset.source).join()";

async function moveFirst(evaluate, source) {
  const selector = `.lyric-priority [data-source="${source}"] .move-up`;
  for (let i = 0; i < 3; i++) {
    if (!await evaluate(`(() => {
      const button = document.querySelector('${selector}');
      if (button.disabled) return false;
      button.click();
      return true;
    })()`)) break;
  }
}

function lyricSwitch() {
  return `(() => {
    const el = document.querySelector('.lyrics-page .media-controls .toggle-lyrics');
    if (!el || document.querySelectorAll('.toggle-lyrics').length !== 1 ||
        document.querySelector('.lyric-toolbar, .lyric-source, .toggle-translation, .toggle-romaji, #show-lyrics, .player .lyrics-button')) return false;
    const hidden = document.querySelector('.lyrics-page').classList.contains('cover-only');
    if (el.getAttribute('aria-pressed') !== String(!hidden)) return false;
    return [...el.parentElement.querySelectorAll('button')].every(button => {
      const r = button.getBoundingClientRect();
      return r.width > 0 && r.left >= 0 && r.right <= innerWidth &&
        button.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
    });
  })()`;
}

function styledSelect(selector) {
  return `(() => {
    const style = getComputedStyle(document.querySelector('${selector}'));
    return style.appearance === 'none' && style.backgroundImage !== 'none' && parseFloat(style.paddingRight) >= 20;
  })()`;
}

async function checkSearch({ send, evaluate, goto, wait, sleep, expect }) {
  await goto('/settings', 600);
  await wait("!!document.querySelector('.settings-page select')", 'settings ready for keyboard input');
  expect(await evaluate(styledSelect('.settings-page select')), 'settings have dropdown styling');
  expect(await evaluate(`['.settings-page select', 'nav button'].every(selector =>
    document.querySelector(selector).dispatchEvent(new KeyboardEvent('keydown',
      { code: 'Space', key: ' ', bubbles: true, cancelable: true })))`), 'Space belongs to focused buttons and selects');
  await viewport(send, 320);
  const point = await evaluate(`(() => {
    const r = document.querySelector('nav .search-box .container').getBoundingClientRect();
    return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
  })()`);
  for (const type of ['mousePressed', 'mouseReleased']) {
    await send('Input.dispatchMouseEvent', { ...point, type, button: 'left', clickCount: 1 });
  }
  await send('Input.insertText', { text: '测试 & 1' });
  expect(await evaluate(`(() => {
    const input = document.querySelector('nav input');
    return document.activeElement === input && input.value === '测试 & 1' &&
      input.clientWidth >= 80 && input.scrollWidth <= input.clientWidth + 1 &&
      [...document.querySelectorAll('nav a, nav input, nav .avatar')].every(el => {
        const r = el.getBoundingClientRect();
        return r.left >= 0 && r.right <= innerWidth && el.scrollWidth <= el.clientWidth + 1 &&
          el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
      });
  })()`), 'tapping search at 320px reveals the query and keeps navigation accessible');
  const enter = composing => evaluate(`document.activeElement.dispatchEvent(
    new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, isComposing: ${composing} }))`);
  await enter(true);
  await sleep(150);
  expect(await evaluate("location.pathname === '/settings'"), 'IME confirmation does not submit a search');
  await enter(false);
  await wait("document.querySelector('.search-page .track')?.textContent.includes('Test 7')", 'confirmed search renders tracks');
  expect(await evaluate(`(() => {
    const main = document.querySelector('main'), titles = main.querySelectorAll('.track .title');
    return main.scrollWidth === main.clientWidth && titles.length === 4 &&
      [...titles].every(title => title.clientWidth > 0 && title.clientHeight > 0 &&
        title.scrollWidth <= title.clientWidth + 1 && title.scrollHeight <= title.clientHeight + 1);
  })()`), 'short search result titles are readable at 320px without horizontal scrolling');
  await send('Emulation.clearDeviceMetricsOverride');
  await goto('/search/error', 600);
  expect(await evaluate("document.querySelector('.search-page .error-box')?.textContent.includes('test-error')"), 'failed searches are distinct from empty results');
  await goto('/search/slow/tracks', 600);
  await wait('!!window.searchPending', 'first search is pending');
  await evaluate(`history.pushState(null, '', '/search/new/tracks'); dispatchEvent(new PopStateEvent('popstate'))`);
  await wait("document.querySelector('.search-type-page .track')?.textContent.includes('Test 9')", 'new query rendered before the first returned');
  await evaluate('release()');
  await sleep(250);
  const titles = "Array.from(document.querySelectorAll('.search-type-page .track .title'), el => el.textContent.trim()).join()";
  expect(await evaluate(titles + " === 'Test 9'"), 'late search response cannot append stale tracks');
  await evaluate("document.querySelector('.search-type-page .load-more button').click()");
  await sleep(250);
  expect(await evaluate(titles + " === 'Test 9,Test 10' && !document.querySelector('.load-more button')"),
    'search pagination counts missing source items and stops at the last page');

  await goto('/search/slow/tracks', 600);
  await wait('!!window.searchPending', 'search pending before leaving the results page');
  await evaluate("document.querySelector('nav a[href=\"/\"]').click()");
  await wait("!!document.querySelector('.home')", 'left search while its request was pending');
  await evaluate('release()');
  await sleep(250);
  expect(await evaluate("!!document.querySelector('.home') && !document.querySelector('.toast')"),
    'a late search response leaves the new page undisturbed');
}

async function checkParallelDownloads({ send, evaluate, goto, wait, expect, sleep }) {
  const stores = '(' + downloadState.toString() + ')()';
  const gates = 'window.audioGates';
  const live = gates + '.filter(g => !g.finished && !g.signal.aborted)';
  const queue = "document.querySelector('.downloads-summary')?.textContent";
  const start = async (withSingle = false) => {
    await goto('/playlist/one-list?case=parallel', 700);
    const button = "document.querySelector('[title=下载全部]')";
    await wait('!!' + button, 'batch download available');
    if (withSingle) {
      const rows = "document.querySelectorAll('.page-playlist .track.playlist')";
      const menu = "Array.from(document.querySelectorAll('.menu .item'))";
      const action = label => menu + ".find(e => e.textContent === '" + label + "')";
      await evaluate(rows + "[0].dispatchEvent(new MouseEvent('contextmenu', { bubbles: true }))");
      await wait('!!' + action('下载'), 'single song download available');
      await evaluate(action('下载') + '.click()');
      await wait(gates + '.length === 1', 'single transfer starts before the overlapping batch');
    }
    await evaluate(button + '.click()');
    await wait(gates + '.length === 3', 'three audio transfers start before any finishes');
    await evaluate("history.pushState(null, '', '/settings'); dispatchEvent(new PopStateEvent('popstate'))");
    await wait(queue + "?.includes('4 首排队中') && document.querySelectorAll('.download-task').length === 3",
      'batch deduplicates non-adjacent repeats and shows the waiting count');
  };
  const limit = n => evaluate("(() => { const el = document.querySelector('#download-concurrency'); el.value = " +
    n + "; el.dispatchEvent(new Event('change', { bubbles: true })); })()");
  const clear = async () => {
    await evaluate("document.querySelector('.downloads-summary button').click()");
    await wait(stores + ".then(s => s === '0,0,0,0')",
      'clear removes the download data and tasks');
  };

  await start();
  await limit(4);
  await wait(gates + '.length === 4', 'raising concurrency fills a new slot immediately');
  await limit(2);
  await evaluate(live + '[0].finish(false)');
  await wait("!!document.querySelector('.download-task.failed [title=重试]')", 'one failed transfer can be retried');
  await evaluate("document.querySelector('.download-task.failed [title=重试]').click()");
  await wait(queue + "?.includes('4 首排队中')", 'retry shares the batch queue');
  expect(await evaluate(live + '.length === 3 && ' + gates + '.length === 4'),
    'lowering concurrency leaves other transfers intact and blocks new ones');
  await evaluate("document.querySelector('.download-task:not(.failed) [title=取消下载]').click()");
  await wait(live + '.length === 2 && ' + gates + '.some(g => g.signal.aborted)', 'cancel affects only one transfer');
  for (const total of [6, 8]) {
    await evaluate(live + '.forEach(g => g.finish(true))');
    await wait(gates + '.length === ' + total + ' && ' + live + '.length === 2', 'finished slots refill at the lower limit');
  }
  await evaluate(live + '.forEach(g => g.finish(true))');
  await wait("!document.querySelector('.download-task') && " + stores +
    ".then(s => { const [audio, meta, , tasks] = s.split(',').map(Number); return audio === 6 && meta === 6 && !tasks; })",
    'remaining songs and the retry commit exactly once');
  await checkLyricBackfill({ send, evaluate, wait, expect });
  await clear();
  await wait('window.backfillSignal.aborted', 'clear aborts the active backfill');

  await start(true);
  await clear();
  await sleep(200);
  expect(await evaluate(gates + '.length === 3 && ' + gates + '.every(g => g.signal.aborted)'),
    'clearing downloads aborts active transfers without starting queued songs');
}

function abortNextPut(storeName) {
  const put = IDBObjectStore.prototype.put;
  IDBObjectStore.prototype.put = function(...args) {
    const request = put.apply(this, args);
    if (this.name === storeName) {
      IDBObjectStore.prototype.put = put;
      request.addEventListener('success', () => { this.transaction.abort(); window.didAbort = true; });
    }
    return request;
  };
}

async function checkLyricBackfill({ send, evaluate, wait, expect }) {
  const button = "document.querySelector('.lyric-backfill button')";
  const ready = button + '?.disabled === false';
  await wait(ready, 'lyric backfill is available for local downloads');
  expect(await evaluate(priorityOrder + " === 'tidal,netease,qq,lrclib'"),
    'downloading every source leaves the playback priority intact');
  await viewport(send, 360);
  await wait(`(() => {
    const list = document.querySelector('.lyric-priority ol');
    list.scrollIntoView({ block: 'center' });
    const arrows = [...list.querySelectorAll('button:enabled')];
    return arrows.length === 6 && arrows.every(el => {
      const r = el.getBoundingClientRect();
      return el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
    });
  })()`, 'priority arrows are reachable on a narrow screen');
  await wait("(() => { const b = " + button + "; b.scrollIntoView({block:'center'});" +
    " const r = b.getBoundingClientRect(); return b.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2)); })()",
    'backfill button is reachable on narrow screens');
  await viewport(send, 1200);
  await evaluate("window.completedSongs = audioGates.filter(g => g.succeeded).length");
  const complete = "['lrclib','netease','qq','tidal']";
  expect(await evaluate(complete + '.every(s => lyricSources.filter(t => t === s).length === completedSongs) && ' +
    'lyricSources.length === completedSongs * 4'), 'new downloads query every provider once, not auto');
  expect(await evaluate('(' + prepareLyricBackfill.toString() + ')()'),
    'all four versions survived the download transaction');
  await evaluate("window.previousPlays = playbackRequests; window.lyricSources = []; window.delayProvider = true; window.missingProvider = 'lrclib'");
  await evaluate(button + '.click()');
  await wait('!!window.finishProvider && ' + button + '.disabled', 'in-flight lyric pass prevents duplicate starts');
  await evaluate("window.delayProvider = false; finishProvider()");
  await wait(ready, 'backfill finishes despite one missing provider');
  expect(await evaluate("lyricSources.length === 7 && lyricSources.filter(s => s === 'tidal').length === 1"),
    'backfill skips complete songs and preserves legacy lyrics without a source');
  await evaluate("window.lyricSources = []; window.missingProvider = null");
  await evaluate('(' + abortNextPut.toString() + ")('lyrics')");
  await evaluate(button + '.click()');
  await wait(ready + " && window.didAbort && lyricSources.join() === 'lrclib,lrclib'",
    'retry only fetches missing versions and continues after a storage abort');
  await evaluate("window.lyricSources = []; " + button + ".click()");
  await wait(ready + " && lyricSources.join() === 'lrclib'", 'only the rolled-back version needs another request');
  expect(await evaluate("previousPlays === playbackRequests && (" + prepareLyricBackfill.toString() + ")(true)"),
    'backfill merges results without replacing existing lyrics or requesting audio');
  await evaluate('(' + prepareLyricBackfill.toString() + ')()');
  await evaluate("window.finishProvider = null; window.delayProvider = true; " + button + ".click()");
  await wait("!!window.finishProvider", 'another pass is in-flight before clearing the downloads');
}

async function prepareLyricBackfill(verify = false) {
  const db = await new Promise((resolve, reject) => {
    const req = indexedDB.open('nypm4tidal');
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
  const tx = db.transaction('lyrics', 'readwrite');
  const store = tx.objectStore('lyrics');
  const keys = store.getAllKeys();
  const values = store.getAll();
  let valid = false;
  values.onsuccess = () => {
    valid = values.result.length === completedSongs && values.result.every((json, index) => {
      const { alternatives = [], ...best } = JSON.parse(json);
      const versions = [best, ...alternatives];
      return versions.map(v => v.source || 'tidal').sort().join() === 'lrclib,netease,qq,tidal' &&
        (!verify || index !== 0 || versions.some(v => v.lrc.lyric === 'legacy'));
    });
    if (!verify) {
      store.put(JSON.stringify({ lrc: { lyric: 'legacy' } }), keys.result[0]);
      store.delete(keys.result[1]);
    }
  };
  db.close();
  return new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve(valid);
    tx.onabort = () => reject(tx.error);
  });
}

async function downloadState() {
  const db = await new Promise((resolve, reject) => {
    const req = indexedDB.open('nypm4tidal');
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
  const names = ['audio', 'meta', 'lyrics', 'tasks'];
  const tx = db.transaction(names);
  const counts = names.map(name => tx.objectStore(name).count());
  db.close();
  return new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve(counts.map(req => req.result).join());
    tx.onabort = () => reject(tx.error);
  });
}

async function cachedLyric(songId) {
  const db = await new Promise((resolve, reject) => {
    const req = indexedDB.open('nypm4tidal');
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
  return new Promise((resolve, reject) => {
    const tx = db.transaction(['lyrics']);
    const request = tx.objectStore('lyrics').get(String(songId));
    request.onsuccess = () => {
      try {
        resolve(request.result ? JSON.parse(request.result) : null);
      } catch (error) {
        reject(error);
      }
    };
    request.onerror = () => reject(request.error);
  });
}

// Reuse the silent file saved by the download test, in this temporary profile only.
async function seedDownloads() {
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = 64;
  const context = canvas.getContext('2d');
  context.fillStyle = '#3657b7';
  context.fillRect(0, 0, 64, 64);
  const jpeg = await new Promise(resolve => canvas.toBlob(resolve, 'image/jpeg'));
  const artwork = new Uint8Array(await jpeg.arrayBuffer());
  const db = await new Promise((resolve, reject) => {
    const open = indexedDB.open('nypm4tidal');
    open.onsuccess = () => resolve(open.result);
    open.onerror = () => reject(open.error);
  });
  const main = { id: 1, name: 'North' }, guest = { id: 2, name: 'South' };
  await new Promise((resolve, reject) => {
    const tx = db.transaction(['meta', 'audio', 'covers', 'images', 'lyrics'], 'readwrite');
    tx.objectStore('lyrics').put(JSON.stringify({
      lrc: { lyric: '駅です\n店です' }, tlyric: { lyric: '是车站\n是商店' }, romalrc: { lyric: 'eki desu\nmise desu' }
    }), '8');
    tx.oncomplete = resolve;
    tx.onabort = () => reject(tx.error);
    const audio = tx.objectStore('audio');
    tx.objectStore('covers').put(artwork, '71');
    tx.objectStore('images').put(artwork, 'artist:2');
    const source = audio.get('7');
    source.onsuccess = () => {
      const add = (id, albumId, volumeNumber, trackNumber, artists) => {
        const album = { id: albumId, title: albumId ? 'Seasons' : 'Archive' };
        const track = { id, title: 'Song ' + id, duration: 10, artists, album, volumeNumber, trackNumber };
        const meta = { id, name: track.title, artists: artists.map(a => a.name).join(' / '),
          album: album.title, album_id: albumId, size: source.result.length, quality: 'AAC',
          format: 'M4A', downloaded_at: 1000 + id, track,
          album_info: albumId === 71 ? { ...album, artists: [main], numberOfTracks: 6 } : null };
        tx.objectStore('meta').put(JSON.stringify(meta), String(id));
        audio.put(source.result, String(id));
      };
      add(7, 71, 2, 1, [main]);
      add(10, 71, 1, 2, [main, guest]);
      add(8, 71, 1, 1, [main]);
      add(9, 72, 1, 1, [guest]);
      const legacy = { id: 6, name: 'Archive Song', artists: 'Past & Present', album: 'Archive',
        album_id: 0, size: source.result.length, quality: 'AAC', format: 'M4A', downloaded_at: 1006 };
      tx.objectStore('meta').put(JSON.stringify(legacy), '6');
      audio.put(source.result, '6');
    };
  });
  db.close();
}

async function checkDownloads({ send, evaluate, wait, expect }) {
  const page = "document.querySelector('.downloads-page')";
  const cards = page + ".querySelectorAll('.cover-row .item')";
  const rows = page + ".querySelectorAll('.track.downloads .title')";
  const player = "savedPlayer";
  const click = selector => evaluate(page + ".querySelector('" + selector + "').click()");
  const tab = index => evaluate(page + ".querySelectorAll('.tab')[" + index + "].click()");
  const search = value => evaluate(`(() => {
    const input = ${page}.querySelector('input[type=search]');
    input.value = ${JSON.stringify(value)};
    input.dispatchEvent(new Event('input', { bubbles: true }));
  })()`);
  expect(await evaluate(cards + "[0].textContent.includes('3 / 6 首')"), 'partial album reports its downloaded count');
  await wait(cards + "[0].querySelector('img').naturalWidth === 64", 'album cover loads from the local database');
  const compactArtwork = `[...document.querySelectorAll('.download-grid .item')].every(item => {
    const cover = item.querySelector('img').getBoundingClientRect();
    const play = item.querySelector('.group-play').getBoundingClientRect();
    return cover.width > 0 && cover.width <= 144 && Math.abs(cover.width - cover.height) < 1 &&
      Math.abs(cover.y + cover.height / 2 - play.y - play.height / 2) < 1;
  })`;
  expect(await evaluate(compactArtwork), 'album covers stay compact with centered play buttons');
  expect(await evaluate(styledSelect('.download-sort select')), 'download sort has dropdown styling');
  for (const width of [768, 375, 320]) {
    await viewport(send, width);
    expect(await evaluate(`(() => {
      const page = ${page}, bounds = page.getBoundingClientRect();
      return [...page.querySelectorAll('.tabs-row > *, .open-group')].every(e => {
        const r = e.getBoundingClientRect();
        return r.right <= bounds.right + 1 && r.left >= bounds.left - 1 && e.scrollWidth <= e.clientWidth + 1;
      });
    })()`), 'download controls and covers fit at ' + width);
  }
  await send('Emulation.clearDeviceMetricsOverride');
  await click('.download-sort button');
  await wait(cards + "[0].textContent.includes('Archive')", 'reversing album order puts the oldest first');
  await click('.download-sort button');
  await search('song 10');
  await wait(cards + ".length === 1 && " + cards + "[0].textContent.includes('3 / 6 首')", 'track search finds the whole downloaded album');
  await search('');
  await click('.downloads-toolbar .grey');
  await click('.cover-row .item button');
  await wait(page + ".querySelector('.count')?.textContent.includes('3 首')", 'selecting an album selects its local songs');
  await click('.downloads-batch .buttons button');
  await wait(player + ".play_next_list.join(',') === '8,10,7'", 'album is queued in disc and track order');
  await click('.downloads-toolbar .grey');
  await click('.cover-row .item button');
  await wait("Array.from(" + rows + ", e => e.textContent).join(',') === 'Song 8,Song 10,Song 7'", 'album detail contains only offline tracks in disc order');
  expect(await evaluate("document.querySelector('.download-heading img').offsetWidth === 128"), 'album detail cover is compact');
  await viewport(send, 320);
  expect(await evaluate("document.querySelector('.download-heading img').offsetWidth === 96"), 'album detail cover fits narrow screens');
  await send('Emulation.clearDeviceMetricsOverride');
  await click('.downloads-toolbar .blue');
  await wait(player + ".list.join(',') === '8,10,7'", 'play album uses only its downloads');
  await evaluate('history.back()');
  await wait(cards + '.length === 3', 'browser back returns to the album grid');
  await tab(1);
  await wait(rows + '.length === 5', 'song view keeps every individual download');
  await evaluate(`(() => {
    const sort = ${page}.querySelector('select');
    sort.value = '歌曲名';
    sort.dispatchEvent(new Event('change', { bubbles: true }));
  })()`);
  await wait(rows + "[0].textContent === 'Archive Song'", 'sorting by song name includes legacy downloads');
  await click('.track.downloads .album a');
  await wait(rows + ".length === 1 && " + rows + "[0].textContent === 'Archive Song'", 'album link opens an offline record without an album ID');
  await click('.track.downloads .artist a');
  await wait(page + ".querySelector('h1').textContent === 'Past & Present'", 'artist names with special characters link to local credits');
  await evaluate('history.go(-2)');
  await wait(rows + '.length === 5', 'history restores the song list');
  await search('song 9');
  await wait(rows + ".length === 1 && " + rows + "[0].textContent === 'Song 9'", 'song search narrows the list');
  await search('');
  await tab(2);
  await wait(cards + '.length === 3', 'artist view includes each collaborator and legacy credits');
  await wait("Array.from(" + cards + ").some(e => e.querySelector('img').naturalWidth === 64)", 'artist portraits load from the local database');
  expect(await evaluate(compactArtwork), 'artist portraits stay compact with centered play buttons');
  await click('.downloads-toolbar .blue');
  await wait(player + ".list.slice().sort((a,b) => a-b).join(',') === '6,7,8,9,10'", 'play all deduplicates shared artist credits');
  await click('.downloads-toolbar .grey');
  await click('.select-all input');
  await wait(page + ".querySelector('.count')?.textContent.includes('5 首')", 'select all counts each collaboration once');
  await click('.downloads-toolbar .grey');
  await evaluate("Array.from(" + cards + ").find(c => c.textContent.includes('South')).querySelector('button').click()");
  await wait(rows + '.length === 2', 'artist detail contains both main and featured songs');
  await click('.downloads-toolbar .blue');
  await wait(player + ".list.slice().sort((a,b) => a-b).join(',') === '9,10'", 'play artist is scoped to that artist');
  await evaluate("document.querySelector('.player [title=\"下一首\"]').click()");
  await wait(player + ".current?.id === 8 && " + player + ".play_next_list.join(',') === '10,7'", 'inserted album plays its first download offline');
  await evaluate("document.querySelector('.player [title=\"播放列表\"]').click()");
  await wait("document.querySelector('.next-tracks')?.textContent.includes('Song 10')", 'queue resolves local song details offline');
  expect(await evaluate('!window.detailRequests'), 'local queue did not request remote song metadata');
  await evaluate('history.back()');
  await wait(rows + '.length === 2', 'queue returns to the local artist page');
  await click('.back-to-downloads');
  await wait(cards + '.length === 3', 'back link returns to artists');
  await search('south');
  await wait(cards + ".length === 1 && " + cards + "[0].textContent.includes('South')", 'artist search does not include unrelated collaborators');
  await search('');
  await tab(0);
  await wait(cards + "[0].textContent.includes('Seasons')", 'albums restored');
  await click('.downloads-toolbar .grey');
  await click('.open-group');
  await search('archive');
  await wait(page + ".querySelector('.count')?.textContent.includes('0 首')", 'filter change clears hidden selections');
  await click('.open-group');
  await evaluate("window.confirm = text => { window.deletion = text; return false; }");
  await click('.downloads-batch .buttons button:last-child');
  expect(await evaluate("window.deletion.includes('1 首') && " + cards + '.length === 1'), 'deleting asks for the precise number of downloaded tracks and respects cancellation');
  await evaluate('window.confirm = () => true');
  await click('.downloads-batch .buttons button:last-child');
  await wait(cards + '.length === 0', 'deleting the last song removes its album card');
  await search('');
  await wait(cards + '.length === 2', 'deletion leaves other albums intact');
  await click('.downloads-toolbar .grey');
  await click('.group-play');
  await wait(player + ".current?.id === 8 && " + player + ".list.join(',') === '8,10,7'", 'cover play starts just that local album');
  await evaluate(cards + "[1].querySelector('.open-group').click()");
  await wait(rows + ".length === 1 && " + rows + "[0].textContent === 'Song 9'", 'second same-title album has its own detail page');
  await click('.remove-album');
  await wait(cards + ".length === 1 && !location.search && " + cards + "[0].textContent.includes('3 / 6 首')", 'deleting an album returns to the grid and preserves its namesake');
}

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
  window.savedPlayer = {};
  window.lyricRequests = 0;
  window.lyricSources = [];
  window.settingsWrites = 0;
  const result = (data, status = 200) => new Response(JSON.stringify(data), { status });
  const user = { id: 8, nickname: 'Test' };
  const track = (id, index) => ({
    id, index, album: window.holdDownloadAlbum ? { id } : undefined,
    title: 'Test ' + id, duration: 10, audioQuality: 'HI_RES_LOSSLESS', streamReady: true, allowStreaming: true,
  });
  const playlist = (id, title) => ({ id, title, creator: user, public: true });
  window.offsets = { album: [], artist: [], video: [], playlist: [] };
  window.mixRequests = window.mixItems = window.playbackRequests = 0;
  if (test === 'parallel') window.audioGates = [];
  window.confirm = () => true;
  const pending = new Promise(resolve => { window.release = resolve; });
  if (test === 'proxy') {
    window.proxyKey = crypto.randomUUID();
    window.proxyCalls = [];
    window.keySaved = false;
  }
  let proxyTrack, proxyState;
  window.fetch = async (input, options) => {
    const url = new URL(typeof input === 'string' ? input : input.url, location.href);
    const path = url.pathname;
    if (test === 'proxy' && path.startsWith('/proxy/api/')) {
      if (input.headers.get('x-nypm4tidal-token') !== proxyKey) return result({}, 401);
      const body = input.method === 'POST' ? await input.json() : {};
      if (path.endsWith('/play')) {
        proxyTrack = body.trackId;
        proxyState = 'play';
        proxyCalls.push('play');
        return result({ playing: true });
      }
      if (path.endsWith('/control')) {
        proxyState = body.action;
        proxyCalls.push(body.action === 'play' ? 'resume' : body.action);
        return result({ ok: true });
      }
      proxyCalls.push('status');
      return result({ currentTrack: proxyTrack, mpd: { reachable: true, state: proxyState, elapsed: 1 } });
    }
    if (test === 'parallel' && url.protocol === 'blob:') {
      const signal = options?.signal || input.signal;
      const ok = await new Promise(resolve => {
        const gate = { signal, finish(value) { gate.finished = true; gate.succeeded = value; resolve(value); } };
        window.audioGates.push(gate);
        signal.addEventListener('abort', () => resolve(false), { once: true });
      });
      if (!ok) return new Response(null, { status: 503 });
    }
    if (!path.startsWith('/api/')) return native(input, options);
    const offset = Number(url.searchParams.get('offset'));
    const kind = url.searchParams.get('kind');
    const page = (items, limit, total, loadedItems) => result({ items, limit, total, loadedItems, offset });
    switch (path) {
      case '/api/settings': {
        const write = input.method === 'POST';
        if (write) window.settingsWrites++;
        if (test === 'proxy') {
          if (write) {
            window.keySaved ||= (await input.text()).includes(proxyKey);
            return result({ saved: true });
          }
          const id = Math.floor(Math.random() * 1000) + 1;
          return result({ initialized: true, settings: {}, player: { current: track(id), list: [id] } });
        }
        if (test === 'unavailable') return result({ message: 'unavailable' }, 503);
        if (write && window.disconnectNextSave) {
          window.disconnectNextSave = false;
          throw new TypeError('offline');
        }
        if (write && window.failNextSave) {
          window.failNextSave = false;
          return result({ message: 'write failed' }, 503);
        }
        if (test === 'preferences' || (!write && test === 'offline')) return native(input, options);
        if (write) {
          const params = new URLSearchParams(await input.text());
          if (params.has('player')) window.savedPlayer = JSON.parse(params.get('player'));
          return result({ saved: true });
        }
        const settings = test === 'stream-first' ? { cacheEnabled: false, lyricsBackground: 'dynamic', lyricSourcePriority: ['netease', 'tidal', 'qq', 'lrclib'] } : test === 'parallel' ? { lyricSource: 'tidal' } : {};
        return result({ initialized: true, settings, player: {} });
      }
      case '/api/account':
        return result(test === 'offline' ? {} : { loggedIn: true, canPlay: true, user, logins: ['device'] });
      case '/api/auth/device/start':
        return result({ id: 'fixture', userCode: 'TEST-CODE', verificationUri: 'https://example.invalid',
          verificationUriComplete: 'https://example.invalid/device', expiresIn: 60, interval: 30 });
      case '/api/video': return result({ id: 1, title: 'Test video' });
      case '/api/video/url':
        window.videoRequested = true;
        return result({}, 404);
      case '/api/auth/logout':
        window.signedOut = true;
        if (test === 'switch') return result({ loggedIn: true, user: { id: 9, nickname: 'New' }, logins: ['hires'] });
        return result({ loggedIn: false, logins: [] });
      case '/api/liked/ids': return result({ tracks: [], playlists: test === 'liked' ? ['favorite'] : [] });
      case '/api/like':
        window.likeChange = await input.text();
        return result(null);
      case '/api/explore/links': return result([]);
      case '/api/search': {
        const keywords = url.searchParams.get('keywords');
        const limit = Number(url.searchParams.get('limit'));
        if (keywords === 'error') return result({ message: 'test-error' }, 503);
        if (kind !== 'track') return page([], limit, 0, 0);
        if (keywords === 'slow') {
          window.searchPending = true;
          await pending;
          return page([{ track: track(8) }], limit, 1, 1);
        }
        if (keywords === 'new') {
          if (!offset) return page([{ track: track(9) }], limit, 31, 30);
          return page([{ track: track(offset === 30 ? 10 : 9) }], limit, 31, 1);
        }
        if (keywords === '测试 & 1') return page([7, 8, 9, 10].map(id => ({ track: track(id) })), limit, 4, 4);
        return page([], limit, 0, 0);
      }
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
        if (test === 'parallel') {
          const tracks = Array.from({ length: 7 }, (_, index) => track(index + 1, index));
          tracks.push(track(tracks[0].id, tracks.length));
          return result({ ...playlist(url.searchParams.get('id'), document.title), tracks,
            loadedItems: tracks.length, total: tracks.length });
        }
        if (test === 'liked') return result({ id: 'favorite', title: 'Saved', creator: { id: 2 } });
        return result({ ...playlist('one-list', 'Mixed'), loadedItems: 100, total: 202, tracks: [track(7, 4)] });
      case '/api/playlist/items':
        offsets.playlist.push(offset);
        return page(offset === 100 ? Array.from({ length: 100 }, (_, id) => ({ video: { id } })) :
          [{ track: track(7, 200) }, { track: track(9, 201) }], 100, 202, offset === 100 ? 100 : 2);
      case '/api/playlist/tracks/remove':
        window.removed = await input.text();
        return result({ message: 'conflict' }, 409);
      case '/api/tracks':
        if (test === 'parallel') return result(url.searchParams.get('ids').split(',').map(id => track(Number(id))));
        if (test === 'offline') {
          window.detailRequests = true;
          return result([], 503);
        }
        return result([track(7)]);
      case '/api/track': return result(track(7));
      case '/api/album':
        if (!window.holdDownloadAlbum) return result({}, 404);
        window.downloadAlbumSignal = options?.signal || input.signal;
        return pending;
      case '/api/lyric':
        window.lyricRequests++;
        const provider = url.searchParams.get('source');
        window.lyricSources.push(provider);
        if (test === 'parallel') {
          if (provider === 'qq' && window.delayProvider) {
            window.backfillSignal = options?.signal || input.signal;
            await new Promise(resolve => { window.finishProvider = resolve; });
          }
          if (provider === window.missingProvider) return result({});
          return result({ source: provider, lrc: { lyric: provider } });
        }
        if (window.holdDownloadLyrics) {
          window.downloadLyricSignal = options?.signal || input.signal;
          await new Promise(resolve => { window.releaseDownloadLyrics = resolve; });
        }
        if (test === 'offline') return result({}, 503);
        if (window.lyricScenario === 'missing-first' && provider === 'tidal') return result({});
        if (window.lyricScenario === 'empty') return result({});
        if (window.lyricScenario === 'mixed') {
          if (provider === 'lrclib') return result({});
          if (provider === 'tidal') return result({ source: provider, lrc: { lyric: '  ' } });
          if (provider === 'qq') return result({}, 503);
        }
        if (provider === 'qq') {
          window.pendingLyricSignal = options?.signal || input.signal;
          await new Promise(resolve => { window.releaseLyrics = resolve; });
          return result({ source:'qq', lrc:{ lyric:'Late response' } });
        }
        if (provider === 'tidal') return result({ source: 'tidal', lrc: { lyric: 'Original only' } });
        if (provider === 'lrclib') return result({});
        return result({
          source: 'netease',
          lrc: { lyric: '[00:00.00]時計です\n[00:08.50]机です' },
          tlyric: { lyric: '[00:08.500]是桌子\n[00:00]是时钟' },
          romalrc: { lyric: '[00:00.000]tokei desu' }
        });
      case '/api/playback': {
        window.playbackRequests++;
        if (test === 'offline') throw new Error('offline');
        // Ten seconds of unsigned 8-bit PCM silence. No remote media.
        const bytes = new Uint8Array(80044).fill(128);
        bytes.set([82,73,70,70,164,56,1,0,87,65,86,69,102,109,116,32,16,0,0,0,1,0,1,0,
          64,31,0,0,64,31,0,0,1,0,8,0,100,97,116,97,128,56,1,0]);
        return result({ kind: 'file', audioQuality: 'LOSSLESS', bitDepth: 8, sampleRate: 8000, mime: 'audio/wav', codecs: '',
          url: URL.createObjectURL(new Blob([bytes], { type: 'audio/wav' })) });
      }
      default: return result({}, 404);
    }
  };
}
