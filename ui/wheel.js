// ホイール・トラックパッドの量の扱い（S8a。R-046・R-053）。DOM に触れない純粋な関数だけを置き、
// scripts/js_tests/wheel.html で試す。
//
// - pager: ページ送り。一定量をためて 1 回めくり、そのあとは「慣性（指を離した後に減っていく量）」の間はめくらない。
//   指を離して止まる（間が gap ms 空く）か、量がはっきり増え始める（新しい一押し）と、次をめくれる。
//   マウスのホイールの 1 目盛り（wheelDelta が 120 の倍数で、前の量から間が空いたもの）は 1 回で 1 ページ。
// - edgePager: 画像・PDF のページ送り（S11a。R-065）。ページが窓より大きいときは、まずページの中をスクロールし、
//   端に着いてからさらに回すとめくる（プレビューと同じ）。窓に収まるときは pager と同じ。
// - stepper: ⌘＋ホイールの文字の大きさ。指が動いている間は一定量ごとに 1 段、慣性の間は変えない。
// - continuousDelta: 連続スクロールで本の流れの向きに進む量（横書きは縦の量だけ、縦書きは縦の量を左へ進む量に
//   変え、横の量も足す。交差する向きは使わない。R-049）。
'use strict';

const TvWheel = (() => {
  const LINE = 16;

  /** ホイールの量を CSS の画素にする（deltaMode: 0 画素・1 行・2 ページ） */
  function normalize(e, pageSize) {
    const k = e.deltaMode === 1 ? LINE : e.deltaMode === 2 ? (pageSize || 800) : 1;
    return { dx: (e.deltaX || 0) * k, dy: (e.deltaY || 0) * k };
  }

  /** マウスのホイールの 1 目盛りらしいか（WebKit は目盛りの数 × 120 を wheelDelta に入れる。トラックパッドは
   *  細かい量が続けて来るので、前の量から gapMs 以上空いたものだけを目盛りとみなす） */
  function isNotch(e, sinceLastMs) {
    const w = Math.abs(e.wheelDeltaY || 0) || Math.abs(e.wheelDeltaX || 0);
    return w >= 120 && w % 120 === 0 && sinceLastMs > 50;
  }

  const avg = (a) => a.reduce((s, x) => s + x, 0) / Math.max(1, a.length);

  /** 慣性を見分ける: 直近の量の並び（大きさ）で、新しい 4 つが古い 4 つより「はっきり大きい」なら新しい一押し */
  function rising(hist) {
    if (hist.length < 6) return false;
    const n = Math.floor(hist.length / 2);
    const older = avg(hist.slice(0, n)), newer = avg(hist.slice(n));
    return newer > older * 1.6 + 3;
  }

  /**
   * ページ送り。feed(delta, t, notch) は -1・0・1（めくる向き）を返す。
   * delta は「進む向きが正」の量（呼ぶ側が縦・横・開きの向きを決める）。
   */
  function createPager(opt) {
    opt = opt || {};
    const th = opt.threshold || 50, gap = opt.gap || 180, minNotchMs = opt.minNotchMs || 90;
    let acc = 0, last = -1e9, locked = false, hist = [], lastFlip = -1e9;
    return {
      feed(delta, t, notch) {
        const mag = Math.abs(delta);
        if (!(mag > 0)) return 0;
        if (t - last > gap) { locked = false; acc = 0; hist = []; }
        last = t;
        if (notch) {
          // 1 目盛り = 1 ページ（速く回しても、minNotchMs に 1 回まで）
          hist = []; acc = 0; locked = true;
          if (t - lastFlip < minNotchMs) return 0;
          lastFlip = t;
          return Math.sign(delta);
        }
        hist.push(mag);
        if (hist.length > 8) hist.shift();
        if (locked) {
          if (!rising(hist)) return 0;
          locked = false; acc = 0; hist = hist.slice(-2);
        }
        if (acc !== 0 && Math.sign(acc) !== Math.sign(delta)) acc = 0;
        acc += delta;
        if (Math.abs(acc) >= th) {
          const s = Math.sign(acc);
          acc = 0; locked = true; lastFlip = t; hist = []; // 「新しい一押し」はめくった後の量だけで見る
          return s;
        }
        return 0;
      },
      reset() { acc = 0; locked = false; hist = []; last = -1e9; },
    };
  }

  /**
   * ⌘＋ホイールの段（文字の大きさ）。feed(delta, t, notch) は変える段の数（-1・0・1）を返す。
   * 指が動いている間は threshold ごとに 1 段（minMs に 1 回まで）。量が山を越えて 3 回続けて減ったら
   * 慣性とみなし、間が空くか新しい一押しまで変えない。1 つの動きで変えるのは maxPerGesture 段まで。
   */
  function createStepper(opt) {
    opt = opt || {};
    const th = opt.threshold || 70, gap = opt.gap || 180, minMs = opt.minMs || 110, maxPer = opt.maxPerGesture || 4;
    let acc = 0, last = -1e9, peak = 0, falling = 0, coasting = false, hist = [], lastStep = -1e9, count = 0;
    return {
      feed(delta, t, notch) {
        const mag = Math.abs(delta);
        if (!(mag > 0)) return 0;
        if (t - last > gap) { acc = 0; peak = 0; falling = 0; coasting = false; hist = []; count = 0; }
        const prevMag = hist.length ? hist[hist.length - 1] : 0;
        last = t;
        if (notch) {
          if (t - lastStep < minMs / 2) return 0;
          lastStep = t;
          return Math.sign(delta);
        }
        hist.push(mag);
        if (hist.length > 8) hist.shift();
        if (coasting) {
          if (!rising(hist)) return 0;
          coasting = false; peak = mag; falling = 0; acc = 0; count = 0; hist = hist.slice(-2);
        }
        peak = Math.max(peak, mag);
        falling = mag < prevMag ? falling + 1 : 0;
        if (peak > 6 && mag < peak * 0.9 && falling >= 3) { coasting = true; acc = 0; hist = []; return 0; }
        if (acc !== 0 && Math.sign(acc) !== Math.sign(delta)) acc = 0;
        acc += delta;
        if (Math.abs(acc) >= th && t - lastStep >= minMs && count < maxPer) {
          const s = Math.sign(acc);
          acc = 0; lastStep = t; count++;
          return s;
        }
        if (Math.abs(acc) >= th) acc = Math.sign(acc) * th; // 待つ間にためすぎない
        return 0;
      },
    };
  }

  /**
   * ページより大きく拡大したときのページ送り（S11a。R-065。画像・PDF の単ページ・見開き）。プレビューと同じく、
   * ホイールはまずページの中をスクロールし、端に着いてからさらに回すと次（前）のページへ。
   * feed(delta, t, notch, canScroll) は 'scroll'（既定のスクロールに任せる）・1・-1（めくる）・0（何もしない）を返す。
   * canScroll は「その向きにまだスクロールできるか」（呼ぶ側が scroller の位置から決める）。
   * - スクロールした動き（慣性を含む）の続きでは端に着いてもめくらない。指を離して gap ms 空くか、新しい一押し
   *   （量がはっきり増え始める）の後に、端で threshold をためてから 1 回めくる（端でつまずいたように何ページも進まない）。
   * - めくった後の慣性は捨てる（次のページを勝手にスクロールしない）。
   * - マウスの 1 目盛り: スクロールできればスクロール、端なら 1 目盛りで 1 ページ（minNotchMs に 1 回まで）。
   * - ページが窓に収まっている（canScroll が常に false）なら createPager と同じ。
   */
  function createEdgePager(opt) {
    opt = opt || {};
    const th = opt.threshold || 50, gap = opt.gap || 180, minNotchMs = opt.minNotchMs || 90;
    // locked: 慣性の間（スクロールした・めくった動きの続き）。flipped: めくった動きの続き。scrolled: スクロールした
    // 動きの続きで、まだ端に着いていない
    let acc = 0, last = -1e9, locked = false, flipped = false, scrolled = false, hist = [], lastFlip = -1e9;
    return {
      feed(delta, t, notch, canScroll) {
        const mag = Math.abs(delta);
        if (!(mag > 0)) return 0;
        if (t - last > gap) { locked = false; flipped = false; scrolled = false; acc = 0; hist = []; }
        last = t;
        if (notch) {
          hist = []; acc = 0; locked = true;
          if (canScroll) { flipped = false; scrolled = true; return 'scroll'; }
          scrolled = false;
          if (t - lastFlip < minNotchMs) return 0;
          lastFlip = t; flipped = true;
          return Math.sign(delta);
        }
        hist.push(mag);
        if (hist.length > 8) hist.shift();
        if (locked) {
          // スクロールの途中で端に着いた: 新しい一押しは端に着いた後の量だけで見る（着く前の指の加速で、
          // 同じ動きのうちにめくらない）
          if (scrolled && !canScroll) { scrolled = false; hist = [mag]; return 0; }
          if (!rising(hist)) return flipped || !canScroll ? 0 : 'scroll';
          locked = false; flipped = false; scrolled = false; acc = 0; hist = hist.slice(-2);
        }
        if (canScroll) { acc = 0; locked = true; scrolled = true; return 'scroll'; }
        if (acc !== 0 && Math.sign(acc) !== Math.sign(delta)) acc = 0;
        acc += delta;
        if (Math.abs(acc) >= th) {
          const s = Math.sign(acc);
          acc = 0; locked = true; flipped = true; lastFlip = t; hist = [];
          return s;
        }
        return 0;
      },
      reset() { acc = 0; locked = false; flipped = false; scrolled = false; hist = []; last = -1e9; },
    };
  }

  /** 連続スクロールで本の流れの向きに進む量（正なら先へ）。交差する向きの量は捨てる（R-049） */
  function continuousDelta(dx, dy, vertical) {
    // 縦書き（右から左へ進む）: 下へのホイールは左へ（先へ）、トラックパッドの横の動きはそのまま横に
    // （指を左へ動かす = deltaX が正 = 右へ戻る）
    if (vertical) return dy - dx;
    return dy;
  }

  /** ページ送りのときの「進む向きが正」の量と、横の動きか。開きの向き rtl のときの横の動きは逆向き */
  function pagerDelta(dx, dy, rtl) {
    if (Math.abs(dx) > Math.abs(dy)) return { delta: rtl ? -dx : dx, horizontal: true };
    return { delta: dy, horizontal: false };
  }

  return { normalize, isNotch, createPager, createEdgePager, createStepper, continuousDelta, pagerDelta, rising };
})();
