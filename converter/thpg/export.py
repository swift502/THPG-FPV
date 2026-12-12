"""Zone -> glTF export. See README "Conversion" for the material rules."""
import os
import shutil
import struct

from .gltf import Gltf, FLOAT, USHORT, ARRAY_BUFFER, ELEMENT_ARRAY_BUFFER
from .pak import pak_files, qbkey
from .qb import QB
from . import scene as S
from . import textures as T

# Cut-out shaders whose mask layer samples its own, differently tiled UV set. A glTF material has one base colour
# texture, so the mask can't be baked in; these (ground leaf overlays) are skipped. README "Conversion".
TWO_UV_MASK_SHADERS = {0xE06B5BF4}

DEFAULT_SPAWN = [0.0, 0.0, 0.0]


def global_textures(data_dir):
    """Shared GLOBAL_ENV_TEX pack, which many zone materials also use."""
    pak = os.path.join(data_dir, 'PAK', 'GLOBAL_ENV_TEX%s.PAK.PS3')
    files, vram = pak_files(pak % ''), pak_files(pak % '_VRAM')
    return T.load_textures(files.get(qbkey('.tex'), b''), vram.get(qbkey('.tvx')) or files.get(qbkey('.tvx'), b''))


class SceneExport:
    def __init__(self, files, vram, global_tex, tex_dir):
        self.scn = files[qbkey('.scn')]
        self.scv = vram.get(qbkey('.scv')) or files[qbkey('.scv')]
        zone_tex = T.load_textures(files.get(qbkey('.tex'), b''), vram.get(qbkey('.tvx')) or
                                   files.get(qbkey('.tvx'), b''))
        self.world = {k for k, t in zone_tex.items() if max(t.w, t.h) >= T.WORLD_SIZE}
        self.textures = {**global_tex, **zone_tex}
        self.materials = S.materials(self.scn)
        self.tex_dir = tex_dir
        self.g = Gltf('THPG-Drone converter')
        self.cache = {}
        # world-map slot count per shader; materials lacking a world map keep the slot filled with something else
        self.world_slots = {}
        for m in self.materials.values():
            r = self.roles(m)
            n = len(r) - len(r.rstrip('W'))
            self.world_slots[m.shader] = max(n, self.world_slots.get(m.shader, 0))

    def roles(self, m):
        return S.slot_roles(m.textures, self.textures, self.world)

    def png(self, tex, suffix, rgba):
        name = '%08x%s.png' % (tex.key, suffix)
        path = os.path.join(self.tex_dir, name)
        if not os.path.exists(path):
            with open(path, 'wb') as f:
                f.write(T.png(rgba(), tex.w, tex.h))
        return self.g.texture('textures/' + name)

    def cutout_mask(self, m, roles):
        """Mask layer of a cut-out shader: the last layer before the world-map and env slots."""
        i = len(m.textures) - 1 - self.world_slots.get(m.shader, 0)
        while i > 0 and roles[i] in 'WE':
            i -= 1
        t = self.textures.get(m.textures[i]) if i > 0 and roles[i] == 'L' else None
        return t if t and t.cutout_mask() else None

    def material(self, key):
        """(glTF material index or None, world-map slot count or None), or None when the mesh must be skipped."""
        if key not in self.cache:
            self.cache[key] = self._material(key)
        return self.cache[key]

    def _material(self, key):
        m = self.materials.get(key)
        if not m:
            return None, None
        additive = m.blend == S.BLEND_ADDITIVE
        if additive and m.flags & S.SHAFT_FLAG:
            return None  # light shafts / beams: glTF has no additive blending, they'd be solid blobs
        roles = self.roles(m)
        mat = {'name': '%08x' % key, 'doubleSided': True,
               'pbrMetallicRoughness': {'metallicFactor': 0.0, 'roughnessFactor': 0.9}}
        base = self.textures.get(m.textures[0]) if m.textures and roles[0] == 'L' else None
        if base:
            mask = None
            if (m.alpha_test or m.blend == S.BLEND_ALPHA) and not base.has_alpha():
                mask = self.cutout_mask(m, roles)
                if mask and m.shader in TWO_UV_MASK_SHADERS:
                    return None
            if additive:
                index = self.png(base, '_add', lambda: T.additive(base))
            elif mask:
                index = self.png(base, '_m%08x' % mask.key, lambda: T.masked(base, mask.cutout_mask()))
            else:
                index = self.png(base, '', base.rgba)
            mat['pbrMetallicRoughness']['baseColorTexture'] = {'index': index}
        normal = next((self.textures.get(k) for k, r in zip(m.textures, roles) if r == 'N'), None)
        if normal:
            mat['normalTexture'] = {'index': self.png(normal, '_n', lambda: T.normal_map(normal))}
        world_slots = [i for i, r in enumerate(roles) if r == 'W']
        count = None
        if world_slots and m.textures[world_slots[0]] in self.textures:
            # the game's baked lighting; world maps read the last UV sets, in slot order
            count = len(world_slots)
            lightmap = self.textures[m.textures[world_slots[0]]]
            mat['occlusionTexture'] = {'index': self.png(lightmap, '', lightmap.rgba), 'texCoord': 1}
        if m.alpha_test:
            mat['alphaMode'], mat['alphaCutoff'] = 'MASK', round(m.alpha_test / 255, 3)
        elif m.blend in (S.BLEND_ADDITIVE, S.BLEND_ALPHA):
            mat['alphaMode'] = 'BLEND'
        return self.g.add('materials', mat), count

    def export(self, out_path, include_hidden):
        g = self.g
        stats = {'objects': 0, 'hidden_skipped': 0, 'unsupported_skipped': 0, 'triangles': 0}
        for obj in S.objects(self.scn):
            if not obj.created and not include_hidden:
                stats['hidden_skipped'] += 1
                continue
            prims = []
            for rec in obj.meshes:
                if S.vertex_count(rec) == 0:
                    continue
                mat = self.material(S.mesh_material(rec))
                if mat is None:
                    stats['unsupported_skipped'] += 1
                    continue
                index, world_count = mat
                nuv = S.uv_set_count(rec)
                second = nuv - world_count if world_count and nuv - world_count >= 0 else None
                pos, nrm, col, t0, t1, idx = S.decode_mesh(rec, self.scv, second)
                if not idx:
                    continue
                vc = len(pos) // 12
                attrs = {'POSITION': g.accessor(pos, FLOAT, vc, 'VEC3', ARRAY_BUFFER, 3),
                         'NORMAL': g.accessor(nrm, FLOAT, vc, 'VEC3', ARRAY_BUFFER),
                         'COLOR_0': g.accessor(col, FLOAT, vc, 'VEC4', ARRAY_BUFFER),
                         'TEXCOORD_0': g.accessor(t0, FLOAT, vc, 'VEC2', ARRAY_BUFFER)}
                if t1 is not None:
                    attrs['TEXCOORD_1'] = g.accessor(t1, FLOAT, vc, 'VEC2', ARRAY_BUFFER)
                elif index is not None and 'occlusionTexture' in g.j['materials'][index]:
                    attrs['TEXCOORD_1'] = attrs['TEXCOORD_0']
                prim = {'attributes': attrs, 'indices': g.accessor(struct.pack('<%dH' % len(idx), *idx), USHORT,
                                                                   len(idx), 'SCALAR', ELEMENT_ARRAY_BUFFER)}
                if index is not None:
                    prim['material'] = index
                prims.append(prim)
                stats['triangles'] += len(idx) // 3
            if prims:
                node = g.add('nodes', {'name': '%08x' % obj.owner, 'mesh': g.add('meshes', {'primitives': prims})})
                g.j['scenes'][0]['nodes'].append(node)
                stats['objects'] += 1
        g.save(out_path)
        stats.update(materials=len(g.j['materials']), textures=len(g.j['images']))
        return stats


