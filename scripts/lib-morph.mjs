// Morphology on coverage masks, for the simplified small-size mark.
//
// The drawing is built from thin parallel strokes. Below about 48px those
// strokes are narrower than a pixel and smear into grey, and no amount of
// resampling fixes that. Closing the rendered mask with a disc fuses the
// strokes inside each blade into one solid blade, while the wider gaps -
// between blades, and the centre - stay open, so the mark keeps one clean
// shape at every small size instead of turning into a different icon.

const BIG = 1e20;

/** Binary mask (1 = ink) from an RGBA image's alpha channel. */
export function maskFromImage(img, threshold = 128) {
  const mask = new Uint8Array(img.w * img.h);
  for (let i = 0; i < mask.length; i++) mask[i] = img.data[i * 4 + 3] >= threshold ? 1 : 0;
  return mask;
}

// Felzenszwalb-Huttenlocher 1-D squared distance transform: `d[q]` becomes the
// lower envelope of the parabolas rooted at each sample of `f`.
function edt1d(f, n, d, v, z) {
  let k = 0;
  v[0] = 0;
  z[0] = -BIG;
  z[1] = BIG;
  for (let q = 1; q < n; q++) {
    let s = (f[q] + q * q - (f[v[k]] + v[k] * v[k])) / (2 * q - 2 * v[k]);
    while (s <= z[k]) {
      k--;
      s = (f[q] + q * q - (f[v[k]] + v[k] * v[k])) / (2 * q - 2 * v[k]);
    }
    k++;
    v[k] = q;
    z[k] = s;
    z[k + 1] = BIG;
  }
  k = 0;
  for (let q = 0; q < n; q++) {
    while (z[k + 1] < q) k++;
    d[q] = (q - v[k]) * (q - v[k]) + f[v[k]];
  }
}

/** Squared Euclidean distance from every pixel to the nearest pixel equal to `on`. */
function sqDistTo(mask, n, on) {
  const g = new Float64Array(n * n);
  for (let i = 0; i < n * n; i++) g[i] = mask[i] === on ? 0 : BIG;
  const f = new Float64Array(n);
  const d = new Float64Array(n);
  const v = new Int32Array(n);
  const z = new Float64Array(n + 1);
  for (let x = 0; x < n; x++) {
    for (let y = 0; y < n; y++) f[y] = g[y * n + x];
    edt1d(f, n, d, v, z);
    for (let y = 0; y < n; y++) g[y * n + x] = d[y];
  }
  for (let y = 0; y < n; y++) {
    for (let x = 0; x < n; x++) f[x] = g[y * n + x];
    edt1d(f, n, d, v, z);
    for (let x = 0; x < n; x++) g[y * n + x] = d[x];
  }
  return g;
}

/**
 * Closing with a true disc of radius `r` (dilate, then erode). An exact
 * distance transform rather than a square kernel, which would cut
 * axis-aligned notches into diagonal blades.
 */
export function close(mask, n, r) {
  const r2 = r * r;
  const toInk = sqDistTo(mask, n, 1);
  const dilated = new Uint8Array(n * n);
  for (let i = 0; i < dilated.length; i++) dilated[i] = toInk[i] <= r2 ? 1 : 0;
  const toBackground = sqDistTo(dilated, n, 0);
  const closed = new Uint8Array(n * n);
  for (let i = 0; i < closed.length; i++) closed[i] = toBackground[i] > r2 ? 1 : 0;
  return closed;
}

/**
 * Fill enclosed background islands smaller than `maxArea` - pinholes the
 * closing left inside a blade. The centre of the mark is far larger and stays.
 */
export function fillPinholes(mask, n, maxArea) {
  const out = Uint8Array.from(mask);
  const seen = new Uint8Array(n * n);
  const stack = new Int32Array(n * n);
  const members = new Int32Array(n * n);
  for (let start = 0; start < n * n; start++) {
    if (out[start] || seen[start]) continue;
    let top = 0;
    let count = 0;
    let enclosed = true;
    stack[top++] = start;
    seen[start] = 1;
    while (top) {
      const p = stack[--top];
      members[count++] = p;
      const x = p % n;
      const y = (p - x) / n;
      if (x === 0 || y === 0 || x === n - 1 || y === n - 1) enclosed = false;
      const next = [
        x > 0 ? p - 1 : -1,
        x < n - 1 ? p + 1 : -1,
        y > 0 ? p - n : -1,
        y < n - 1 ? p + n : -1,
      ];
      for (const q of next) {
        if (q >= 0 && !out[q] && !seen[q]) {
          seen[q] = 1;
          stack[top++] = q;
        }
      }
    }
    if (enclosed && count < maxArea) for (let i = 0; i < count; i++) out[members[i]] = 1;
  }
  return out;
}

/**
 * Area-average an `n` x `n` mask down to `size`, as RGBA in `color`.
 * `sharpen` pushes partial coverage towards solid, as `render()` did for the
 * drawing itself: a blade edge straddling two pixel centres otherwise lands as
 * two half-lit ones.
 */
export function maskToImage(mask, n, size, { color = [255, 255, 255], sharpen = 1 } = {}) {
  const data = Buffer.alloc(size * size * 4);
  const s = n / size;
  for (let dy = 0; dy < size; dy++) {
    const y0 = dy * s;
    const y1 = y0 + s;
    for (let dx = 0; dx < size; dx++) {
      const x0 = dx * s;
      const x1 = x0 + s;
      let sum = 0;
      let weight = 0;
      for (let y = Math.floor(y0); y < Math.ceil(y1); y++) {
        const wy = Math.min(y + 1, y1) - Math.max(y, y0);
        if (wy <= 0) continue;
        for (let x = Math.floor(x0); x < Math.ceil(x1); x++) {
          const wx = Math.min(x + 1, x1) - Math.max(x, x0);
          if (wx <= 0) continue;
          sum += mask[y * n + x] * wx * wy;
          weight += wx * wy;
        }
      }
      let a = sum / weight;
      if (sharpen !== 1) a = Math.max(0, Math.min(1, (a - 0.5) * sharpen + 0.5));
      const o = (dy * size + dx) * 4;
      data[o] = color[0];
      data[o + 1] = color[1];
      data[o + 2] = color[2];
      data[o + 3] = Math.round(a * 255);
    }
  }
  return { w: size, h: size, data };
}
