(() => {
  if (window !== window.top || !/(^|\.)bilibili\.com$/.test(location.hostname)) return;

  const isWatchPage = () =>
    location.hostname === 'www.bilibili.com' &&
    (location.pathname.startsWith('/video/') || location.pathname.startsWith('/bangumi/play/'));

  const activeVideo = () =>
    [...document.querySelectorAll('video')].find(v => v.clientWidth && v.clientHeight) || null;

  const playerContainer = () => document.querySelector('.bpx-player-container');

  const inPlayer = () => {
    const video = activeVideo();
    if (!video) return false;
    const screen = playerContainer()?.dataset?.screen;
    return isWatchPage() || Boolean(document.fullscreenElement) || screen === 'web' || screen === 'full';
  };

  let webFsObserver = null;
  let webFsTimeout = null;
  function stopWebFsObserver() {
    if (webFsObserver) { webFsObserver.disconnect(); webFsObserver = null; }
    if (webFsTimeout) { clearTimeout(webFsTimeout); webFsTimeout = null; }
  }
  function armWebFullscreen() {
    stopWebFsObserver();
    if (!isWatchPage()) return;
    // Web fullscreen fills the native fullscreen window without a second user gesture.
    const enterPlayer = () => {
      const control = document.querySelector('.bpx-player-ctrl-web');
      const player = playerContainer();
      if (!control || !player || !player.querySelector('video')) return;
      if (!['web', 'full'].includes(player.dataset.screen)) control.click();
      stopWebFsObserver();
    };
    enterPlayer();
    if (!isWatchPage()) return;
    const player = playerContainer();
    if (player && ['web', 'full'].includes(player.dataset.screen)) return;
    webFsObserver = new MutationObserver(enterPlayer);
    webFsObserver.observe(document, { childList: true, subtree: true });
    webFsTimeout = setTimeout(stopWebFsObserver, 15000);
  }
  armWebFullscreen();

  // Re-arm auto web fullscreen when Bilibili performs SPA navigation between videos.
  let lastPath = location.pathname;
  const onRouteChange = () => {
    if (location.pathname === lastPath) return;
    lastPath = location.pathname;
    clearSelection();
    armWebFullscreen();
  };
  for (const method of ['pushState', 'replaceState']) {
    const orig = history[method];
    if (typeof orig === 'function') {
      history[method] = function (...args) {
        const result = orig.apply(this, args);
        onRouteChange();
        return result;
      };
    }
  }
  window.addEventListener('popstate', onRouteChange);

  let osdTimer = null;
  function showOsd(text) {
    if (!document.body) return;
    let el = document.getElementById('bigscreen-bili-osd');
    if (!el) {
      el = document.createElement('div');
      el.id = 'bigscreen-bili-osd';
      document.body.append(el);
    }
    el.textContent = text;
    el.classList.add('visible');
    clearTimeout(osdTimer);
    osdTimer = setTimeout(() => el.classList.remove('visible'), 1400);
  }

  function formatClock(sec) {
    const total = Math.max(0, Math.floor(sec));
    const h = Math.floor(total / 3600);
    const m = Math.floor((total % 3600) / 60);
    const s = total % 60;
    const pad = n => String(n).padStart(2, '0');
    return h ? `${h}:${pad(m)}:${pad(s)}` : `${pad(m)}:${pad(s)}`;
  }

  function toggleDanmaku() {
    const input = document.querySelector(
      '.bpx-player-dm-switch input[type=checkbox], .bui-danmaku-switch-input, .bpx-player-dm-root input[type=checkbox]'
    );
    if (input) {
      input.click();
      showOsd(input.checked ? '弹幕 已开启' : '弹幕 已关闭');
      return true;
    }
    const btn = document.querySelector('.bpx-player-dm-switch, .bpx-player-ctrl-dm');
    if (btn) {
      btn.click();
      showOsd('已切换弹幕');
      return true;
    }
    return false;
  }

  const cards = '.bili-video-card';
  const targets = 'a[href],button,input:not([type=hidden]),textarea,[role=button],[tabindex="0"]';
  let selected;
  function clearSelection() {
    selected?.removeAttribute('data-big-focus');
    selected = null;
  }
  function move(dx, dy) {
    const current = selected?.isConnected && selected.getBoundingClientRect();
    const cx = current ? current.left + current.width / 2 : 0;
    const cy = current ? current.top + current.height / 2 : 0;
    let best, min = Infinity;
    const seen = new Set();
    for (let el of document.querySelectorAll(targets)) {
      const card = el.closest(cards);
      if (card) el = card.querySelector('a[href*="/video/"]') || el;
      if (seen.has(el) || el === selected || el.matches(':disabled')) continue;
      seen.add(el);
      const r = el.getBoundingClientRect();
      if (!r.width || !r.height || r.right <= 0 || r.left >= innerWidth ||
          r.bottom < -innerHeight || r.top > innerHeight * 2 || !el.checkVisibility({ visibilityProperty: true })) continue;
      const x = r.left + r.width / 2 - cx, y = r.top + r.height / 2 - cy;
      const forward = dx * x + dy * y, cross = Math.abs(dx * y - dy * x);
      if (current && (forward < 2 || cross > forward * 2)) continue;
      if (!current && (r.bottom <= 0 || r.top >= innerHeight)) continue;
      const score = current ? forward + cross * 3 : Math.max(0, y) + Math.max(0, x) * 0.1 + (card ? 0 : innerHeight);
      if (score < min) { best = el; min = score; }
    }
    if (!best) {
      window.scrollBy(0, dy * innerHeight * 0.65);
      return;
    }
    clearSelection();
    selected = best;
    best.setAttribute('data-big-focus', '');
    best.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }

  window.addEventListener('keydown', e => {
    if (e.key === 'F1') {
      e.preventDefault();
      e.stopImmediatePropagation();
      location.href = 'bigscreen://overlay';
      return;
    }
    if (e.altKey || e.metaKey || e.ctrlKey || e.target?.closest?.('input,textarea,[contenteditable=true]')) return;
    if (e.key === 'Escape' && !document.fullscreenElement) {
      e.preventDefault();
      e.stopImmediatePropagation();
      location.href = 'bigscreen://close';
      return;
    }

    const playback = inPlayer();
    const video = playback ? activeVideo() : null;

    if (video) {
      const lower = e.key.toLowerCase();
      if (e.code === 'Space' || (e.key === 'Enter' && !selected?.isConnected)) {
        if (video.paused) {
          video.play().catch(() => {});
          showOsd('继续播放');
        } else {
          video.pause();
          showOsd('已暂停');
        }
      } else if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
        const delta = e.key === 'ArrowRight' ? 10 : -10;
        const max = Number.isFinite(video.duration) && video.duration > 0 ? video.duration : Infinity;
        const next = Math.max(0, Math.min(max, (video.currentTime || 0) + delta));
        video.currentTime = next;
        const total = Number.isFinite(video.duration) && video.duration > 0 ? ` / ${formatClock(video.duration)}` : '';
        showOsd(`${delta > 0 ? '快进 10 秒' : '快退 10 秒'} · ${formatClock(next)}${total}`);
      } else if (e.key === 'ArrowUp' || e.key === 'ArrowDown') {
        const delta = e.key === 'ArrowUp' ? 0.05 : -0.05;
        const next = Math.max(0, Math.min(1, Math.round((video.volume + delta) * 100) / 100));
        video.volume = next;
        if (next > 0 && video.muted) video.muted = false;
        showOsd(`音量 ${Math.round(next * 100)}%`);
      } else if (lower === 'd') {
        if (!toggleDanmaku()) return;
      } else if (lower === 'f') {
        const btn = document.querySelector('.bpx-player-ctrl-full') || document.querySelector('.bpx-player-ctrl-web');
        if (!btn) return;
        btn.click();
      } else if (e.key === 'Enter' && selected?.isConnected) {
        const target = selected;
        clearSelection();
        target.focus({ preventScroll: true });
        target.click();
      } else {
        return;
      }
      e.preventDefault();
      e.stopImmediatePropagation();
      return;
    }

    if (document.fullscreenElement) return;
    const directions = { ArrowUp: [0, -1], ArrowDown: [0, 1], ArrowLeft: [-1, 0], ArrowRight: [1, 0] };
    if (directions[e.key]) move(...directions[e.key]);
    else if (e.key === 'Enter' && selected?.isConnected) {
      const target = selected;
      clearSelection();
      target.focus({ preventScroll: true });
      target.click();
    } else return;
    e.preventDefault();
    e.stopImmediatePropagation();
  }, true);

  window.addEventListener('mouseup', e => {
    if (e.button === 3) {
      e.preventDefault();
      location.href = 'bigscreen://close';
    }
  }, true);
  window.addEventListener('pointerdown', clearSelection, true);

  function mountBackButton() {
    if (!document.head || !document.body || document.getElementById('bigscreen-back-btn')) return;
    const style = document.createElement('style');
    style.textContent = `
      [data-big-focus] {outline:4px solid #66d9ff!important;outline-offset:-4px!important;border-radius:10px;scroll-margin:90px 16px 32px}
      #bigscreen-back-btn {position:fixed;top:16px;left:16px;z-index:2147483647;padding:8px 14px;border-radius:999px;border:1px solid rgba(255,255,255,0.22);background:rgba(15,20,30,0.82);color:#fff;font:600 13px/1.2 "Segoe UI","Microsoft YaHei UI",sans-serif;cursor:pointer;backdrop-filter:blur(10px);opacity:0;transition:opacity 220ms ease}
      #bigscreen-back-btn.visible,#bigscreen-back-btn:hover {opacity:1}
      #bigscreen-bili-osd {position:fixed;top:24px;left:50%;transform:translateX(-50%);z-index:2147483647;padding:10px 20px;border-radius:999px;border:1px solid rgba(255,255,255,0.2);background:rgba(10,14,22,0.86);color:#fff;font:600 15px/1.2 "Segoe UI","Microsoft YaHei UI",sans-serif;pointer-events:none;opacity:0;transition:opacity 180ms ease;font-variant-numeric:tabular-nums}
      #bigscreen-bili-osd.visible {opacity:1}
    `;
    document.head.append(style);
    const btn = document.createElement('button');
    btn.id = 'bigscreen-back-btn';
    btn.type = 'button';
    btn.textContent = '← 返回 BigScreen (Esc)';
    btn.addEventListener('click', () => { location.href = 'bigscreen://close'; });
    document.body.append(btn);
    let hideTimer;
    const show = () => {
      btn.classList.add('visible');
      clearTimeout(hideTimer);
      hideTimer = setTimeout(() => btn.classList.remove('visible'), 2500);
    };
    window.addEventListener('mousemove', show, { passive: true });
    show();
  }
  if (document.readyState === 'loading') {
    window.addEventListener('DOMContentLoaded', mountBackButton, { once: true });
  } else {
    mountBackButton();
  }
})();
