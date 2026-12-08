// QR codes for a published mini app's link (docs/MINI-APPS-PLAN.md,
// Phase 5, "Share by QR code"). Made here, in the page, with no network
// call: `uqr` encodes the link at error-correction level M, and these
// helpers draw it as an SVG path for the panel and as pixels for the
// 1024 px PNG.
import { encode } from "uqr";

/** Modules of quiet zone around the code, as the QR spec asks. */
export const QUIET_ZONE = 4;

/** The PNG's width, for printing. */
export const PNG_SIZE = 1024;

export interface QrMatrix {
  /** Modules per side, quiet zone included. */
  size: number;
  /** `true` is dark. */
  dark: boolean[][];
}

/** `text` as a QR code at error-correction level M, with its quiet zone. */
export function qrMatrix(text: string): QrMatrix {
  const qr = encode(text, { ecc: "M", border: QUIET_ZONE });
  return { size: qr.size, dark: qr.data };
}

/** The dark modules as one SVG path, in module units (viewBox `0 0 size size`). */
export function qrPath(m: QrMatrix): string {
  let d = "";
  for (let y = 0; y < m.size; y++) {
    for (let x = 0; x < m.size; x++) {
      if (m.dark[y][x]) d += `M${x} ${y}h1v1h-1z`;
    }
  }
  return d;
}

/** The code drawn into a `px` × `px` square: whole pixels per module,
 * centred on white. Returns RGBA bytes, row by row. */
export function qrPixels(m: QrMatrix, px: number): Uint8ClampedArray {
  const scale = Math.max(1, Math.floor(px / m.size));
  const offset = Math.floor((px - scale * m.size) / 2);
  const out = new Uint8ClampedArray(px * px * 4).fill(255);
  for (let y = 0; y < m.size; y++) {
    for (let x = 0; x < m.size; x++) {
      if (!m.dark[y][x]) continue;
      for (let dy = 0; dy < scale; dy++) {
        const row = (offset + y * scale + dy) * px;
        for (let dx = 0; dx < scale; dx++) {
          const i = (row + offset + x * scale + dx) * 4;
          out[i] = out[i + 1] = out[i + 2] = 0;
        }
      }
    }
  }
  return out;
}

/** `link` with `?event=<slug>` (or any other prefill) added; never the
 * access code. */
export function linkWith(link: string, prefill: Record<string, string>): string {
  const url = new URL(link);
  for (const [k, v] of Object.entries(prefill)) {
    if (k === "_mc_code" || !v) continue;
    url.searchParams.set(k, v);
  }
  return url.toString();
}

/** An event's name as it goes in a link: `Gala Night` → `gala-night`
 * (the page matches it back, ignoring case). */
export function choiceSlug(text: string): string {
  return text
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{N}_]+/gu, "-")
    .replace(/^-+|-+$/g, "");
}

/** The PNG for printing: the code, with the app's name and the link
 * under it, `PNG_SIZE` px wide. Browser only (a canvas). */
export async function qrPng(link: string, name: string): Promise<Blob> {
  const m = qrMatrix(link);
  const qrSide = 832;
  const canvas = document.createElement("canvas");
  canvas.width = PNG_SIZE;
  canvas.height = PNG_SIZE;
  const ctx = canvas.getContext("2d")!;
  ctx.fillStyle = "#fff";
  ctx.fillRect(0, 0, PNG_SIZE, PNG_SIZE);
  const pixels = qrPixels(m, qrSide);
  ctx.putImageData(new ImageData(new Uint8ClampedArray(pixels), qrSide, qrSide), (PNG_SIZE - qrSide) / 2, 16);
  ctx.fillStyle = "#111";
  ctx.textAlign = "center";
  ctx.textBaseline = "alphabetic";
  ctx.font = "600 44px Inter, system-ui, sans-serif";
  ctx.fillText(fit(ctx, name, PNG_SIZE - 96), PNG_SIZE / 2, qrSide + 80);
  ctx.font = "28px ui-monospace, Menlo, monospace";
  ctx.fillStyle = "#333";
  ctx.fillText(fit(ctx, link, PNG_SIZE - 64), PNG_SIZE / 2, qrSide + 132);
  return new Promise((resolve, reject) =>
    canvas.toBlob((b) => (b ? resolve(b) : reject("Couldn't make the PNG")), "image/png"),
  );
}

/** `text`, shortened with … to fit `width`. */
function fit(ctx: CanvasRenderingContext2D, text: string, width: number): string {
  if (ctx.measureText(text).width <= width) return text;
  let t = text;
  while (t.length > 1 && ctx.measureText(`${t}…`).width > width) t = t.slice(0, -1);
  return `${t}…`;
}