def spawn_point(nqb, zone):
    """Position of the zone's first restart node, from its node array."""
    if nqb:
        for node in QB(nqb).globals.get(qbkey(zone + '_nodearray'), []):
            if isinstance(node, dict) and node.get(qbkey('class')) == qbkey('restart') and qbkey('pos') in node:
                return list(node[qbkey('pos')])
    return DEFAULT_SPAWN


def export_zone(data_dir, zone, out_dir, global_tex):
    """Write <out_dir>/<zone>/<zone>.glb, <zone>_LOD.glb (when the zone has one) and textures/. Returns the
    world.json entry."""
    zones = os.path.join(data_dir, 'ZONES')
    zdir = os.path.join(out_dir, zone)
    shutil.rmtree(zdir, ignore_errors=True)
    tex_dir = os.path.join(zdir, 'textures')
    os.makedirs(tex_dir)
    files = pak_files(os.path.join(zones, zone + '.PAK.PS3'))
    if qbkey('.scn') not in files:
        raise SystemExit('%s: no scene in %s' % (zone, os.path.join(zones, zone + '.PAK.PS3')))
    vram = pak_files(os.path.join(zones, zone + '_VRAM.PAK.PS3'))
    entry = {'spawn': spawn_point(files.get(qbkey('.nqb')), zone), 'glb': '%s/%s.glb' % (zone, zone)}
    entry['stats'] = SceneExport(files, vram, global_tex, tex_dir).export(os.path.join(out_dir, entry['glb']),
                                                                         include_hidden=False)
    lod = pak_files(os.path.join(zones, zone + '_LOD.PAK.PS3'))
    if qbkey('.scn') in lod:
        entry['lod_glb'] = '%s/%s_LOD.glb' % (zone, zone)
        lod_vram = pak_files(os.path.join(zones, zone + '_LOD_VRAM.PAK.PS3'))
        SceneExport(lod, lod_vram, global_tex, tex_dir).export(os.path.join(out_dir, entry['lod_glb']),
                                                              include_hidden=True)
    return entry
