(() => {
  if (window !== window.top || !/(^|\.)bilibili\.com$/.test(location.hostname)) return;

  const watchPage = location.hostname === 'www.bilibili.com' && location.pathname.startsWith('/video/');
  if (watchPage) {
    // Web fullscreen fills the native fullscreen window without a second user gesture.
    const enterPlayer = () => {
      const control = document.querySelector('.bpx-player-ctrl-web');
      const player = document.querySelector('.bpx-player-container');
      if (!control || !player || !player.querySelector('video')) return;
      if (!['web', 'full'].includes(player.dataset.screen)) control.click();
      observer.disconnect();
    };
    const observer = new MutationObserver(enterPlayer);
    observer.observe(document, {childList: true, subtree: true});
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
          r.bottom < -innerHeight || r.top > innerHeight * 2 || !el.checkVisibility({visibilityProperty:true})) continue;
      const x = r.left + r.width / 2 - cx, y = r.top + r.height / 2 - cy;
      const forward = dx * x + dy * y, cross = Math.abs(dx * y - dy * x);
      if (current && (forward < 2 || cross > forward * 2)) continue;
      if (!current && (r.bottom <= 0 || r.top >= innerHeight)) continue;
      const score = current ? forward + cross * 3 : Math.max(0,y) + Math.max(0,x) * 0.1 + (card ? 0 : innerHeight);
      if (score < min) { best = el; min = score; }
    }
    if (!best) {
      window.scrollBy(0, dy * innerHeight * 0.65);
      return;
    }
    clearSelection();
    selected = best;
    best.setAttribute('data-big-focus', '');
    best.scrollIntoView({block:'nearest', inline:'nearest'});
  }

  window.addEventListener('keydown', e => {
    if (e.altKey || e.metaKey || e.ctrlKey || e.target.closest?.('input,textarea,[contenteditable=true]')) return;
    const directions = {ArrowUp:[0,-1], ArrowDown:[0,1], ArrowLeft:[-1,0], ArrowRight:[1,0]};
    const video = [...document.querySelectorAll('video')].find(v => v.clientWidth && v.clientHeight);
    const playback = video && (watchPage || document.fullscreenElement);
    if (e.code === 'Space' && playback) {
      if (video.paused) video.play().catch(() => {}); else video.pause();
    } else if (document.fullscreenElement) return;
    else if (directions[e.key]) move(...directions[e.key]);
    else if (e.key === 'Enter' && selected?.isConnected) {
      const target = selected;
      clearSelection();
      target.focus({preventScroll:true});
      target.click();
    } else return;
    e.preventDefault();
    e.stopImmediatePropagation();
  }, true);
  window.addEventListener('pointerdown', clearSelection, true);
  window.addEventListener('DOMContentLoaded', () => {
    const style = document.createElement('style');
    style.textContent = `
      [data-big-focus] {outline:4px solid #66d9ff!important;outline-offset:-4px!important;border-radius:10px;scroll-margin:90px 16px 32px}
    `;
    document.head.append(style);
  }, {once:true});
})();
