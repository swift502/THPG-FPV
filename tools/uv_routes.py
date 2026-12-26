"""Which vertex UV input (In.UVk) each texture unit of a shader is sampled with, traced through the ucode of both
programs: the vertex program doesn't always pass In.UV2N on to tcN.xy (it may move inputs elsewhere, mix them for
animation, or fill a register with a constant), so a fragment program's register numbers alone don't name the input."""
import struct

# vertex: opcode -> the operands it reads
VP_OPERANDS = {1: (0,), 2: (0, 1), 3: (0, 2), 4: (0, 1, 2)}  # MOV MUL ADD MAD
TEXOPS = {0x17, 0x18, 0x19, 0x2E, 0x30}  # TEX, TXP, TXD, TXL, TXB
C = 'xyzw'


def vertex_outputs(ucode):
    """{(tc register, component): set of (input k, component)} the vertex program writes."""
    regs = {}
    for i in range(0, len(ucode), 16):
        d0, d1, d2, d3 = struct.unpack_from('>4I', ucode, i)
        operands = (((d1 & 255) << 9) | (d2 >> 23), (d2 >> 6) & 0x1FFFF, ((d2 & 63) << 11) | (d3 >> 21))
        dest = ('o', (d3 >> 2) & 31) if (d0 >> 30) & 1 else ('r', (d0 >> 15) & 63)
        for c, bit in enumerate((16, 15, 14, 13)):
            if not d3 >> bit & 1:
                continue
            got = set()
            for j in VP_OPERANDS.get((d1 >> 22) & 31, ()):
                s = operands[j]
                kind, comp = s & 3, (s >> (14 - 2 * c)) & 3
                attr = (d1 >> 8) & 15
                if kind == 2 and attr >= 8:
                    got.add((attr - 8, comp))
                elif kind == 1:
                    got |= regs.get(('r', (s >> 2) & 63, comp), set())
            regs[dest + (c,)] = got
        if d3 & 1:
            break
    return {(n, c): regs.get(('o', 7 + n, c), set()) for n in range(8) for c in range(4)}


def fetches(ucode):
    """(texture unit, u sources, v sources) of each fetch in a fragment program; a source is (tc register,
    component)."""
    def swap(x):
        return ((x << 16) | (x >> 16)) & 0xFFFFFFFF

    i, regs, out = 0, {}, []
    while i < len(ucode):
        w = [swap(x) for x in struct.unpack_from('>4I', ucode, i)]
        i += 16
        if any(w[j] & 3 == 2 for j in (1, 2, 3)):
            i += 16  # inline constant
        op, attr = (w[0] >> 24) & 0x3F, (w[0] >> 13) & 15

        def read(j, c):
            s = w[j]
            comp = (s >> (9 + 2 * c)) & 3
            if s & 3 == 1 and attr >= 4:
                return {(attr - 4, comp)}
            if s & 3 == 0:
                return regs.get((bool(s & 0x100), (s >> 2) & 63, comp), set())
            return set()

        dest = (bool(w[0] & 0x80), (w[0] >> 1) & 63)
        written = [c for c in range(4) if w[0] >> (9 + c) & 1]
        if op in TEXOPS:
            out.append(((w[0] >> 17) & 15, read(1, 0), read(1, 1)))
            regs.update({dest + (c,): set() for c in written})
        elif not w[0] >> 30 & 1:  # not a condition-only write
            operands = {1: 1, 2: 2, 3: 2, 4: 3}.get(op, 0)
            values = {c: set().union(*(read(j + 1, c) for j in range(operands))) for c in written}
            regs.update({dest + (c,): v for c, v in values.items()})
        if w[0] & 1:
            break
    return out


def unit_inputs(library, shader):
    """{texture unit: In.UVk} for the units whose coordinates come from mesh UVs. A coordinate the vertex program mixes
    from several inputs (animation) counts as the highest of them."""
    vertex, fragment = library.shaders[shader][1][0][0]
    routes = vertex_outputs(library.ucode(vertex))
    out = {}
    for unit, u, v in fetches(library.ucode(fragment)):
        inputs = {k for coord in (u, v) for source in coord for k, _ in routes.get(source, ())}
        if inputs:
            out.setdefault(unit, max(inputs))
    return out
