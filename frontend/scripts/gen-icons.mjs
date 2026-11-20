// Generates the Zef PWA app icons (PNG) without any external dependencies.
// Pure Node: draws a rounded dark-glass square with a red "Z" monogram and
// encodes a minimal RGBA PNG via zlib + CRC32.
import { deflateSync } from 'node:zlib'
import { writeFileSync, mkdirSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = dirname(fileURLToPath(import.meta.url))
const OUT = join(__dirname, '..', 'public', 'icons')

// ---- CRC32 ----
const CRC_TABLE = (() => {
  const t = new Uint32Array(256)
  for (let n = 0; n < 256; n++) {
    let c = n
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1
    t[n] = c >>> 0
  }
  return t
})()
function crc32(buf) {
  let c = 0xffffffff
  for (let i = 0; i < buf.length; i++) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8)
  return (c ^ 0xffffffff) >>> 0
}
function chunk(type, data) {
  const len = Buffer.alloc(4)
  len.writeUInt32BE(data.length)
  const typeBuf = Buffer.from(type, 'ascii')
  const crc = Buffer.alloc(4)
  crc.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])))
  return Buffer.concat([len, typeBuf, data, crc])
}

function encodePNG(width, height, rgba) {
  const sig = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])
  const ihdr = Buffer.alloc(13)
  ihdr.writeUInt32BE(width, 0)
  ihdr.writeUInt32BE(height, 4)
  ihdr[8] = 8 // bit depth
  ihdr[9] = 6 // RGBA
  // raw scanlines with filter byte 0
  const stride = width * 4
  const raw = Buffer.alloc((stride + 1) * height)
  for (let y = 0; y < height; y++) {
    raw[y * (stride + 1)] = 0
    rgba.copy(raw, y * (stride + 1) + 1, y * stride, (y + 1) * stride)
  }
  const idat = deflateSync(raw, { level: 9 })
  return Buffer.concat([
    sig,
    chunk('IHDR', ihdr),
    chunk('IDAT', idat),
    chunk('IEND', Buffer.alloc(0)),
  ])
}

function hex2rgb(hex) {
  const v = parseInt(hex.slice(1), 16)
  return [(v >> 16) & 255, (v >> 8) & 255, v & 255]
}

const lerp = (a, b, t) => a + (b - a) * t
const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v))

function render(size) {
  const N = size
  const px = Buffer.alloc(N * N * 4)

  const r = N * 0.21 // corner radius
  const half = N / 2

  const bg0 = hex2rgb('#23292b')
  const bg1 = hex2rgb('#070809')
  const red0 = hex2rgb('#e0233c')
  const red1 = hex2rgb('#8e0a1e')
  const sheen = [255, 255, 255]

  // Z geometry
  const barW = N * 0.48
  const barX0 = N / 2 - barW / 2
  const barX1 = N / 2 + barW / 2
  const topY0 = N * 0.30
  const topY1 = N * 0.41
  const botY0 = N * 0.59
  const botY1 = N * 0.70
  const diagA = { x: barX1, y: topY0 }
  const diagB = { x: barX0, y: botY1 }
  const diagW = N * 0.125
  const diag2 = (diagW * diagW) / 4

  function distToSegment(x, y) {
    const ax = diagA.x
    const ay = diagA.y
    const bx = diagB.x
    const by = diagB.y
    const dx = bx - ax
    const dy = by - ay
    const t = clamp(((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy || 1), 0, 1)
    const cx = ax + t * dx
    const cy = ay + t * dy
    return (x - cx) * (x - cx) + (y - cy) * (y - cy)
  }

  function inZ(x, y) {
    if (x >= barX0 && x <= barX1 && y >= topY0 && y <= topY1) return true
    if (x >= barX0 && x <= barX1 && y >= botY0 && y <= botY1) return true
    return distToSegment(x, y) <= diag2
  }

  for (let y = 0; y < N; y++) {
    for (let x = 0; x < N; x++) {
      const i = (y * N + x) * 4

      // rounded-rect mask with soft edge
      const dxc = Math.max(Math.abs(x + 0.5 - half) - (half - r), 0)
      const dyc = Math.max(Math.abs(y + 0.5 - half) - (half - r), 0)
      const dist = Math.sqrt(dxc * dxc + dyc * dyc)
      let alpha = 1
      if (dist > r) {
        alpha = clamp(r - dist + 1, 0, 1)
      }
      if (alpha <= 0.01) continue

      // background gradient (diagonal)
      const t = (x + y) / (2 * N)
      let rr = lerp(bg0[0], bg1[0], t)
      let gg = lerp(bg0[1], bg1[1], t)
      let bb = lerp(bg0[2], bg1[2], t)

      if (inZ(x, y)) {
        const zt = clamp((x - barX0) / barW, 0, 1)
        rr = lerp(red0[0], red1[0], zt)
        gg = lerp(red0[1], red1[1], zt)
        bb = lerp(red0[2], red1[2], zt)
        // simple glow
        const glow = clamp(1 - distToSegment(x, y) / (diag2 * 8), 0, 0.5)
        rr = lerp(rr, red0[0], glow)
        gg = lerp(gg, red0[1], glow)
        bb = lerp(bb, red0[2], glow)
      } else {
        // subtle top-left sheen for glass look
        const sheenT = clamp(1 - (x + y) / (N * 1.4), 0, 0.6)
        const sheenA = sheenT * 0.05
        rr = lerp(rr, sheen[0], sheenA)
        gg = lerp(gg, sheen[1], sheenA)
        bb = lerp(bb, sheen[2], sheenA)
      }

      px[i] = Math.round(clamp(rr, 0, 255))
      px[i + 1] = Math.round(clamp(gg, 0, 255))
      px[i + 2] = Math.round(clamp(bb, 0, 255))
      px[i + 3] = Math.round(alpha * 255)
    }
  }
  return px
}

mkdirSync(OUT, { recursive: true })
for (const size of [180, 192, 512]) {
  const data = encodePNG(size, size, render(size))
  const file = join(OUT, `icon-${size}.png`)
  writeFileSync(file, data)
  console.log('wrote', file, data.length, 'bytes')
}
