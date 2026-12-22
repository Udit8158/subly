#!/usr/bin/env node
// Renders icon.svg and icon-small.svg into Subly.icns.
//
//   node packaging/make-icon.js
//
// Only needed after changing the artwork; the result is committed. Requires
// Playwright with Chromium, and works on any system.

const fs = require("node:fs");
const path = require("node:path");
const zlib = require("node:zlib");
const { chromium } = require("playwright");

const large = fs.readFileSync(path.join(__dirname, "icon.svg"), "utf8");
const small = fs.readFileSync(path.join(__dirname, "icon-small.svg"), "utf8");

// [icns type, pixels, artwork]. macOS wants the two smallest as raw pixels.
const ENTRIES = [
  ["ic04", 16, small], // 16 pt
  ["ic11", 32, small], // 16 pt @2x
  ["ic05", 32, small], // 32 pt
  ["ic12", 64, large], // 32 pt @2x
  ["ic07", 128, large],
  ["ic13", 256, large], // 128 pt @2x
  ["ic08", 256, large],
  ["ic14", 512, large], // 256 pt @2x
  ["ic09", 512, large],
  ["ic10", 1024, large], // 512 pt @2x
];
const RAW = new Set(["ic04", "ic05"]);

/** 8-bit RGBA pixels of a PNG (non-interlaced, which Chromium always writes). */
function decodePng(png) {
  const width = png.readUInt32BE(16);
  const height = png.readUInt32BE(20);
  const channels = { 2: 3, 6: 4 }[png[25]];
  if (png[24] !== 8 || !channels) throw new Error("unexpected PNG format");
  const idat = [];
  for (let at = 8; at < png.length; ) {
    const length = png.readUInt32BE(at);
    if (png.toString("latin1", at + 4, at + 8) === "IDAT") idat.push(png.subarray(at + 8, at + 8 + length));
    at += 12 + length;
  }
  const data = zlib.inflateSync(Buffer.concat(idat));
  const stride = width * channels;
  const rows = Buffer.alloc(stride * height);
  for (let y = 0; y < height; y++) {
    const filter = data[y * (stride + 1)];
    for (let x = 0; x < stride; x++) {
      const a = x >= channels ? rows[y * stride + x - channels] : 0;
      const b = y ? rows[(y - 1) * stride + x] : 0;
      const c = x >= channels && y ? rows[(y - 1) * stride + x - channels] : 0;
      const p = a + b - c;
      const [pa, pb, pc] = [Math.abs(p - a), Math.abs(p - b), Math.abs(p - c)];
      const paeth = pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
      rows[y * stride + x] = data[y * (stride + 1) + 1 + x] + [0, a, b, (a + b) >> 1, paeth][filter];
    }
  }
  const rgba = Buffer.alloc(width * height * 4, 255);
  for (let i = 0; i < width * height; i++) rows.copy(rgba, i * 4, i * channels, (i + 1) * channels);
  return rgba;
}

/** Apple's run-length encoding for one colour channel. */
function pack(bytes) {
  const out = [];
  let literals = [];
  const flush = () => {
    if (literals.length) out.push(literals.length - 1, ...literals);
    literals = [];
  };
  for (let i = 0; i < bytes.length; ) {
    let run = 1;
    while (run < 130 && bytes[i + run] === bytes[i]) run++;
    if (run >= 3) {
      flush();
      out.push(0x80 + run - 3, bytes[i]);
      i += run;
    } else {
      literals.push(bytes[i++]);
      if (literals.length === 128) flush();
    }
  }
  flush();
  return Buffer.from(out);
}

function rawPixels(png) {
  const rgba = decodePng(png);
  const channel = (c) => pack(rgba.filter((_, i) => i % 4 === c));
  return Buffer.concat([Buffer.from("ARGB"), channel(3), channel(0), channel(1), channel(2)]);
}

(async () => {
  const browser = await chromium.launch();
  const chunks = [];
  for (const [type, size, svg] of ENTRIES) {
    const page = await browser.newPage({ viewport: { width: size, height: size }, deviceScaleFactor: 1 });
    await page.setContent(`<style>*{margin:0}svg{display:block;width:${size}px;height:${size}px}</style>${svg}`);
    const png = await page.screenshot({ omitBackground: true });
    await page.close();
    const body = RAW.has(type) ? rawPixels(png) : png;
    const header = Buffer.alloc(8);
    header.write(type, 0, "latin1");
    header.writeUInt32BE(body.length + 8, 4);
    chunks.push(header, body);
  }
  await browser.close();
  const body = Buffer.concat(chunks);
  const header = Buffer.alloc(8);
  header.write("icns", 0, "latin1");
  header.writeUInt32BE(body.length + 8, 4);
  const out = path.join(__dirname, "Subly.icns");
  fs.writeFileSync(out, Buffer.concat([header, body]));
  console.log(`${out}: ${(body.length / 1024).toFixed(0)} KB`);
})();
