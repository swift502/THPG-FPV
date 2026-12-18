"""The bits of the game's file formats tools/shader_recipes.py reads: PAK archives, QB checksums and material records.
The converter itself is Rust (src/convert/)."""
import os
import struct
import zlib

BABEFACE = b'\xba\xbe\xfa\xce'


def qbkey(s):
    """Neversoft checksum of a name (case-insensitive, '/' == '\\')."""
    return (zlib.crc32(s.lower().replace('/', '\\').encode('latin-1')) ^ 0xFFFFFFFF) & 0xFFFFFFFF


LAST = (qbkey('last'), qbkey('.last'))


def pak_files(path):
    """{extension key: bytes} of a PAK's own files: the first flags-0 entry of each extension. {} when the file
    doesn't exist. Header: 32-byte entries (ext, offset relative to the entry, size, ..., flags); flag 0x20 adds a
    0xA0-byte name string. A '.last' entry ends the list."""
    if not os.path.exists(path):
        return {}
    pak = open(path, 'rb').read()
    out, pos = {}, 0
    while pos + 32 <= len(pak):
        ext, off, size, _, _, _, _, flags = struct.unpack_from('>8I', pak, pos)
        if ext in LAST:
            break
        if flags == 0:
            out.setdefault(ext, pak[pos + off:pos + off + size])
        pos += 32 + (0xA0 if flags & 0x20 else 0)
    return out


def u32(d, o):
    return struct.unpack_from('>I', d, o)[0]


class Material:
    """A material record: +0 key, +0xA0 shader, +0xB8 texture count, +0xBC texture key offset, +0xC4 record size,
    then the shader constants as f32x4 vectors from +0x100 up to the texture keys."""
    __slots__ = ('key', 'shader', 'textures', 'consts')

    def __init__(self, d, o):
        self.key, self.shader = u32(d, o), u32(d, o + 0xA0)
        toff = u32(d, o + 0xBC)
        self.textures = [u32(d, o + toff + 4 * k) for k in range(u32(d, o + 0xB8))]
        self.consts = {a: struct.unpack_from('>4f', d, o + a) for a in range(0x100, toff - 15, 16)}


def materials(scn):
    """{key: Material} of the chain from 0x30 (u16 count at 0x22) up to BABEFACE."""
    o, out = 0x30, {}
    for _ in range(struct.unpack_from('>H', scn, 0x22)[0]):
        m = Material(scn, o)
        out[m.key] = m
        o += u32(scn, o + 0xC4)
    assert scn[o:o + 4] == BABEFACE
    return out


def find_data_dir(game):
    """The game's DATA folder (the one holding ZONES and PAK) under any of the usual starting points."""
    for sub in ('', 'DATA', os.path.join('USRDIR', 'DATA'), os.path.join('PS3_GAME', 'USRDIR', 'DATA')):
        d = os.path.join(game, sub)
        if os.path.isdir(os.path.join(d, 'ZONES')) and os.path.isdir(os.path.join(d, 'PAK')):
            return os.path.normpath(d)
    return None


def world_zones(data_dir):
    """The open world's zones: the segments (zones with a distant LOD shell) and Z_MUSEUM_INT, part of Z_MUSEUMS."""
    zones = os.path.join(data_dir, 'ZONES')
    segments = sorted(n[:-len('_LOD.PAK.PS3')] for n in os.listdir(zones) if n.upper().endswith('_LOD.PAK.PS3'))
    return segments + ['Z_MUSEUM_INT'] * ('Z_MUSEUMS' in segments)
