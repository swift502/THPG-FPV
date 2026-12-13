"""Reads FXFILES/MATERIALLIBRARY.BIN.PS3: per material shader (by hash) its passes, each a list of (vertex, fragment)
program variants as Cg binaries, and the material constant layout those programs imply.

The file is a 'MATL' header (count at +8) followed by 0x28-byte entries at ENTRIES: name, hash, flags, ..., pass blocks,
pass count. Offsets inside it are relative to BASE. Each 0x1B8-byte pass block lists its variants as
(vertex size, ?, vertex offset, 0, fragment size, 0, fragment offset, 0), the program offsets relative to PROGRAMS.
The programs are standard CgBinaryProgram (profile 0x1B5B vertex / 0x1B5C fragment) with named parameters and, per
uniform, the ucode offsets of its embedded constants.

A material's constants (0x100 upwards, 0x10 apart) are the shader's non-sampler m_* uniforms in order of first
appearance over its passes' programs, vertex before fragment.
"""
import struct

BASE = 1640
ENTRIES = 0x66C
PROGRAMS = 0x1C4940 + BASE
VP, FP = 0x1B5B, 0x1B5C
CONST0, CONST_STRIDE = 0x100, 0x10


class Library:
    def __init__(self, path):
        self.d = open(path, 'rb').read()
        self.shaders = {}
        for i in range(self._w(8)):
            e = ENTRIES + 0x28 * i
            w = [self._w(e + 4 * k) for k in range(10)]
            pb = w[6] + BASE
            passes = []
            for p in range(w[7]):
                variants = []
                for r in range(pb + 0x1B8 * p, pb + 0x1B8 * (p + 1), 4):
                    vo, fo = self._w(r + 8), self._w(r + 24)
                    if self._is(vo, self._w(r), VP) and self._is(fo, self._w(r + 16), FP):
                        variants.append((vo, fo))
                passes.append(variants)
            self.shaders[w[1]] = (self._str(w[0] + BASE), passes)

    def _w(self, o):
        return struct.unpack_from('>I', self.d, o)[0] if 0 <= o <= len(self.d) - 4 else None

    def _str(self, o):
        return self.d[o:self.d.index(b'\0', o)].decode('latin1')

    def _is(self, off, size, profile):
        return bool(off) and size is not None and PROGRAMS + off + 12 <= len(self.d) and \
            self._w(PROGRAMS + off) == profile and self._w(PROGRAMS + off + 8) == size

    def params(self, off):
        """[(name, ucode offsets of its embedded constants)] of the program at `off`."""
        o = PROGRAMS + off
        out = []
        for i in range(self._w(o + 0xC)):
            f = struct.unpack_from('>12I', self.d, o + self._w(o + 0x10) + 0x30 * i)
            ec = f[6]
            offs = [self._w(o + ec + 4 + 4 * k) for k in range(self._w(o + ec))] if ec not in (0, 0xFFFFFFFF) else []
            out.append((self._str(o + f[4]), offs))
        return out

    def ucode(self, off):
        o = PROGRAMS + off
        return self.d[o + self._w(o + 0x1C):o + self._w(o + 0x1C) + self._w(o + 0x18)]

    def layout(self, shader):
        """{m_* uniform name: material constant address}."""
        names = []
        for variants in self.shaders[shader][1]:
            for vo, fo in variants:
                for off in (vo, fo):
                    for name, _ in self.params(off):
                        if name.startswith('m_') and not name.startswith('m_samp') and name not in names:
                            names.append(name)
        return {n: CONST0 + CONST_STRIDE * i for i, n in enumerate(names)}

    def fragment(self, shader):
        """(ucode, {ucode offset: param name}) of the shader's main fragment program (first pass, first variant)."""
        passes = self.shaders[shader][1]
        if not passes or not passes[0]:
            return None
        off = passes[0][0][1]
        return self.ucode(off), {u: name for name, offs in self.params(off) for u in offs}

    def samplers(self, shader):
        """[(name without 'm_samp', texture unit)] of the main fragment program's used material samplers, in
        declaration order. A material lists its textures in this order (resource 0x800 + unit), which isn't unit
        order: e.g. normal maps first, or the environment cube map wherever the shader has it."""
        passes = self.shaders[shader][1]
        if not passes or not passes[0]:
            return []
        o = PROGRAMS + passes[0][0][1]
        out = []
        for i in range(self._w(o + 0xC)):
            f = struct.unpack_from('>12I', self.d, o + self._w(o + 0x10) + 0x30 * i)
            name = self._str(o + f[4])
            if name.startswith('m_samp') and f[10] and 0x800 <= f[1] < 0x810:
                out.append((name[len('m_samp'):], f[1] - 0x800))
        return out

    def slots(self, shader):
        """{texture unit: material texture slot} (see samplers)."""
        return {u: slot for slot, (_, u) in enumerate(self.samplers(shader))}

    def uv_inputs(self, shader):
        """The vertex UV inputs (In.UVk, attribute 9 + k) the main vertex program reads, in order. Meshes store only
        these, packed: mesh UV set i is In.UV[uv_inputs[i]]. The vertex programs pass them through unchanged, In.UV2N
        to tcN.xy and In.UV2N+1 to tcN.zw, which is what fragment programs (and recipes) index."""
        passes = self.shaders[shader][1]
        if not passes or not passes[0]:
            return []
        o = PROGRAMS + passes[0][0][0]
        out = []
        for i in range(self._w(o + 0xC)):
            f = struct.unpack_from('>12I', self.d, o + self._w(o + 0x10) + 0x30 * i)
            if 0x849 <= f[1] <= 0x84F and f[10] and self._str(o + f[4]).startswith('In.'):
                out.append(f[1] - 0x849)
        return sorted(out)
