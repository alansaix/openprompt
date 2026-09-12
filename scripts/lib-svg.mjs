// A polygon-only SVG rasteriser, enough for the icon artwork in
// src-tauri/icons/src/. Rendering each icon straight from vectors at its
// target pixel size is the whole point: resampling one large master is what
// makes small Windows icons look soft.
//
// Coverage is exact horizontally (spans are clipped analytically to pixel
// edges) and supersampled vertically, which at icon sizes is indistinguishable
// from an analytic rasteriser and far simpler to get right.

const SUBSAMPLES = 16;

/** Pull the fill colours, the viewBox and every polygon out of an SVG file. */
export function parseSvg(text) {
  const vb = /viewBox\s*=\s*"([^"]+)"/.exec(text);
  if (!vb) throw new Error('svg has no viewBox');
  const [vx, vy, vw, vh] = vb[1]
    .trim()
    .split(/[\s,]+/)
    .map(Number);

  // <style>.cls-1{fill:#fff;}</style>
  const classFill = {};
  for (const m of text.matchAll(/\.([\w-]+)\s*\{([^}]*)\}/g)) {
    const fill = /fill\s*:\s*([^;]+)/.exec(m[2]);
    if (fill) classFill[m[1]] = fill[1].trim();
  }

  const fillOf = tag => {
    const attr = /\sfill\s*=\s*"([^"]*)"/.exec(tag);
    if (attr) return attr[1].trim();
    const cls = /\sclass\s*=\s*"([^"]*)"/.exec(tag);
    if (cls) {
      for (const c of cls[1].trim().split(/\s+/)) if (classFill[c]) return classFill[c];
    }
    return '#000000'; // SVG default fill
  };

  const shapes = [];
  for (const m of text.matchAll(/<(rect|polygon)\b([^>]*)>/g)) {
    const [, kind, attrs] = m;
    const num = (name, dflt = 0) => {
      const a = new RegExp(`\\s${name}\\s*=\\s*"([^"]*)"`).exec(attrs);
      return a ? Number(a[1]) : dflt;
    };
    if (kind === 'rect') {
      const x = num('x');
      const y = num('y');
      const w = num('width');
      const h = num('height');
      shapes.push({
        kind,
        fill: fillOf(attrs),
        rings: [
          [
            [x, y],
            [x + w, y],
            [x + w, y + h],
            [x, y + h],
          ],
        ],
      });
    } else {
      const pts = /\spoints\s*=\s*"([^"]*)"/.exec(attrs);
      if (!pts) continue;
      const n = pts[1]
        .trim()
        .split(/[\s,]+/)
        .map(Number);
      const ring = [];
      for (let i = 0; i + 1 < n.length; i += 2) ring.push([n[i], n[i + 1]]);
      if (ring.length >= 3) shapes.push({ kind, fill: fillOf(attrs), rings: [ring] });
    }
  }
  return { vx, vy, vw, vh, shapes };
}

function signedArea(ring) {
  let a = 0;
  for (let i = 0, n = ring.length; i < n; i++) {
    const [x0, y0] = ring[i];
    const [x1, y1] = ring[(i + 1) % n];
    a += x0 * y1 - x1 * y0;
  }
  return a / 2;
}

/**
 * Coverage of a set of rings in one non-zero pass. Every ring is first wound
 * the same way, so shapes that abut share an edge cleanly (a per-shape pass
 * combined with max() would leave a seam there) and shapes that overlap still
 * reinforce rather than cancel.
 */
