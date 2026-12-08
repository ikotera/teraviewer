// 画像の復号と縮小を Web Worker で行う（メインスレッドを止めないため）。
// 受け取り: { id, url, maxW, maxH }  返し: { id, bmp }（ImageBitmap を転送）または { id, error }
'use strict';
self.onmessage = async (ev) => {
  const { id, url, maxW, maxH } = ev.data;
  try {
    const t0 = performance.now();
    const blob = await (await fetch(url)).blob();
    const full = await createImageBitmap(blob);
    const sc = Math.min(maxW / full.width, maxH / full.height);
    const bmp = await createImageBitmap(full, {
      resizeWidth: Math.round(full.width * sc), resizeHeight: Math.round(full.height * sc), resizeQuality: 'high',
    });
    full.close();
    self.postMessage({ id, bmp, ms: performance.now() - t0 }, [bmp]);
  } catch (e) {
    self.postMessage({ id, error: String(e) });
  }
};
