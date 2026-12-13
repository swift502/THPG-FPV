"""Minimal glTF 2.0 binary (.glb) writer."""
import json
import struct

FLOAT, USHORT = 5126, 5123
ARRAY_BUFFER, ELEMENT_ARRAY_BUFFER = 34962, 34963
REPEAT, CLAMP_TO_EDGE, LINEAR, LINEAR_MIPMAP_LINEAR = 10497, 33071, 9729, 9987


class Gltf:
    def __init__(self, generator):
        self.j = {'asset': {'version': '2.0', 'generator': generator}, 'scene': 0, 'scenes': [{'nodes': []}],
                  'nodes': [], 'meshes': [], 'materials': [], 'textures': [], 'images': [],
                  # sampler k: bit 0 clamps S (U), bit 1 T (V)
                  'samplers': [{'wrapS': CLAMP_TO_EDGE if k & 1 else REPEAT,
                                'wrapT': CLAMP_TO_EDGE if k & 2 else REPEAT,
                                'magFilter': LINEAR, 'minFilter': LINEAR_MIPMAP_LINEAR} for k in range(4)],
                  'accessors': [], 'bufferViews': [], 'buffers': [{'byteLength': 0}]}
        self.bin = bytearray()
        self._images = {}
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

    def texture(self, uri, clamp=0):
        if uri not in self._images:
            self.j['images'].append({'uri': uri})
            self._images[uri] = len(self.j['images']) - 1
        if (uri, clamp) not in self._textures:
            self.j['textures'].append({'source': self._images[uri], 'sampler': clamp})
            self._textures[uri, clamp] = len(self.j['textures']) - 1
        return self._textures[uri, clamp]

    def add(self, key, item):
        self.j[key].append(item)
        return len(self.j[key]) - 1

    def _prune_textures(self):
        """Drop textures no material references (some are registered on paths that end up not using them), and
        their images: Bevy's glTF loader loads every texture, as sRGB unless a material uses it as a normal map, so
        an orphaned normal map could win the load of a path another file uses as linear data."""
        refs = []
        for m in self.j['materials']:
            pbr = m.get('pbrMetallicRoughness', {})
            refs += [t for t in (pbr.get('baseColorTexture'), pbr.get('metallicRoughnessTexture'),
                                 m.get('normalTexture'), m.get('occlusionTexture'), m.get('emissiveTexture')) if t]
        keep = sorted({t['index'] for t in refs})
        tex_map = {old: new for new, old in enumerate(keep)}
        imgs = sorted({self.j['textures'][i]['source'] for i in keep})
        img_map = {old: new for new, old in enumerate(imgs)}
        self.j['textures'] = [dict(self.j['textures'][i], source=img_map[self.j['textures'][i]['source']])
                              for i in keep]
        self.j['images'] = [self.j['images'][i] for i in imgs]
        for t in refs:
            t['index'] = tex_map[t['index']]
        self._images = self._textures = None  # indices are final now

    def save(self, path):
        self._prune_textures()
        while len(self.bin) % 4:
            self.bin.append(0)
        self.j['buffers'][0]['byteLength'] = len(self.bin)
        js = json.dumps({k: v for k, v in self.j.items() if v != []}, separators=(',', ':')).encode()
        js += b' ' * (-len(js) % 4)
        with open(path, 'wb') as f:
            f.write(struct.pack('<3I', 0x46546C67, 2, 12 + 8 + len(js) + 8 + len(self.bin)))
            f.write(struct.pack('<2I', len(js), 0x4E4F534A) + js)
            f.write(struct.pack('<2I', len(self.bin), 0x004E4942) + self.bin)