function coverage(rings, w, h, tf) {
  const edges = [];
  for (const ring of rings) {
    const r = signedArea(ring) < 0 ? [...ring].reverse() : ring;
    for (let i = 0, n = r.length; i < n; i++) {
      const a = tf(r[i]);
      const b = tf(r[(i + 1) % n]);
      if (a[1] !== b[1]) edges.push([a[0], a[1], b[0], b[1]]);
    }
  }
  const cov = new Float64Array(w * h);
  if (!edges.length) return cov;
  const xs = [];
  for (let py = 0; py < h; py++) {
    for (let s = 0; s < SUBSAMPLES; s++) {
      const y = py + (s + 0.5) / SUBSAMPLES;
      xs.length = 0;
      for (const [x0, y0, x1, y1] of edges) {
        if (y0 <= y ? y1 <= y : y1 > y) continue; // half-open: no double count
        xs.push([x0 + ((y - y0) / (y1 - y0)) * (x1 - x0), y1 > y0 ? 1 : -1]);
      }
      if (xs.length < 2) continue;
      xs.sort((a, b) => a[0] - b[0]);
      let wind = 0;
      for (let i = 0; i < xs.length - 1; i++) {
        wind += xs[i][1];
        if (wind === 0) continue;
        const xa = Math.max(0, xs[i][0]);
        const xb = Math.min(w, xs[i + 1][0]);
        if (xb <= xa) continue;
        for (let px = Math.floor(xa); px < Math.ceil(xb); px++) {
          const overlap = Math.min(px + 1, xb) - Math.max(px, xa);
          if (overlap > 0) cov[py * w + px] += overlap / SUBSAMPLES;
        }
      }
    }
  }
  return cov;
}

function parseColor(css) {
  const hex = css.replace('#', '');
  if (hex.length === 3) return [0, 1, 2].map(i => parseInt(hex[i] + hex[i], 16));
  if (hex.length === 6) return [0, 2, 4].map(i => parseInt(hex.slice(i, i + 2), 16));
  if (css === 'white') return [255, 255, 255];
  return [0, 0, 0];
}

/** Bounding box of the given shapes in user units. */
export function shapeBounds(shapes) {
  let x0 = Infinity;
  let y0 = Infinity;
  let x1 = -Infinity;
  let y1 = -Infinity;
  for (const s of shapes) {
    for (const ring of s.rings) {
      for (const [x, y] of ring) {
        if (x < x0) x0 = x;
        if (x > x1) x1 = x;
        if (y < y0) y0 = y;
        if (y > y1) y1 = y;
      }
    }
  }
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

/** One ring approximating a rounded rectangle; corners are fine at icon sizes. */
export function roundedRectRing(x, y, w, h, r, perCorner = 12) {
  const rad = Math.min(r, w / 2, h / 2);
  const ring = [];
  const corners = [
    [x + w - rad, y + rad, -Math.PI / 2], // top-right
    [x + w - rad, y + h - rad, 0], // bottom-right
    [x + rad, y + h - rad, Math.PI / 2], // bottom-left
    [x + rad, y + rad, Math.PI], // top-left
  ];
  for (const [cx, cy, start] of corners) {
    for (let i = 0; i <= perCorner; i++) {
      const a = start + (i / perCorner) * (Math.PI / 2);
      ring.push([cx + rad * Math.cos(a), cy + rad * Math.sin(a)]);
    }
  }
  return ring;
}

/**
 * Grow a coverage field by `radius` cells (a max filter over a disc). Used to
 * thicken strokes that would otherwise land under a pixel wide; applied on the
 * supersampled grid, so the result still anti-aliases cleanly.
 */
function dilateCoverage(cov, w, h, radius) {
  const R = Math.ceil(radius);
  const offsets = [];
  for (let dy = -R; dy <= R; dy++) {
    for (let dx = -R; dx <= R; dx++) {
      if (Math.hypot(dx, dy) <= radius) offsets.push([dx, dy]);
    }
  }
  const out = new Float64Array(w * h);
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      let m = 0;
      for (const [dx, dy] of offsets) {
        const nx = x + dx;
        const ny = y + dy;
        if (nx < 0 || ny < 0 || nx >= w || ny >= h) continue;
        const v = cov[ny * w + nx];
        if (v > m) m = v;
      }
      out[y * w + x] = m;
    }
  }
  return out;
}

