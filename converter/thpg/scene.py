"""THPG scene files (.scn materials + scene section, .scv vertex/index data)."""
import struct

SCENE_MARK = b'\x00\x0f\x00\x90'
BABEFACE = b'\xba\xbe\xfa\xce'
CREATED = 0x40000  # object flag: exists at level start
RESTART = 0x7FFF   # triangle strip restart index

# material record fields
# +0xCC: 0x8 drawn two-sided (foliage, cables, light cards), 0x20 light shaft, 0x40 opaque
TWO_SIDED_FLAG, SHAFT_FLAG, OPAQUE_FLAG = 0x8, 0x20, 0x40
BLEND_OPAQUE, BLEND_ADDITIVE, BLEND_ALPHA = 0, 1, 3  # +0xD8


def u32(d, o):
    return struct.unpack_from('>I', d, o)[0]


class Material:
    """A material record: +0 key, +0xA0 shader, +0xB8 texture count, +0xBC texture key offset, +0xC4 record size,
    +0xCC flags, +0xD8 blend, +0xE8 alpha-test word (reference in the top byte), +0xEA one address-mode byte per
    texture slot (bit 0 clamps U, bit 1 V, bit 2 presumably W; 0 wraps), then the shader constants as f32x4
    vectors from +0x100 up to the texture keys. Their layout depends on the shader; in most shaders +0x110 is an RGBA
    tint and +0x120 holds per-layer UV scales, the diffuse's first (see SceneExport)."""
    __slots__ = ('key', 'shader', 'textures', 'flags', 'blend', 'alpha_test', 'consts', 'address')

    def __init__(self, d, o):
        self.key, self.shader = u32(d, o), u32(d, o + 0xA0)
        toff = u32(d, o + 0xBC)
        self.textures = [u32(d, o + toff + 4 * k) for k in range(u32(d, o + 0xB8))]
        self.address = [d[o + 0xEA + k] & 3 for k in range(len(self.textures))]
        self.flags, self.blend, self.alpha_test = u32(d, o + 0xCC), u32(d, o + 0xD8), u32(d, o + 0xE8) >> 24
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


def slot_roles(keys, textures, world):
    """Per texture slot: W world map (lightmap atlas), N normal map, E environment map, L layer (diffuse first,
    then detail / blend / mask layers). Some normal maps aren't marked by their usage byte; they're told by their
    colours (see Texture.looks_normal)."""
    def role(k):
        t = textures.get(k)
        return ('W' if k in world else 'N' if t and (t.usage == 1 or t.looks_normal()) else
                'E' if t and t.usage == 4 else 'L')
    return ''.join(role(k) for k in keys)


class SceneObject:
    __slots__ = ('owner', 'created', 'meshes')


def objects(scn):
    """Scene objects with their mesh records (0x80 bytes each). Offsets in the scene section are -0x30 relative:
    +0x3C object count, +0x40 objects (0x60: +4 owner node, +8 flags), +0x44 bounds (0x60: +0x48 first mesh,
    +0x4C mesh count), +0x50 mesh records."""
    sc = scn[scn.index(SCENE_MARK, scn.index(BABEFACE)):]
    n, ob, bt, rb = u32(sc, 0x3C), u32(sc, 0x40) - 0x30, u32(sc, 0x44) - 0x30, u32(sc, 0x50) - 0x30
    out = []
    for i in range(n):
        o = SceneObject()
        o.owner, o.created = u32(sc, ob + 0x60 * i + 4), bool(u32(sc, ob + 0x60 * i + 8) & CREATED)
        first, count = u32(sc, bt + 0x60 * i + 0x48), u32(sc, bt + 0x60 * i + 0x4C)
        o.meshes = [sc[rb + 0x80 * m:rb + 0x80 * m + 0x80] for m in range(first, first + count)]
        out.append(o)
    return out


def mesh_material(rec):
    return u32(rec, 0x14)


def vertex_count(rec):
    return u32(rec, 0x24) & 0xFFFF


def uv_set_count(rec):
    return _uv_layout(rec)[2]


