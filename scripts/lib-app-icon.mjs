// The app icon as the Windows and web generators draw it: the tile from
// app-icon.svg (matte grey, rounded corners, a rim) filling the canvas, with
// the mark from icons/src/icon-128.svg rasterised on top at each final size.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { composite, parseSvg, render, roundedRectRing, shapeBounds } from './lib-svg.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

// How much of the tile the mark covers. The drawings place it at ~70%, which
// reads small in a taskbar button; this fills the tile the way the platform
// icons around it do.
export const GLYPH_FILL = 0.82;

// Proportions lifted from app-icon.svg: an 824px tile with a 184px corner
// radius and an 11px rim.
export const TILE = {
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

const drawing = parseSvg(
  fs.readFileSync(path.join(root, 'src-tauri/icons/src/icon-128.svg'), 'utf8')
);
// Just the mark - the source's background rect is replaced by `tile`.
export const glyph = { ...drawing, shapes: drawing.shapes.filter(s => s.kind !== 'rect') };
export const placement = fill => ({
  fit: shapeBounds(glyph.shapes),
  margin: (1 - fill) / 2,
  recolor: '#ffffff',
});

/**
 * Rim and fill as two stacked rounded rects, which beats stroking a path.
 * `square` drops the corners and the rim - a full-bleed plate for surfaces
 * that cut their own shape (iOS home screen, Android maskable icons).
 */
export function tile(size, { square = false } = {}) {
  const rim = square ? 0 : Math.max(size * TILE.rimWidth, TILE.rimMin);
  const r = square ? 0 : size * TILE.radius;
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

/** Tile plus the drawing at one size - the app icon as every Windows surface draws it. */
export function appIcon(size, { square = false, glyphFill = GLYPH_FILL } = {}) {
  return composite(tile(size, { square }), render(glyph, size, placement(glyphFill)));
}
