// Regenerates the Windows-only icon assets:
//
//   src-tauri/icons/icon.ico             app icon (taskbar, alt-tab, installer)
//   public/tray-app-<n>.png              Windows tray, the app icon at each size
//   public/menu-bar-<n>.png              macOS/Linux tray marks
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
// Every app icon is the tile, drawn here, with the mark on top:
//
//   tile   matches app-icon.svg (the macOS master) so the two platforms look
//          like the same app - matte grey, rounded corners, a rim - but fills
//          the canvas instead of insetting it.
//   mark   icons/src/icon-128.svg, rasterised as drawn straight at each final
//          size, so the desktop, taskbar, Start and the installer all show the
//          one drawing.
//
// The tray marks are the one exception. Glyph-only and 32px at most, they use a
// compact mark whose strokes are fused into solid blades (lib-morph.mjs), which
// holds together as one clean shape in the notification area.
//
// The macOS .icns and the Linux PNGs are deliberately left alone.
//
//   node scripts/gen-win-icons.mjs
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { close, fillPinholes, maskFromImage, maskToImage } from './lib-morph.mjs';
import { encodeIco, encodePng } from './lib-png.mjs';
import { GLYPH_FILL, appIcon, glyph, placement } from './lib-app-icon.mjs';
import { render } from './lib-svg.mjs';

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
// The compact tray mark: the canvas the fusing runs on, and the closing radius
// as a share of it at the mark's own size - 8px on 512 at GLYPH_FILL, the
// strength that was signed off. Much less leaves the strokes' slits as noise at
// 16-24px; much more rounds the blades into a gear.
const WORK = 512;
const FUSE = 8 / (WORK * GLYPH_FILL);
// A fused blade edge that straddles two pixel centres lands as two half-lit
// ones; pull coverage back towards solid, less as the mark gains room.
const SHARPEN = size => (size <= 20 ? 2.4 : size <= 24 ? 1.8 : size <= 32 ? 1.2 : 1);

/** The fused compact mark as a WORK-sized mask, laid out to cover `fill` of its canvas. */
function compactMask(fill) {
  const drawn = maskFromImage(render(glyph, WORK, placement(fill)));
  let ink = 0;
  for (const m of drawn) ink += m;
  // Anything still enclosed and under 2% of the ink is a gap the closing did
  // not quite reach, not part of the mark.
  return fillPinholes(close(drawn, WORK, FUSE * WORK * fill), WORK, Math.round(ink * 0.02));
}

function write(rel, buf, note) {
  fs.writeFileSync(at(rel), buf);
  console.log(`  ${rel.padEnd(30)} ${String(buf.length).padStart(6)} B  ${note}`);
}

// --- app icon -------------------------------------------------------------
console.log('app icon (grey tile, rim, full bleed, drawing as drawn):');
write(
  'src-tauri/icons/icon.ico',
  encodeIco(ICO_SIZES.map(size => appIcon(size))),
  `${ICO_SIZES.join('/')}px`
);

// --- installer logos ------------------------------------------------------
// The NSIS and WiX installers draw their artwork from fixed-size BMPs, which
// installer/make-artwork.ps1 lays out (it needs GDI+ for the text). It places
// these 1:1, so each is rendered here at exactly the size it lands at - 44px in
// the header/banner strips, 88px on the welcome and finish panels.
console.log('installer logos (placed 1:1 by installer/make-artwork.ps1):');
for (const size of [44, 88]) {
  write(`src-tauri/installer/logo-${size}.png`, encodePng(appIcon(size)), 'drawing as drawn');
}

// --- tray: the app icon, at the sizes the notification area asks for --------
// Same tile as the taskbar and the installer. A glyph-only mark read as a
// different app next to that icon.
console.log('tray app icon:');
for (const size of TRAY_SIZES) {
  write(`public/tray-app-${size}.png`, encodePng(appIcon(size)), 'app icon');
}

// --- tray marks -----------------------------------------------------------
// Glyph only: an opaque tile would sit in the notification area as a black
// square among monochrome glyphs. White for a dark taskbar, black for a light
// one - Windows ignores template mode, so each is drawn in its own colour.
console.log('tray marks (compact mark, glyph only, transparent):');
const trayMask = compactMask(TRAY_FILL);
for (const [suffix, color] of [
  ['', [0, 0, 0]],
  ['-dark', [255, 255, 255]],
]) {
  for (const size of TRAY_SIZES) {
    const img = maskToImage(trayMask, WORK, size, { color, sharpen: SHARPEN(size) });
    write(`public/menu-bar${suffix}-${size}.png`, encodePng(img), `sharpen ${SHARPEN(size)}`);
  }
}
