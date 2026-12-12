"""Minimal reader for THPG QB files: global values (structs, arrays, vectors, keys), enough to walk node arrays.
Scripts are skipped."""
import struct

T_INT, T_FLOAT, T_STR, T_WSTR, T_VEC2, T_VEC3 = 0x01, 0x02, 0x03, 0x04, 0x05, 0x06
T_SCRIPT, T_STRUCT, T_ARRAY, T_KEY = 0x07, 0x0A, 0x0C, 0x0D
T_KEYSTR, T_STRPTR, T_QS = 0x1A, 0x1B, 0x1C
INLINE = {T_INT, T_FLOAT, T_KEY, T_KEYSTR, T_STRPTR, T_QS}


class Key(int):
    """A checksum value (as opposed to a plain integer)."""


FLAGS = 'flags'  # struct key of the set of unnamed checksum flags


def _u32(d, o):
    return struct.unpack_from('>I', d, o)[0]


class QB:
    def __init__(self, data):
        self.data = data
        self.globals = {}  # name key -> value; structs are {name key: value}, arrays lists
        o = 0x1C
        while o < len(data):
            t, name = struct.unpack_from('>II', data, o)
            vt = (t >> 8) & 0xFF
            if vt == T_SCRIPT:
                p = _u32(data, o + 12)
                o = (p + 12 + _u32(data, p + 8) + 3) & ~3
                continue
            if vt in INLINE:
                val, o = self._inline(vt, _u32(data, o + 12)), o + 20
            else:
                val, o = self._value(vt, _u32(data, o + 12))
            self.globals[name] = val

    @staticmethod
    def _inline(vt, raw):
        if vt == T_INT:
            return struct.unpack('>i', struct.pack('>I', raw))[0]
        if vt == T_FLOAT:
            return struct.unpack('>f', struct.pack('>I', raw))[0]
        return Key(raw)

    def _value(self, vt, p):
        """(value, end of its contiguous block)."""
        d = self.data
        if vt in (T_STR, T_WSTR):
            term = b'\0\0' if vt == T_WSTR else b'\0'
            e = d.index(term, p)
            return d[p:e].decode('utf-16-be' if vt == T_WSTR else 'latin-1'), (e + len(term) + 3) & ~3
        if vt in (T_VEC2, T_VEC3):
            n = 2 if vt == T_VEC2 else 3
            return struct.unpack_from('>%df' % n, d, p + 4), p + 4 + 4 * n
        if vt == T_STRUCT:
            return self._struct(p)
        if vt == T_ARRAY:
            return self._array(p)
        raise ValueError('unknown QB value type %x at %x' % (vt, p))

    def _struct(self, p):
        d, items, end = self.data, {}, p + 8
        q = _u32(d, p + 4)
        while q:
            t, name, val, nxt = struct.unpack_from('>IIII', d, q)
            vt = (t >> 16) & 0x7F
            end = max(end, q + 16)
            if vt in INLINE:
                v = self._inline(vt, val)
                if name == 0 and isinstance(v, Key):
                    items.setdefault(FLAGS, set()).add(v)  # unnamed flags, e.g. CreatedAtStart, TrickObject
                else:
                    items[name] = v
            else:
                items[name], e = self._value(vt, val)
                end = max(end, e)
            q = nxt
        return items, end

    def _array(self, p):
        d = self.data
        et, cnt = (_u32(d, p) >> 8) & 0xFF, _u32(d, p + 4)
        if cnt == 0:
            return [], p + 12 if _u32(d, p + 8) == 0 else p + 8
        ptr, end = _u32(d, p + 8), p + 12
        words = [ptr] if cnt == 1 else [_u32(d, ptr + 4 * i) for i in range(cnt)]
        if cnt > 1:
            end = max(end, ptr + 4 * cnt)
        if et in INLINE:
            return [self._inline(et, w) for w in words], end
        items = []
        for q in words:
            v, e = self._value(et, q)
            items.append(v)
            end = max(end, e)
        return items, end
