// xwd-drawn.mjs <Xvfb_screen0>: says whether the framebuffer file of Xvfb (-fbdir) shows a drawn window, not one colour.
// Exit 0 and one line when it does; exit 1 and the reason when not; exit 6 (NOT MEASURED) when the file cannot be read as XWD.
import { readFileSync } from 'node:fs';

const file = process.argv[2];
let buf;
try {
  buf = readFileSync(file);
} catch (e) {
  console.log(`NOT MEASURED: ${file}: ${e.message}`);
  process.exit(6);
}
const u32 = (i) => buf.readUInt32BE(i * 4);
const headerSize = u32(0);
const [width, height, bpp, perLine, ncolors] = [u32(4), u32(5), u32(11), u32(12), u32(19)];
if (u32(1) !== 7 || bpp !== 32 || headerSize < 100 || width < 1 || height < 1) {
  console.log(`NOT MEASURED: ${file} is not a 32-bit XWD file (version ${u32(1)}, ${bpp} bpp)`);
  process.exit(6);
}
const start = headerSize + ncolors * 12;
if (buf.length < start + perLine * height) {
  console.log(`NOT MEASURED: ${file} is shorter than its header says`);
  process.exit(6);
}
const little = u32(7) === 0;
const counts = new Map();
for (let y = 0; y < height; y++) {
  for (let x = 0; x < width; x++) {
    const at = start + y * perLine + x * 4;
    const px = little ? buf.readUInt32LE(at) : buf.readUInt32BE(at);
    counts.set(px, (counts.get(px) ?? 0) + 1);
  }
}
const total = width * height;
const top = Math.max(...counts.values());
const other = ((total - top) / total) * 100;
const line = `${width}x${height}: ${counts.size} colours, ${other.toFixed(1)}% of the pixels differ from the commonest colour`;
if (counts.size < 64 || other < 5) {
  console.log(`BLANK: ${line}`);
  process.exit(1);
}
console.log(`DRAWN: ${line}`);
