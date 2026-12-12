"""Neversoft PAK archives and QB checksums."""
import os
import struct
import zlib


def qbkey(s):
    """Neversoft checksum of a name (case-insensitive, '/' == '\\')."""
    return (zlib.crc32(s.lower().replace('/', '\\').encode('latin-1')) ^ 0xFFFFFFFF) & 0xFFFFFFFF


LAST = (qbkey('last'), qbkey('.last'))


def pak_files(path):
    """{extension key: bytes} of a PAK's own files: the first flags-0 entry of each extension (later ones belong to
    embedded .mdl props). {} when the file doesn't exist.

    Header: 32-byte entries (ext, offset relative to the entry, size, pak name, full name, short name, unk, flags);
    flag 0x20 adds a 0xA0-byte name string. A '.last' entry ends the list."""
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
