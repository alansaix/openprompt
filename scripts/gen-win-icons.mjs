// Regenerates the Windows-only icon assets:
//
//   src-tauri/icons/icon.ico   app icon (taskbar, title bar, alt-tab, installer)
//   public/menu-bar-<n>.png    tray marks at the exact sizes Windows asks for
//
// Both exist because `tauri icon` generates every platform from one macOS
// master. macOS wants ~10% transparent margin around the tile (the Dock
// assumes it); Windows does not, so the same art lands ~20% small next to
// other taskbar icons. And `tray-icon` hands Windows an HICON at whatever size
// the source PNG happens to be, so a 64px tray source gets crudely stretched
// down to the 16px the notification area draws - including its 1-bit mask,
// which is what makes the mark look broken rather than merely soft.
//
// Each output is rasterised from vectors straight at its final pixel size, so
// nothing here is ever resampled. Two pieces go into one:
//
//   tile   drawn here, matching app-icon.svg (the macOS master) so the two
//          platforms look like the same app - matte grey, rounded corners,
//          silver rim - but filling the canvas instead of insetting it.
//   glyph  the per-size drawings in icons/src.
//
// The macOS .icns and the Linux PNGs are deliberately left alone.
//
//   node scripts/gen-win-icons.mjs
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { encodeIco, encodePng } from './lib-png.mjs';
import { composite, parseSvg, render, roundedRectRing, shapeBounds } from './lib-svg.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const at = (...p) => path.join(root, ...p);

// Windows draws the app icon at 16/24/32 (100%), and at 1.25x-2x of those on
// scaled displays. Shipping each exact size avoids a shell-side resample.
//
// 32 LEADS ON PURPOSE. tauri-codegen builds the running window's icon from
// `entries()[0]` alone - one bitmap, whatever size happens to be first - and
// Windows then stretches that to every size it needs, so a 16px entry in front
// means a 16px bitmap blown up to fill a 24px taskbar button. 32 is the
// conventional ICON_BIG size and scales down cleanly; `apply_window_icons` in
// the Rust side then replaces both slots with exact-size icons anyway.
const ICO_SIZES = [32, 16, 20, 24, 30, 36, 40, 48, 64, 96, 128, 256];
// GetSystemMetrics(SM_CXSMICON) at 100/125/150/200% DPI.
const TRAY_SIZES = [16, 20, 24, 32];
// The tray mark keeps the proportions macOS already renders well.
const TRAY_FILL = 0.9375;
// How much of the tile the mark covers. The drawings place it at ~70%, which
// reads small in a taskbar button; this fills the tile the way the platform
// icons around it do.
const GLYPH_FILL = 0.82;

// Proportions lifted from app-icon.svg: an 824px tile with a 184px corner
// radius and an 11px rim.
const TILE = {
  fill: '#2C2C2E',
  // Deliberately darker than app-icon.svg's #8E8E93, which reads as a bright
  // silver line against a dark taskbar. Dark enough to sit back, light enough
  // to still hold the tile edge - below about #48484A it vanishes into the fill.
  rim: '#5A5A5F',
  radius: 184 / 824,
  rimWidth: 11 / 824,
  // Below ~40px the proportional rim falls under half a pixel and disappears
  // entirely; hold it at a visible minimum instead.
  rimMin: 0.5,
};

// What the mark needs to survive the pixel grid at each size.
//
// The four drawings are one shape at four scales, so the mark keeps ~0.65px
// strokes however small the icon gets, and a sub-pixel stroke is exactly what
// reads as blur: it spreads itself as grey over the two pixels it straddles.
// `dilate` thickens strokes back towards a pixel; `sharpen` pulls the partial
// coverage that is left back towards solid. Both are eased off as the icon
// gains room for real detail - overdone at 32px they merge the blades into a
// blob - and are off entirely from 48px up, where the art stands on its own.
const FIT = size =>
  size <= 20
    ? { dilate: 0.18, sharpen: 2.4 }
    : size <= 24
      ? { dilate: 0.18, sharpen: 1.8 }
      : size <= 32
        ? { dilate: 0.1, sharpen: 1.2 }
        : size <= 40
          ? { dilate: 0.08, sharpen: 1 }
          : { dilate: 0, sharpen: 1 };

const designs = [16, 32, 48, 128].map(px => ({
  px,
  svg: parseSvg(fs.readFileSync(at(`src-tauri/icons/src/icon-${px}.svg`), 'utf8')),
}));

/** The drawing tuned for this size, or the next one up when there is no match. */
function designFor(size) {
  return designs.find(d => d.px >= size) ?? designs[designs.length - 1];
}

/** Just the mark - the background rect in each source is replaced by `tile`. */
function glyphOf(design) {
  return design.svg.shapes.filter(s => s.kind !== 'rect');
}

/** Rim and fill as two stacked rounded rects, which beats stroking a path. */
function tile(size) {
  const rim = Math.max(size * TILE.rimWidth, TILE.rimMin);
  const r = size * TILE.radius;
  const shapes = [
    { kind: 'rect', fill: TILE.rim, rings: [roundedRectRing(0, 0, size, size, r)] },
    {
      kind: 'rect',
      fill: TILE.fill,
      rings: [roundedRectRing(rim, rim, size - 2 * rim, size - 2 * rim, Math.max(0, r - rim))],
    },
  ];
  return render({ vx: 0, vy: 0, vw: size, vh: size, shapes }, size);
}

function write(rel, buf, note) {
  fs.writeFileSync(at(rel), buf);
  console.log(`  ${rel.padEnd(30)} ${String(buf.length).padStart(6)} B  ${note}`);
}

// --- app icon -------------------------------------------------------------
console.log('app icon (grey tile, silver rim, full bleed):');
const icoImages = ICO_SIZES.map(size => {
  const d = designFor(size);
  const fit = FIT(size);
  const glyph = glyphOf(d);
  const mark = render({ ...d.svg, shapes: glyph }, size, {
    fit: shapeBounds(glyph),
    margin: (1 - GLYPH_FILL) / 2,
    recolor: '#ffffff',
    ...fit,
  });
  console.log(
    `  ${String(size).padStart(3)}px  icon-${String(d.px).padEnd(3)} ` +
      `dilate ${fit.dilate ? `+${fit.dilate.toFixed(2)}px` : '   none'}  sharpen ${fit.sharpen}`
  );
  return composite(tile(size), mark);
});
write('src-tauri/icons/icon.ico', encodeIco(icoImages), `${ICO_SIZES.length} sizes`);

// --- tray marks -----------------------------------------------------------
// Glyph only: an opaque tile would sit in the notification area as a black
// square among monochrome glyphs. White for a dark taskbar, black for a light
// one - Windows ignores template mode, so each is drawn in its own colour.
console.log('tray marks (glyph only, transparent):');
for (const [suffix, color] of [
  ['', '#000000'],
  ['-dark', '#ffffff'],
]) {
  for (const size of TRAY_SIZES) {
    const d = designFor(size);
    const glyph = glyphOf(d);
    // The mark fills far more of a tray icon than of a tile, so its strokes
    // start out thicker and need less thickening.
    const { dilate, sharpen } = FIT(size);
    const img = render({ ...d.svg, shapes: glyph }, size, {
      fit: shapeBounds(glyph),
      margin: (1 - TRAY_FILL) / 2,
      recolor: color,
      dilate: dilate * 0.7,
      sharpen,
    });
    write(`public/menu-bar${suffix}-${size}.png`, encodePng(img), `icon-${d.px}`);
  }
}
