// PNG and .ico encoding for the icon generator. No dependencies: this runs
// from a plain `node scripts/gen-win-icons.mjs` on any dev machine, and the
// alternative (sharp / ImageMagick) is a toolchain the repo does not
// otherwise need.
import zlib from 'node:zlib';

const CRC = (() => {
  const t = new Int32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c;
  }
  return t;
})();

function crc32(buf) {
  let c = -1;
  for (let i = 0; i < buf.length; i++) c = CRC[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ -1) >>> 0;
}

export function encodePng({ w, h, data }) {
  const raw = Buffer.alloc(h * (w * 4 + 1));
  for (let y = 0; y < h; y++) {
    raw[y * (w * 4 + 1)] = 0;
    data.copy(raw, y * (w * 4 + 1) + 1, y * w * 4, (y + 1) * w * 4);
  }
  const chunk = (type, body) => {
    const b = Buffer.alloc(8 + body.length + 4);
    b.writeUInt32BE(body.length, 0);
    b.write(type, 4, 'ascii');
    body.copy(b, 8);
    b.writeUInt32BE(crc32(b.subarray(4, 8 + body.length)), 8 + body.length);
    return b;
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8;
  ihdr[9] = 6;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', ihdr),
    chunk('IDAT', zlib.deflateSync(raw, { level: 9 })),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

function dibEntry(img) {
  const { w, h, data } = img;
  const header = Buffer.alloc(40);
  header.writeUInt32LE(40, 0);
  header.writeInt32LE(w, 4);
  header.writeInt32LE(h * 2, 8); // XOR bitmap + AND mask, per the ICO spec
  header.writeUInt16LE(1, 12);
  header.writeUInt16LE(32, 14);
  const xor = Buffer.alloc(w * h * 4);
  const maskStride = Math.ceil(w / 32) * 4;
  const and = Buffer.alloc(maskStride * h);
  for (let y = 0; y < h; y++) {
    const srcY = h - 1 - y; // DIB rows run bottom-up
    for (let x = 0; x < w; x++) {
      const s = (srcY * w + x) * 4;
      const d = (y * w + x) * 4;
      xor[d] = data[s + 2];
      xor[d + 1] = data[s + 1];
      xor[d + 2] = data[s];
      xor[d + 3] = data[s + 3];
      // Legacy paths that ignore the alpha channel still read this mask; a
      // fully transparent pixel has to be marked or it renders black.
      if (data[s + 3] === 0) and[y * maskStride + (x >> 3)] |= 0x80 >> (x & 7);
    }
  }
  header.writeUInt32LE(xor.length + and.length, 20);
  return Buffer.concat([header, xor, and]);
}

/** Multi-size .ico: DIB below 64px, PNG at and above it. */
export function encodeIco(images) {
  const bodies = images.map(img => (img.w >= 64 ? encodePng(img) : dibEntry(img)));
  const head = Buffer.alloc(6 + images.length * 16);
  head.writeUInt16LE(0, 0);
  head.writeUInt16LE(1, 2);
  head.writeUInt16LE(images.length, 4);
  let offset = head.length;
  images.forEach((img, i) => {
    const o = 6 + i * 16;
    head[o] = img.w >= 256 ? 0 : img.w;
    head[o + 1] = img.h >= 256 ? 0 : img.h;
    head.writeUInt16LE(1, o + 4);
    head.writeUInt16LE(32, o + 6);
    head.writeUInt32LE(bodies[i].length, o + 8);
    head.writeUInt32LE(offset, o + 12);
    offset += bodies[i].length;
  });
  return Buffer.concat([head, ...bodies]);
}
