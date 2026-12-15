"""Static world collision from a zone's Havok 4.6 packfile (.hkc, big-endian PS3).

Reads the body that owns the level's static geometry: triangle subparts (already in world space), boxes wrapped in
hkConvexTransformShape and cylinders. Moving props are skipped. The game gives foliage no collision, so it is absent.
"""
import math
import struct


def world_collision(hk):
    """World-space triangles as a flat list of floats (9 per triangle)."""
    if not hk or hk[:4] != b'\x57\xe0\xe0\x57':
        return []
    secs = {}
    for i in range(struct.unpack_from('>I', hk, 0x14)[0]):
        o = 0x40 + i * 0x30
        secs[hk[o:o + 20].split(b'\0')[0].decode()] = struct.unpack_from('>6I', hk, o + 20)
    cn = secs['__classnames__'][0]
    start, local_off, global_off, virtual_off, end = secs['__data__'][:5]

    def table(lo, hi, fmt):
        n = struct.calcsize(fmt)
        rows = (struct.unpack_from(fmt, hk, start + o) for o in range(lo, hi, n))
        return [r for r in rows if r[0] != 0xFFFFFFFF]

    local = dict(table(local_off, global_off, '>2I'))
    glob = {s: d for s, _, d in table(global_off, virtual_off, '>3I')}
    objects = sorted((s, hk[cn + c:hk.index(b'\0', cn + c)].decode()) for s, _, c in table(virtual_off, end, '>3I'))

    # objects follow their owning body in data order; the level is the body grouped with the hkPhysicsSystem
    groups = []
    for s, name in objects:
        if name in ('hkRigidBody', 'hkSimpleShapePhantom'):
            groups.append([])
        elif groups:
            groups[-1].append((s, name))
    world = next((g for g in groups if any(n == 'hkPhysicsSystem' for _, n in g)), [])

    def floats(o, n):
        return struct.unpack_from('>%df' % n, hk, start + o)

    def u32(o):
        return struct.unpack_from('>I', hk, start + o)[0]

    out = []
    for s, name in world:
        if name == 'hkNxStorageExtendedMeshShapeMeshSubpartStorage':
            nv, ni = u32(s + 0x0C), u32(s + 0x18)
            if not nv or not ni:
                continue
            v = floats(local[s + 0x08], nv * 4)
            idx = struct.unpack_from('>%dH' % ni, hk, start + local[s + 0x14])
            for t in range(0, ni, 4):  # 3 indices + 1 padding per triangle
                for i in idx[t:t + 3]:
                    out += v[i * 4:i * 4 + 3]
        elif name == 'hkConvexTransformShape' and s + 0x18 in glob:
            m = floats(s + 0x20, 16)  # 3 rotation columns + translation, each a vec4
            hx, hy, hz = floats(glob[s + 0x18] + 0x20, 3)
            corners = []
            for x in (-hx, hx):
                for y in (-hy, hy):
                    for z in (-hz, hz):
                        corners.append([m[12 + k] + m[k] * x + m[4 + k] * y + m[8 + k] * z for k in range(3)])
            for a, b, c, d in ((0, 1, 3, 2), (4, 6, 7, 5), (0, 4, 5, 1), (2, 3, 7, 6), (0, 2, 6, 4), (1, 5, 7, 3)):
                for i in (a, b, c, a, c, d):
                    out += corners[i]
        elif name == 'hkCylinderShape':
            ax, ay, az, r = floats(s + 0x20, 4)
            bx, by, bz = floats(s + 0x30, 3)
            out += _cylinder((ax, ay, az), (bx, by, bz), r)
    return out


def _cylinder(a, b, r, sides=10):
    axis = [q - p for p, q in zip(a, b)]
    n = math.sqrt(sum(x * x for x in axis))
    if n < 1e-6:
        return []
    axis = [x / n for x in axis]
    ref = (0, 1, 0) if abs(axis[1]) < 0.9 else (1, 0, 0)

    def cross(p, q):
        return [p[1] * q[2] - p[2] * q[1], p[2] * q[0] - p[0] * q[2], p[0] * q[1] - p[1] * q[0]]

    u = cross(axis, ref)
    un = math.sqrt(sum(x * x for x in u))
    u = [x / un for x in u]
    w = cross(axis, u)
    ring = [[r * (math.cos(t) * u[k] + math.sin(t) * w[k]) for k in range(3)]
            for t in (2 * math.pi * i / sides for i in range(sides))]
    lo = [[a[k] + p[k] for k in range(3)] for p in ring]
    hi = [[b[k] + p[k] for k in range(3)] for p in ring]
    out = []
    for i in range(sides):
        j = (i + 1) % sides
        for tri in ((lo[i], hi[i], hi[j]), (lo[i], hi[j], lo[j]), (a, lo[j], lo[i]), (b, hi[i], hi[j])):
            for p in tri:
                out += p
    return out
