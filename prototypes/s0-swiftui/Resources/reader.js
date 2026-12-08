// S0 の読書画面のスクリプト（アプリ側。本の中のスクリプトは実行しない設定で、これは別の世界 defaultClient で動く）。
// 縦書き（vertical-rl）の本文を CSS の段組みでページに割る。縦書きの段組みでは段がインラインの向き（上→下）に並ぶため、
// 1 段＝1 ページの高さにして、ページ k を translateY(-k × 画面の高さ) で出す。右開き（次のページは左へめくる）は
// めくる操作の向き（← キー・左側のクリック）で表す（S0 ではタイマーで進めるだけ）。
(() => {
  if (window.top !== window) return;
  const PAD_X = 56, PAD_Y = 48;
  const W = window.innerWidth, H = window.innerHeight;
  const inline = H - 2 * PAD_Y;
  const style = document.createElement('style');
  style.textContent = `
    html { margin: 0 !important; padding: 0 !important; overflow: hidden !important;
           width: ${W}px !important; height: ${H}px !important; }
    body { margin: ${PAD_Y}px ${PAD_X}px !important; padding: 0 !important; box-sizing: border-box;
           width: ${W - 2 * PAD_X}px !important; height: ${inline}px !important;
           column-width: ${inline}px; column-gap: ${2 * PAD_Y}px; column-fill: auto;
           will-change: transform; }
    img { max-width: 100%; max-height: ${inline}px; }
  `;
  (document.head || document.documentElement).appendChild(style);

  let pages = 1, cur = 0;
  const post = (m) => window.webkit.messageHandlers.tv.postMessage(m);
  const go = (k) => { document.body.style.transform = `translateY(${-k * H}px)`; };

  function countPages() {
    // 最後の要素の下端から段（ページ）の数を出す
    const els = document.body.querySelectorAll('p, h1, div, img');
    let maxBottom = 0;
    for (const e of els) {
      const r = e.getBoundingClientRect();
      if (r.height > 0) maxBottom = Math.max(maxBottom, r.bottom);
    }
    return Math.max(1, Math.ceil((maxBottom - PAD_Y) / H));
  }

  window.tvGo = (k) => { cur = ((k % pages) + pages) % pages; go(cur); return cur; };
  window.tvInfo = () => ({ pages, cur, W, H, scrollH: document.body.scrollHeight,
    writingMode: getComputedStyle(document.documentElement).writingMode,
    rubyCount: document.querySelectorAll('ruby rt').length });
  // 計測用: 次のページへ進め、スタイルの再計算までの仕事と、変更を含むフレームの開始までの時間を返す
  window.tvFlipMeasure = (sentAt) => {
    const t0 = performance.now();
    cur = (cur + 1) % pages;
    go(cur);
    void getComputedStyle(document.body).transform;
    void document.body.getBoundingClientRect();
    const t1 = performance.now();
    requestAnimationFrame(() => {
      const t2 = performance.now();
      post({ type: 'flip', page: cur, work: t1 - t0, frame: t2 - t0, sentAt });
    });
    return cur;
  };

  const ready = () => {
    pages = countPages();
    requestAnimationFrame(() => requestAnimationFrame(() => {
      post({ type: 'ready', pages, sinceNav: performance.now(), info: window.tvInfo() });
    }));
  };
  if (document.fonts && document.fonts.ready) document.fonts.ready.then(ready); else ready();
})();
