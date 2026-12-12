"""Minimal glTF 2.0 binary (.glb) writer."""
import json
import struct

FLOAT, USHORT = 5126, 5123
ARRAY_BUFFER, ELEMENT_ARRAY_BUFFER = 34962, 34963
REPEAT, LINEAR, LINEAR_MIPMAP_LINEAR = 10497, 9729, 9987


class Gltf:
    def __init__(self, generator):
        self.j = {'asset': {'version': '2.0', 'generator': generator}, 'scene': 0, 'scenes': [{'nodes': []}],
                  'nodes': [], 'meshes': [], 'materials': [], 'textures': [], 'images': [],
                  'samplers': [{'wrapS': REPEAT, 'wrapT': REPEAT, 'magFilter': LINEAR,
                                'minFilter': LINEAR_MIPMAP_LINEAR}],
                  'accessors': [], 'bufferViews': [], 'buffers': [{'byteLength': 0}]}
        self.bin = bytearray()
        self._textures = {}

    def accessor(self, data, ctype, count, typ, target, components=0):
        """Append a buffer view + accessor; components > 0 also records min / max (required for POSITION)."""
        while len(self.bin) % 4:
            self.bin.append(0)
        self.j['bufferViews'].append({'buffer': 0, 'byteOffset': len(self.bin), 'byteLength': len(data),
                                      'target': target})
        self.bin += data
        a = {'bufferView': len(self.j['bufferViews']) - 1, 'componentType': ctype, 'count': count, 'type': typ}
        if components:
            v = struct.unpack('<%df' % (count * components), data)
            a['min'] = [min(v[k::components]) for k in range(components)]
            a['max'] = [max(v[k::components]) for k in range(components)]
        self.j['accessors'].append(a)
        return len(self.j['accessors']) - 1

    def texture(self, uri):
        if uri not in self._textures:
            self.j['images'].append({'uri': uri})
            self.j['textures'].append({'source': len(self.j['images']) - 1, 'sampler': 0})
            self._textures[uri] = len(self.j['textures']) - 1
        return self._textures[uri]

    def add(self, key, item):
        self.j[key].append(item)
        return len(self.j[key]) - 1

    def save(self, path):
        while len(self.bin) % 4:
            self.bin.append(0)
        self.j['buffers'][0]['byteLength'] = len(self.bin)
        js = json.dumps({k: v for k, v in self.j.items() if v != []}, separators=(',', ':')).encode()
        js += b' ' * (-len(js) % 4)
        with open(path, 'wb') as f:
            f.write(struct.pack('<3I', 0x46546C67, 2, 12 + 8 + len(js) + 8 + len(self.bin)))
            f.write(struct.pack('<2I', len(js), 0x4E4F534A) + js)
            f.write(struct.pack('<2I', len(self.bin), 0x004E4942) + self.bin)
