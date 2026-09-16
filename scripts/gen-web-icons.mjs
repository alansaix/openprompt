// Writes the website's favicons and app icons from the desktop app icon, so
// the site's tab, bookmark and home-screen icons match the app:
//
//   favicon.ico                     16/32/48  tile with rim, full bleed
//   favicon-16x16.png, -32x32.png             the same tile, one per size
//   android-chrome-192x192.png, -512x512.png  the same tile ("any" purpose)
//   apple-touch-icon.png            180       square plate - iOS rounds it
//   maskable-512x512.png            512       square plate, mark inside the
//                                             80% safe zone Android crops to
//
//   node scripts/gen-web-icons.mjs [public dir]   (default ../openprompt-web/public)
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { appIcon } from './lib-app-icon.mjs';
import { encodeIco, encodePng } from './lib-png.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const out = path.resolve(process.argv[2] ?? path.join(root, '..', 'openprompt-web', 'public'));
if (!fs.existsSync(out)) {
  console.error(`No such directory: ${out}`);
  process.exit(1);
}

// The mark's share of a square plate. Android keeps a centred circle 80% wide,
// so the mark's box has to sit well inside it.
const MASKABLE_FILL = 0.56;
// iOS rounds the plate itself and adds no margin; a little less than the tile's
// fill keeps the mark off its corners.
const APPLE_FILL = 0.72;

function write(name, buf, note) {
  fs.writeFileSync(path.join(out, name), buf);
  console.log(`  ${name.padEnd(28)} ${String(buf.length).padStart(6)} B  ${note}`);
}

console.log(`web icons -> ${out}`);
write('favicon.ico', encodeIco([32, 16, 48].map(s => appIcon(s))), '32/16/48px');
for (const s of [16, 32]) write(`favicon-${s}x${s}.png`, encodePng(appIcon(s)), 'tile');
for (const s of [192, 512]) {
  write(`android-chrome-${s}x${s}.png`, encodePng(appIcon(s)), 'tile');
}
write(
  'apple-touch-icon.png',
  encodePng(appIcon(180, { square: true, glyphFill: APPLE_FILL })),
  'square plate'
);
write(
  'maskable-512x512.png',
  encodePng(appIcon(512, { square: true, glyphFill: MASKABLE_FILL })),
  'square plate, safe zone'
);