function boxDown(cov, size, ss) {
  const out = new Float64Array(size * size);
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      let s = 0;
      for (let j = 0; j < ss; j++) {
        for (let i = 0; i < ss; i++) s += cov[(y * ss + j) * size * ss + x * ss + i];
      }
      out[y * size + x] = s / (ss * ss);
    }
  }
  return out;
}

/**
 * Render `shapes` into a `size` x `size` RGBA image.
 *
 * `fit` maps user units to pixels: `{ box }` fits that user-space box to the
 * canvas (optionally inset by `margin`), otherwise the viewBox fills it.
 * `recolor` overrides every shape's own fill, for the monochrome tray marks.
 * `dilate` (output pixels) thickens the drawing for the smallest sizes.
 * `sharpen` pushes partial coverage towards 0 or 1 (1 = off). A stroke that
 * lands between two pixel centres otherwise spreads itself as grey across
 * both, which is what reads as blur at 16-24px; this pulls it back onto one.
 */
export function render(svg, size, { fit, margin = 0, recolor, dilate = 0, sharpen = 1 } = {}) {
  const box = fit ?? { x: svg.vx, y: svg.vy, w: svg.vw, h: svg.vh };
  const inner = size * (1 - 2 * margin);
  const scale = Math.min(inner / box.w, inner / box.h);
  const ox = (size - box.w * scale) / 2 - box.x * scale;
  const oy = (size - box.h * scale) / 2 - box.y * scale;
  // Thickening needs a finer grid than the output to grow into.
  const ss = dilate > 0 ? 8 : 1;
  const tf = ([x, y]) => [(x * scale + ox) * ss, (y * scale + oy) * ss];

  const data = Buffer.alloc(size * size * 4);
  // Painter's algorithm: one coverage pass per fill colour, in document order.
  const groups = [];
  for (const s of svg.shapes) {
    const fill = recolor ?? s.fill;
    const last = groups[groups.length - 1];
    if (last && last.fill === fill) last.rings.push(...s.rings);
    else groups.push({ fill, rings: [...s.rings] });
  }
  for (const g of groups) {
    const [r, gr, b] = parseColor(g.fill);
    let cov = coverage(g.rings, size * ss, size * ss, tf);
    if (ss > 1) {
      if (dilate > 0) cov = dilateCoverage(cov, size * ss, size * ss, dilate * ss);
      cov = boxDown(cov, size, ss);
    }
    for (let i = 0; i < size * size; i++) {
      let a = Math.min(1, cov[i]);
      if (sharpen !== 1) a = Math.max(0, Math.min(1, (a - 0.5) * sharpen + 0.5));
      if (a <= 0) continue;
      const o = i * 4;
      const dst = data[o + 3] / 255;
      const out = a + dst * (1 - a);
      data[o] = Math.round((r * a + data[o] * dst * (1 - a)) / out);
      data[o + 1] = Math.round((gr * a + data[o + 1] * dst * (1 - a)) / out);
      data[o + 2] = Math.round((b * a + data[o + 2] * dst * (1 - a)) / out);
      data[o + 3] = Math.round(out * 255);
    }
  }
  return { w: size, h: size, data };
}

/** Source-over: draw `top` onto a copy of `base`. */
export function composite(base, top) {
  const data = Buffer.from(base.data);
  for (let i = 0; i < base.w * base.h; i++) {
    const o = i * 4;
    const a = top.data[o + 3] / 255;
    if (a <= 0) continue;
    const dst = data[o + 3] / 255;
    const out = a + dst * (1 - a);
    for (let c = 0; c < 3; c++) {
      data[o + c] = Math.round((top.data[o + c] * a + data[o + c] * dst * (1 - a)) / out);
    }
    data[o + 3] = Math.round(out * 255);
  }
  return { w: base.w, h: base.h, data };
}
