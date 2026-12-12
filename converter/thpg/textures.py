"""THPG textures: .tex directories, DXT decoding and PNG writing."""
import struct
import zlib

TEX_MAGIC = b'\xfa\xce\xca\xa7'
DXT5 = 0x88  # descriptor format byte; 0x86 = DXT1
USAGE_NORMAL, USAGE_ENV = 1, 4
WORLD_SIZE = 1024  # zone-wide top-down maps (lightmap atlases) are the only textures this large


class Texture:
    __slots__ = ('key', 'w', 'h', 'dxt5', 'usage', 'data', '_rgba', '_mask', '_normal')

    def __init__(self, key, w, h, dxt5, usage, data):
        self.key, self.w, self.h, self.dxt5, self.usage, self.data = key, w, h, dxt5, usage, data
        self._rgba = self._mask = self._normal = None

    def rgba(self):
        """Base mip level as a fresh RGBA bytearray."""
        if self._rgba is None:
            self._rgba = bytes(dxt_decode(self.data, self.w, self.h, self.dxt5))
        return bytearray(self._rgba)

    def has_alpha(self):
        self.rgba()
        return any(a < 255 for a in self._rgba[3::4])

    def looks_normal(self):
        """An RGB tangent-space normal map: bluish violet, red and green around mid grey, blue high."""
        if self._normal is None:
            p, n = self.rgba(), self.w * self.h
            r, g, b = (sum(p[c::4]) / n for c in range(3))
            self._normal = abs(r - 128) < 24 and abs(g - 128) < 24 and b > 200 and min(p[2::4]) > 100
        return self._normal

    def clear_border(self, channel=3):
        """Whether the outermost pixels of a channel are (nearly) all 0: transparent (alpha) or masked out (a mask's
        red). Such decals and their masks are drawn once rather than tiled."""
        p, w, h = self.rgba(), self.w, self.h
        border = [p[(y * w + x) * 4 + channel] for x in range(w) for y in (0, h - 1)] + \
                 [p[(y * w + x) * 4 + channel] for y in range(h) for x in (0, w - 1)]
        return sum(border) < 12 * len(border)

    def mean(self):
        """Mean RGBA, 0-1."""
        p, n = self.rgba(), self.w * self.h
        return [sum(p[c::4]) / n / 255 for c in range(4)]

    def placeholder(self):
        """A small flat-colour texture (32×32 white or grey) that fills a slot without adding detail."""
        if max(self.w, self.h) > 64:
            return False
        p = self.rgba()
        return all(max(p[c::4]) - min(p[c::4]) < 24 for c in range(3))

    def cutout_mask(self):
        """(w, h, grey bytes) when this is a cut-out mask (opaque greyscale with dark and light areas), else None."""
        if self._mask is None:
            p, n = self.rgba(), self.w * self.h
            grey = all(abs(p[i] - p[i + 1]) < 16 and abs(p[i] - p[i + 2]) < 16 and p[i + 3] == 255
                       for i in range(0, len(p), 4))
            dark, light = sum(v < 40 for v in p[0::4]), sum(v >= 128 for v in p[0::4])
            self._mask = (self.w, self.h, bytes(p[0::4])) if grey and min(dark, light) > n // 20 else False
        return self._mask or None


def load_textures(tex, tvx):
    """{key: Texture} from a .tex directory and its .tvx pixel data.

    .tex: header (+6 u16 count, +8 table offset), then 0x30-byte entries: +3 usage, +4 key, +8 u16 w, h,
    +0x1C .tvx offset, +0x20 size, +0x28 descriptor pointer (first byte = format)."""
    if tex[:4] != TEX_MAGIC:
        return {}
    n, base = struct.unpack_from('>H', tex, 6)[0], struct.unpack_from('>I', tex, 8)[0]
    out = {}
    for i in range(n):
        e = base + 0x30 * i
        key, w, h = struct.unpack_from('>IHH', tex, e + 4)
        off, size = struct.unpack_from('>II', tex, e + 0x1C)
        fmt = tex[struct.unpack_from('>I', tex, e + 0x28)[0]]
        out[key] = Texture(key, w, h, fmt == DXT5, tex[e + 3], tvx[off:off + size])
    return out