def _uv_layout(rec):
    """(first UV byte offset, stride, UV set count): half2 UV sets from offsets-word byte 2 to the vertex end."""
    uv0, stride = (u32(rec, 0x1C) >> 8) & 0xFF, (u32(rec, 0x58) >> 8) & 0xFF
    return uv0, stride, max(0, (stride - uv0) // 4)


def _signed(v, bits):
    return v - (1 << bits) if v >> (bits - 1) else v


def strips_to_tris(idx):
    tris, seg = [], []
    for i in list(idx) + [RESTART]:
        if i == RESTART:
            for k in range(len(seg) - 2):
                a, b, c = seg[k], seg[k + 1], seg[k + 2]
                if a != b and b != c and a != c:
                    tris += (a, b, c) if k % 2 == 0 else (b, a, c)
            seg = []
        else:
            seg.append(i)
    return tris


def min_vertex_alpha(rec, scv):
    """Lowest vertex colour alpha byte of a mesh (0xFF = 1.0)."""
    vc, voff, coff = u32(rec, 0x24) & 0xFFFF, u32(rec, 0x40), u32(rec, 0x1C) & 0xFF
    stride = (u32(rec, 0x58) >> 8) & 0xFF
    return min(scv[voff + v * stride + coff + 3] for v in range(vc))


def uv_set(rec, scv, k):
    """Little-endian f32x2 buffer of UV set k (clamped to the mesh's last set)."""
    uv0, stride, n = _uv_layout(rec)
    k = max(0, min(k, n - 1))
    vc, voff = u32(rec, 0x24) & 0xFFFF, u32(rec, 0x40)
    return b''.join(struct.pack('<2f', *struct.unpack_from('>2e', scv, voff + v * stride + uv0 + 4 * k))
                    for v in range(vc))


# quarter turns about Y (+90 degrees each, x towards -z)
_TURNS = [lambda n: n, lambda n: (-n[2], n[1], n[0]), lambda n: (-n[0], n[1], -n[2]), lambda n: (n[2], n[1], -n[0])]


def _normal(w):
    v = (_signed(w & 0x7FF, 11) / 1023, _signed((w >> 11) & 0x7FF, 11) / 1023, _signed(w >> 22, 10) / 511)
    ln = (v[0] ** 2 + v[1] ** 2 + v[2] ** 2) ** 0.5 or 1
    return v[0] / ln, v[1] / ln, v[2] / ln


def normal_turn(recs, scv):
    """Quarter turns about Y (0, 1 or 3) that line an object's stored normals up with its faces. Some objects
    (billboards, ad panels, posters, lamp posts, news boxes, a few trees; ~80 map-wide) store every normal turned a
    quarter about the vertical: their faces then light as if facing sideways (a billboard dark in full sun). Scored
    over all its meshes, area-weighted: the turn is taken only when the stored normals barely agree with the faces
    (alignment below TURN_MAX_AS_IS) and the turned ones clearly do (above TURN_MIN)."""
    score, total = [0.0] * 4, 0.0
    for rec in recs:
        vc, ic = u32(rec, 0x24) & 0xFFFF, u32(rec, 0x24) >> 16
        if not vc:
            continue
        voff, noff, stride = u32(rec, 0x40), u32(rec, 0x1C) >> 24, (u32(rec, 0x58) >> 8) & 0xFF
        p = [struct.unpack_from('>3f', scv, voff + v * stride) for v in range(vc)]
        n = [_normal(u32(scv, voff + v * stride + noff)) for v in range(vc)]
        tris = strips_to_tris(struct.unpack_from('>%dH' % ic, scv, u32(rec, 0x5C)))
        for k in range(0, len(tris), 3):
            a, b, c = tris[k:k + 3]
            e1 = [p[b][i] - p[a][i] for i in range(3)]
            e2 = [p[c][i] - p[a][i] for i in range(3)]
            fn = (e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0])
            vn = [n[a][i] + n[b][i] + n[c][i] for i in range(3)]
            for j in (0, 1, 3):
                score[j] += sum(x * y for x, y in zip(fn, _TURNS[j](vn))) / 3
            total += (fn[0] ** 2 + fn[1] ** 2 + fn[2] ** 2) ** 0.5
    if total <= 0 or score[0] / total > TURN_MAX_AS_IS:
        return 0
    best = max((1, 3), key=lambda j: score[j])
    return best if score[best] / total > TURN_MIN else 0


TURN_MAX_AS_IS, TURN_MIN = 0.35, 0.8

# a vertex normal this far from its face (|cos| below) lies nearly in the face's plane: see face_normals_if_sideways
SIDEWAYS_COS = 0.3

# vertex colour byte -> linear: the game multiplies by the stored (gamma-space) colour, glTF COLOR_0 is linear
LINEAR = [c / 255 / 12.92 if c / 255 <= 0.04045 else ((c / 255 + 0.055) / 1.055) ** 2.4 for c in range(256)]


