// Regenerates the Windows-only icon assets:
//
//   src-tauri/icons/icon.ico             app icon (taskbar, alt-tab, installer)
//   public/menu-bar-<n>.png              tray marks at the sizes Windows asks for
//   src-tauri/installer/logo-<n>.png     logos for installer/make-artwork.ps1
//
// Both exist because `tauri icon` generates every platform from one macOS
// master. macOS wants ~10% transparent margin around the tile (the Dock
// assumes it); Windows does not, so the same art lands ~20% small next to
// other taskbar icons. And `tray-icon` hands Windows an HICON at whatever size
// the source PNG happens to be, so a 64px tray source gets crudely stretched
// down to the 16px the notification area draws - including its 1-bit mask,
// which is what makes the mark look broken rather than merely soft.
//
// Every output is the tile, drawn here, with the mark on top:
//
//   tile   matches app-icon.svg (the macOS master) so the two platforms look
//          like the same app - matte grey, rounded corners, a rim - but fills
//          the canvas instead of insetting it.
//   mark   icons/src/icon-128.svg. Above SIMPLIFIED_MAX it is rasterised as
//          drawn, straight at the final size. At and below it, the drawing's
//          strokes are first fused into solid blades (lib-morph.mjs): they are
//          narrower than a pixel there, and left as drawn they blur into a
//          different shape at every size.
//
// The macOS .icns and the Linux PNGs are deliberately left alone.
//
//   node scripts/gen-win-icons.mjs
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { close, fillPinholes, maskFromImage, maskToImage } from './lib-morph.mjs';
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
// means a 16px bitmap blown up to fill a 24px taskbar button. The app clears
// that icon at startup (`hide_title_bar_icon`), after which the taskbar reads
// this group straight from the exe - but anything that sees the window before
// then, or reads the file the same naive way, still gets a clean 32.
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

// The simplified mark covers the sizes Windows uses for the taskbar, Start,
// the title bar and the tray - 16 to 40px across display scaling - where the
// drawing's strokes fall under a pixel. From 44px up (the installer header, the
// desktop's 48px and everything larger) the drawing holds, and is used as drawn.
const SIMPLIFIED_MAX = 40;
// Canvas the fusing runs on, and the closing radius as a share of it at the
// mark's own size - 8px on 512 at GLYPH_FILL, the strength that was signed off.
// Much less leaves the strokes' slits as noise at 16-24px; much more rounds
// the blades into a gear.
const WORK = 512;
const FUSE = 8 / (WORK * GLYPH_FILL);
// A fused blade edge that straddles two pixel centres lands as two half-lit
// ones; pull coverage back towards solid, less as the icon gains room.
const SHARPEN = size => (size <= 20 ? 2.4 : size <= 24 ? 1.8 : size <= 32 ? 1.2 : 1);

const drawing = parseSvg(fs.readFileSync(at('src-tauri/icons/src/icon-128.svg'), 'utf8'));
// Just the mark - the source's background rect is replaced by `tile`.
const glyph = { ...drawing, shapes: drawing.shapes.filter(s => s.kind !== 'rect') };
const placement = fill => ({
  fit: shapeBounds(glyph.shapes),
  margin: (1 - fill) / 2,
  recolor: '#ffffff',
});

/** The fused mark as a WORK-sized mask, laid out to cover `fill` of its canvas. */
function simplifiedMask(fill) {
  const drawn = maskFromImage(render(glyph, WORK, placement(fill)));
  let ink = 0;
  for (const m of drawn) ink += m;
  // Anything still enclosed and under 2% of the ink is a gap the closing did
  // not quite reach, not part of the mark.
  return fillPinholes(close(drawn, WORK, FUSE * WORK * fill), WORK, Math.round(ink * 0.02));
}
const tileMask = simplifiedMask(GLYPH_FILL);
const trayMask = simplifiedMask(TRAY_FILL);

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

/** Tile plus mark at one size - the app icon as every Windows surface draws it. */
function appIcon(size) {
  const mark =
    size <= SIMPLIFIED_MAX
      ? maskToImage(tileMask, WORK, size, { sharpen: SHARPEN(size) })
      : render(glyph, size, placement(GLYPH_FILL));
  return composite(tile(size), mark);
}

const describe = size =>
  size <= SIMPLIFIED_MAX ? `simplified mark, sharpen ${SHARPEN(size)}` : 'full drawing';

function write(rel, buf, note) {
  fs.writeFileSync(at(rel), buf);
  console.log(`  ${rel.padEnd(30)} ${String(buf.length).padStart(6)} B  ${note}`);
}

// --- app icon -------------------------------------------------------------
console.log('app icon (grey tile, rim, full bleed):');
const icoImages = ICO_SIZES.map(size => {
  console.log(`  ${String(size).padStart(3)}px  ${describe(size)}`);
  return appIcon(size);
});
write('src-tauri/icons/icon.ico', encodeIco(icoImages), `${ICO_SIZES.length} sizes`);

// --- installer logos ------------------------------------------------------
// The NSIS and WiX installers draw their artwork from fixed-size BMPs, which
// installer/make-artwork.ps1 lays out (it needs GDI+ for the text). It places
// these 1:1, so each is rendered here at exactly the size it lands at - 44px in
// the header/banner strips, 88px on the welcome and finish panels.
console.log('installer logos (placed 1:1 by installer/make-artwork.ps1):');
for (const size of [44, 88]) {
  write(`src-tauri/installer/logo-${size}.png`, encodePng(appIcon(size)), describe(size));
}

// --- tray marks -----------------------------------------------------------
// Glyph only: an opaque tile would sit in the notification area as a black
// square among monochrome glyphs. White for a dark taskbar, black for a light
// one - Windows ignores template mode, so each is drawn in its own colour.
// Every tray size is small, so every one is the simplified mark, matching the
// app icon beside it on the taskbar.
console.log('tray marks (glyph only, transparent):');
for (const [suffix, color] of [
  ['', [0, 0, 0]],
  ['-dark', [255, 255, 255]],
]) {
  for (const size of TRAY_SIZES) {
    const img = maskToImage(trayMask, WORK, size, { color, sharpen: SHARPEN(size) });
    write(`public/menu-bar${suffix}-${size}.png`, encodePng(img), describe(size));
  }
}
