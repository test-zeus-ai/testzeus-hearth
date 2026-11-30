// Draws simple fake screens and encodes them as JPEG, for the mock MJPEG live view.
import jpeg from "jpeg-js";

type RGB = [number, number, number];

export interface Screen {
  width: number;
  height: number;
}

export const BROWSER_SCREEN: Screen = { width: 640, height: 400 };
export const DEVICE_SCREEN: Screen = { width: 300, height: 640 };
const FRAMES = 24;

class Canvas {
  readonly data: Buffer;
  constructor(
    readonly width: number,
    readonly height: number,
  ) {
    this.data = Buffer.alloc(width * height * 4, 255);
  }

  rect(x: number, y: number, w: number, h: number, c: RGB): void {
    const x0 = Math.max(0, Math.floor(x));
    const y0 = Math.max(0, Math.floor(y));
    const x1 = Math.min(this.width, Math.floor(x + w));
    const y1 = Math.min(this.height, Math.floor(y + h));
    for (let yy = y0; yy < y1; yy++) {
      for (let xx = x0; xx < x1; xx++) {
        const i = (yy * this.width + xx) * 4;
        this.data[i] = c[0];
        this.data[i + 1] = c[1];
        this.data[i + 2] = c[2];
        this.data[i + 3] = 255;
      }
    }
  }

  circle(cx: number, cy: number, r: number, c: RGB): void {
    for (let yy = Math.floor(cy - r); yy <= cy + r; yy++) {
      for (let xx = Math.floor(cx - r); xx <= cx + r; xx++) {
        if (xx < 0 || yy < 0 || xx >= this.width || yy >= this.height) continue;
        if ((xx - cx) ** 2 + (yy - cy) ** 2 > r * r) continue;
        const i = (yy * this.width + xx) * 4;
        this.data[i] = c[0];
        this.data[i + 1] = c[1];
        this.data[i + 2] = c[2];
      }
    }
  }

  encode(): Buffer {
    return jpeg.encode({ data: this.data, width: this.width, height: this.height }, 70).data;
  }
}

const CREAM: RGB = [247, 241, 230];
const PAPER: RGB = [255, 250, 242];
const WOOD: RGB = [226, 213, 192];
const INK: RGB = [42, 36, 32];
const SOFT: RGB = [190, 178, 162];
const EMBER: RGB = [232, 89, 12];
const GOLD: RGB = [255, 182, 72];

function hash(s: string): number {
  let h = 0;
  for (const ch of s) h = (h * 31 + ch.charCodeAt(0)) >>> 0;
  return h;
}

function browserFrame(seed: number, f: number): Buffer {
  const { width: w, height: h } = BROWSER_SCREEN;
  const c = new Canvas(w, h);
  c.rect(0, 0, w, h, CREAM);
  c.rect(0, 0, w, 36, WOOD);
  c.circle(18, 18, 5, EMBER);
  c.circle(34, 18, 5, GOLD);
  c.rect(60, 9, w - 120, 18, PAPER);
  c.rect(72, 15, 140 + (seed % 120), 6, SOFT);
  c.rect(40, 64, 260 + (seed % 80), 22, INK);
  for (let i = 0; i < 4; i++) c.rect(40, 104 + i * 18, 420 - ((seed >> i) % 140), 8, SOFT);
  const cards = 3;
  for (let i = 0; i < cards; i++) {
    const x = 40 + i * 190;
    c.rect(x, 200, 170, 140, PAPER);
    c.rect(x, 200, 170, 70, i === seed % cards ? EMBER : WOOD);
    c.rect(x + 12, 284, 120, 8, SOFT);
    c.rect(x + 12, 300, 80, 8, SOFT);
  }
  const t = (f / FRAMES) * Math.PI * 2;
  const cx = w / 2 + Math.cos(t) * 200;
  const cy = 260 + Math.sin(t * 2) * 60;
  c.circle(cx, cy, 9, GOLD);
  c.circle(cx, cy, 5, EMBER);
  return c.encode();
}

function deviceFrame(seed: number, f: number): Buffer {
  const { width: w, height: h } = DEVICE_SCREEN;
  const c = new Canvas(w, h);
  c.rect(0, 0, w, h, CREAM);
  c.rect(0, 0, w, 24, INK);
  c.rect(0, 24, w, 70, EMBER);
  c.rect(20, 50, 130 + (seed % 60), 16, PAPER);
  const scroll = (f * 4) % 80;
  for (let i = 0; i < 8; i++) {
    const y = 110 + i * 80 - scroll;
    c.rect(16, y, w - 32, 66, PAPER);
    c.circle(48, y + 33, 18, i % 3 === seed % 3 ? GOLD : WOOD);
    c.rect(78, y + 20, 150 - ((seed >> i) % 60), 8, INK);
    c.rect(78, y + 38, 110, 6, SOFT);
  }
  c.rect(0, h - 56, w, 56, WOOD);
  c.rect(w / 2 - 40, h - 14, 80, 5, INK);
  return c.encode();
}

const cache = new Map<string, Buffer[]>();

/** A looping set of frames for a session; the id picks the colours and layout. */
export function framesFor(id: string, device: boolean): Buffer[] {
  const key = `${device ? "d" : "b"}:${hash(id) % 8}`;
  let frames = cache.get(key);
  if (!frames) {
    const seed = hash(id) % 8;
    frames = Array.from({ length: FRAMES }, (_, f) => (device ? deviceFrame(seed, f) : browserFrame(seed, f)));
    cache.set(key, frames);
  }
  return frames;
}