def decode_mesh(rec, scv, second_uv, first_uv=0, turn=0):
    """Little-endian glTF buffers (positions, normals, colours, uv0, uv1 or None, triangle indices).
    first_uv / second_uv: UV set indices for uv0 and uv1 (None: no uv1). turn: quarter turns about Y to apply to the
    normals (see normal_turn).

    Record: +0x1C offsets word (normal byte 3, colour byte 0), +0x24 counts (lo16 vertices, hi16 indices),
    +0x40 vertex offset, +0x58 stride word, +0x5C index offset. Vertex: f32x3 position, packed 11/11/10 normal,
    RGBA8 colour (0xFF = 1.0; the game's shaders multiply the diffuse by it; RGB exported linear), half2 UV sets."""
    vc, ic = u32(rec, 0x24) & 0xFFFF, u32(rec, 0x24) >> 16
    voff, ioff = u32(rec, 0x40), u32(rec, 0x5C)
    offs = u32(rec, 0x1C)
    noff, coff = offs >> 24, offs & 0xFF
    uv0, stride, _ = _uv_layout(rec)
    pos, nrm, col, t0, t1 = bytearray(), bytearray(), bytearray(), bytearray(), bytearray()
    for v in range(vc):
        o = voff + v * stride
        pos += struct.pack('<3f', *struct.unpack_from('>3f', scv, o))
        w = u32(scv, o + noff)
        n = (_signed(w & 0x7FF, 11) / 1023, _signed((w >> 11) & 0x7FF, 11) / 1023, _signed(w >> 22, 10) / 511)
        ln = (n[0] ** 2 + n[1] ** 2 + n[2] ** 2) ** 0.5 or 1
        nrm += struct.pack('<3f', *_TURNS[turn]((n[0] / ln, n[1] / ln, n[2] / ln)))
        c = scv[o + coff:o + coff + 4]
        col += struct.pack('<4f', *(LINEAR[x] for x in c[:3]), c[3] / 255)
        t0 += struct.pack('<2f', *struct.unpack_from('>2e', scv, o + uv0 + 4 * first_uv))
        if second_uv is not None:
            t1 += struct.pack('<2f', *struct.unpack_from('>2e', scv, o + uv0 + 4 * second_uv))
    idx = struct.unpack_from('>%dH' % ic, scv, ioff)
    tris = strips_to_tris(idx)
    return pos, face_normals_if_sideways(pos, nrm, tris), col, t0, (t1 if second_uv is not None else None), tris


# Likely unnecessary: written before normal_turn, which fixes the cause (normals turned a quarter about Y) and keeps
# the smooth normals. Probably obsolete; check whether any mesh still triggers it before removing.
def face_normals_if_sideways(pos, nrm, tris):
    """Some meshes (billboards, ad panels, gates: ~160 map-wide) store normals lying in their faces' plane, rotated
    90 degrees about it; lit with them, a panel goes dark while the wall around it is in the sun. When most of a
    mesh's triangles have such normals, they're rebuilt from the faces (area-weighted). Normals pointing straight up
    are left alone (light like the ground, as foliage cards do)."""
    p = struct.unpack('<%df' % (len(pos) // 4), pos)
    n = struct.unpack('<%df' % (len(nrm) // 4), nrm)
    acc = [0.0] * len(n)
    sideways = good = up = 0
    for k in range(0, len(tris), 3):
        a, b, c = tris[k:k + 3]
        e1 = [p[3 * b + i] - p[3 * a + i] for i in range(3)]
        e2 = [p[3 * c + i] - p[3 * a + i] for i in range(3)]
        fn = (e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0])
        ln = (fn[0] ** 2 + fn[1] ** 2 + fn[2] ** 2) ** 0.5
        if ln < 1e-9:
            continue
        for v in (a, b, c):
            for i in range(3):
                acc[3 * v + i] += fn[i]
        vn = [n[3 * a + i] + n[3 * b + i] + n[3 * c + i] for i in range(3)]
        if abs(sum(fn[i] * vn[i] for i in range(3))) / (3 * ln) < SIDEWAYS_COS:
            sideways += 1
            up += n[3 * a + 1] > 0.9
        else:
            good += 1
    if sideways <= good or sideways < 2 or up * 2 > sideways:
        return nrm
    out = bytearray()
    for v in range(len(n) // 3):
        f = acc[3 * v:3 * v + 3]
        ln = (f[0] ** 2 + f[1] ** 2 + f[2] ** 2) ** 0.5
        out += struct.pack('<3f', *([x / ln for x in f] if ln > 1e-12 else n[3 * v:3 * v + 3]))
    return bytes(out)
