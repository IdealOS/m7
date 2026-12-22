// src/compute.rs in JavaScript, with typed arrays: run with app-host --bundle.
function blur(w, h, passes) {
  let src = new Uint8Array(w * h);
  for (let i = 0; i < w * h; i++) src[i] = (i * 31) ^ (i >> 7);
  let dst = new Uint8Array(w * h);
  for (let p = 0; p < passes; p++) {
    for (let y = 2; y < h - 2; y++) {
      for (let x = 2; x < w - 2; x++) {
        let sum = 0;
        for (let dy = 0; dy < 5; dy++) {
          const row = (y + dy - 2) * w + x - 2;
          for (let dx = 0; dx < 5; dx++) sum += src[row + dx];
        }
        dst[y * w + x] = (sum / 25) | 0;
      }
    }
    [src, dst] = [dst, src];
  }
  let a = 0;
  for (let i = 0; i < src.length; i++) a = (Math.imul(a, 31) + src[i]) >>> 0;
  return a;
}
function mandelbrot(w, h, max) {
  let total = 0;
  for (let py = 0; py < h; py++) {
    for (let px = 0; px < w; px++) {
      const cx = (px / w) * 3.5 - 2.5;
      const cy = (py / h) * 2.0 - 1.0;
      let x = 0, y = 0, n = 0;
      while (n < max && x * x + y * y <= 4.0) {
        const t = x * x - y * y + cx;
        y = 2.0 * x * y + cy;
        x = t;
        n++;
      }
      total = (total + n) >>> 0;
    }
  }
  return total;
}
for (let i = 0; i < 3; i++) {
  let t = Date.now();
  let r = blur(512, 512, 4);
  console.log(`BENCH blur ${Date.now() - t} ms (${r})`);
  t = Date.now();
  r = mandelbrot(350, 200, 200);
  console.log(`BENCH mandelbrot ${Date.now() - t} ms (${r})`);
}