def _c565(c):
    return ((c >> 11) * 255 // 31, ((c >> 5) & 63) * 255 // 63, (c & 31) * 255 // 31)


def dxt_decode(data, w, h, dxt5):
    """Base level of a DXT1/DXT5 texture (PC block layout, little-endian) -> RGBA rows."""
    out = bytearray(w * h * 4)
    bw, bh, bs = max(1, (w + 3) // 4), max(1, (h + 3) // 4), 16 if dxt5 else 8
    o = 0
    for by in range(bh):
        for bx in range(bw):
            if dxt5:
                a0, a1 = data[o], data[o + 1]
                abits = int.from_bytes(data[o + 2:o + 8], 'little')
                if a0 > a1:
                    al = [a0, a1] + [((7 - i) * a0 + i * a1) // 7 for i in range(1, 7)]
                else:
                    al = [a0, a1] + [((5 - i) * a0 + i * a1) // 5 for i in range(1, 5)] + [0, 255]
                co = o + 8
            else:
                co = o
            c0, c1, bits = struct.unpack_from('<HHI', data, co)
            p0, p1 = _c565(c0), _c565(c1)
            if c0 > c1 or dxt5:
                pal = [p0 + (255,), p1 + (255,), tuple((2 * a + b) // 3 for a, b in zip(p0, p1)) + (255,),
                       tuple((a + 2 * b) // 3 for a, b in zip(p0, p1)) + (255,)]
            else:
                pal = [p0 + (255,), p1 + (255,), tuple((a + b) // 2 for a, b in zip(p0, p1)) + (255,), (0, 0, 0, 0)]
            for py in range(4):
                y = by * 4 + py
                if y >= h:
                    break
                row = (y * w + bx * 4) * 4
                for px in range(4):
                    if bx * 4 + px >= w:
                        break
                    i = py * 4 + px
                    c = pal[(bits >> (2 * i)) & 3]
                    p = row + px * 4
                    out[p:p + 3] = bytes(c[:3])
                    out[p + 3] = al[(abits >> (3 * i)) & 7] if dxt5 else c[3]
            o += bs
    return out


def png(rgba, w, h):
    """PNG bytes; RGB when every pixel is opaque."""
    opaque = all(a == 255 for a in rgba[3::4])
    ch = 3 if opaque else 4
    raw = bytearray()
    for y in range(h):
        raw.append(0)
        row = rgba[y * w * 4:(y + 1) * w * 4]
        if opaque:
            del row[3::4]
        raw += row
    chunk = lambda t, d: struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d) & 0xFFFFFFFF)
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', w, h, 8, 6 if ch == 4 else 2, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(bytes(raw), 6)) + chunk(b'IEND', b''))


def normal_map(tex):
    """RGBA of a DXT5nm normal map (x in alpha, y in green) with z rebuilt, as a standard tangent-space map.
    Maps that already are RGB normal maps are kept."""
    p = tex.rgba()
    if tex.looks_normal():
        return p
    for i in range(0, len(p), 4):
        x, y = p[i + 3] / 127.5 - 1, p[i + 1] / 127.5 - 1
        z = max(0.0, 1 - x * x - y * y) ** 0.5
        p[i], p[i + 2], p[i + 3] = p[i + 3], int(z * 127.5 + 127.5), 255
    return p


def additive(tex):
    """RGBA with alpha = brightness, so alpha blending approximates the game's additive blend (black = invisible)."""
    p = tex.rgba()
    for i in range(0, len(p), 4):
        p[i + 3] = p[i + 3] * max(p[i:i + 3]) // 255
    return p


def masked(tex, mask):
    """RGBA with a cutout_mask() multiplied into alpha (nearest sample, same UVs)."""
    p, (mw, mh, grey) = tex.rgba(), mask
    for y in range(tex.h):
        row = (y * mh // tex.h) * mw
        for x in range(tex.w):
            i = (y * tex.w + x) * 4 + 3
            p[i] = p[i] * grey[row + x * mw // tex.w] // 255
    return p
