"""Zone -> glTF export. See AGENTS.md "Conversion" for the material rules."""
import math
import os
import re
import shutil
import struct
from array import array

from .havok import world_collision
from .gltf import Gltf, FLOAT, USHORT, ARRAY_BUFFER, ELEMENT_ARRAY_BUFFER
from .pak import pak_files, qbkey
from .qb import FLAGS, QB
from . import scene as S
from . import textures as T
from .shader_recipes import RECIPES, SAMPLERS, UV_INPUTS

# Cut-out shaders whose mask layer samples its own, differently tiled UV set. A glTF material has one base colour
# texture, so the mask can't be baked in; these (ground leaf overlays) are skipped. AGENTS.md "Conversion".
TWO_UV_MASK_SHADERS = {0xE06B5BF4}

# Cut-out shaders have a diffuse, maybe a detail layer, and the mask: at most this many real layers.
MASK_SHADER_LAYERS = 3

# A layer recipe whose base would be this many times blurrier on its UV set than on UV 0 is rejected.
BLURRY = 4.0

# UV sets this coarse (metres per UV unit) are world-map coordinates (zone-wide atlases: 190-860 m), not a layer's.
WORLD_UV_METRES = 150.0

# Alpha-blended materials keep blending with an alpha test up to this reference (it only drops fully clear pixels);
# a hard cut-out would make their soft edges (decals, stains) solid.
BLEND_TEST_MAX = 8

CFV = qbkey('CreatedFromVariable')

# Alternate states: objects (from different creation variables) whose bounds match within this (metres) are one
# prop in two states, of which only one is kept.
ALT_STATE_TOLERANCE = 0.3

# Water normal maps repeat about this often (metres), whatever the mesh's UVs.
WATER_TILE_METRES = 4.0

# Linear RGBA of water surfaces: a dark green-blue, slightly see-through; the look comes from reflections.
WATER_COLOUR = [0.02, 0.045, 0.05, 0.9]

# Debug (convert.py --pink-unmatched): materials whose shader has no recipe come out solid pink.
PINK_UNMATCHED = False

# Shaders whose meshes are left out: puddle overlays (only normal, environment and reflection maps; drawn as opaque
# cloud reflections, see AGENTS.md "Skipped meshes").
SKIPPED_SHADERS = {0x7B278EF6}

# Textures whose meshes are left out wherever they're used: the soft light glow cards (45e6a153), drawn additively on
# the WP bridge's lights and alpha-blended on its floating lights.
SKIPPED_TEXTURES = {0x45E6A153}

DEFAULT_SPAWN = [0.0, 0.0, 0.0]

# Zones without a LOD shell that are part of a world segment, in place. Z_MUSEUM_INT holds the Air and Space
# Museum's glazed wings and interior; Z_MUSEUMS has only the stone blocks around them.
PART_OF = {'Z_MUSEUM_INT': 'Z_MUSEUMS'}


def uses_uv1(mat):
    """Whether a glTF material samples TEXCOORD_1 (the world map)."""
    return 'occlusionTexture' in mat or mat['pbrMetallicRoughness'].get('baseColorTexture', {}).get('texCoord') == 1


def global_textures(data_dir):
    """Shared texture packs many zone materials also use: GLOBAL_ENV_TEX (environment textures) and GLOBAL_AD_TEX
    (billboard and poster advertisements)."""
    out = {}
    for name in ('GLOBAL_ENV_TEX', 'GLOBAL_AD_TEX'):
        pak = os.path.join(data_dir, 'PAK', name + '%s.PAK.PS3')
        files, vram = pak_files(pak % ''), pak_files(pak % '_VRAM')
        out.update(T.load_textures(files.get(qbkey('.tex'), b''), vram.get(qbkey('.tvx')) or files.get(qbkey('.tvx'), b'')))
    return out


class SceneExport:
    def __init__(self, files, vram, global_tex, tex_dir):
        self.scn = files[qbkey('.scn')]
        self.scv = vram.get(qbkey('.scv')) or files[qbkey('.scv')]
        zone_tex = T.load_textures(files.get(qbkey('.tex'), b''), vram.get(qbkey('.tvx')) or
                                   files.get(qbkey('.tvx'), b''))
        self.textures = {**global_tex, **zone_tex}
        self.materials = S.materials(self.scn)
        # World maps (baked lighting atlases) are the zone's only textures >= 1024 px, but so are some diffuse atlases
        # (building fronts, skylines). Those are some material's first slot; a world map never is.
        first = {m.textures[0] for m in self.materials.values() if m.textures}
        self.world = {k for k, t in zone_tex.items() if max(t.w, t.h) >= T.WORLD_SIZE and k not in first}
        self.tex_dir = tex_dir
        # materials with vertex alpha below 1 somewhere: their alpha (blends, fades) comes from the vertices
        self.vertex_alpha = set()
        # metres per UV unit of UV sets 0-3, from each material's largest mesh (for checking layer recipes)
        self.uv_density, sizes = {}, {}
        for obj in S.objects(self.scn):
            for rec in obj.meshes:
                vc, mk = S.vertex_count(rec), S.mesh_material(rec)
                if not vc:
                    continue
                if mk not in self.vertex_alpha and S.min_vertex_alpha(rec, self.scv) < 0xF0:
                    self.vertex_alpha.add(mk)
                if vc > sizes.get(mk, 0):
                    sizes[mk] = vc
                    pos, _, _, _, _, idx = S.decode_mesh(rec, self.scv, None)
                    if idx:
                        p = struct.unpack('<%df' % (len(pos) // 4), pos)
                        shader = self.materials[mk].shader if mk in self.materials else None
                        uvs = [input_uv(rec, self.scv, shader, k) for k in range(4)]
                        self.uv_density[mk] = [metres_per_uv(p, u, idx) if any(u) else 0.0 for u in uvs]
        self.g = Gltf('THPG-Drone converter')
        self.cache = {}
        self.diffuse_slot = {}
        self.layered = set()  # materials exported with a layer recipe: their meshes carry raw UV sets 0-3
        # world-map slot count per shader; materials lacking a world map keep the slot filled with something else
        self.world_slots = {}
        # per shader: is +0x110 a colour (all of its materials in 0-1), does +0x120 hold UV scales (some above 1)
        self.colour_shaders, self.scale_shaders = {}, {}
        for m in self.materials.values():
            r = self.roles(m)
            n = len(r) - len(r.rstrip('W'))
            self.world_slots[m.shader] = max(n, self.world_slots.get(m.shader, 0))
            c, sc = m.consts.get(0x110), m.consts.get(0x120)
            self.colour_shaders[m.shader] = self.colour_shaders.get(m.shader, True) and bool(c) and all(
                0 <= x <= 1 for x in c)
            self.scale_shaders[m.shader] = self.scale_shaders.get(m.shader, False) or bool(sc) and max(sc[:3]) > 1.01

    def roles(self, m):
        return S.slot_roles(m.textures, self.textures, self.world)

    def layer_count(self, m, roles):
        """Layer slots holding real textures (placeholders don't count)."""
        return sum(1 for k, r in zip(m.textures, roles)
                   if r == 'L' and k in self.textures and not self.textures[k].placeholder())

    def base_slot(self, m, roles):
        """The diffuse slot, or None without layers: the first layer read with a Diffuse sampler (SAMPLERS), even a
        flat placeholder (the surface is then a flat tint: metal, glass, cloth). For shaders the material library
        doesn't describe: the first slot when it is a layer, else the first real layer."""
        layers = [i for i, r in enumerate(roles) if r == 'L' and m.textures[i] in self.textures]
        if not layers:
            return None
        names = SAMPLERS.get(m.shader)
        if names:
            diffuse = [i for i in layers if 'Diffuse' in names[i]]
            if diffuse:
                return diffuse[0]
        if roles[0] == 'L' and layers[0] == 0:
            return 0
        real = [i for i in layers if not self.textures[m.textures[i]].placeholder()]
        return (real or layers)[0]

    def tint(self, m):
        """The material's RGBA tint: at the address the shader's recipe reads the base tint from, else +0x110 for
        shaders where it is one (colour components in 0-1 in all of the shader's materials). None otherwise, and for an
        alpha of 0 (water and some effect shaders keep other values there)."""
        recipe_tint = RECIPES.get(m.shader, {}).get('base', {}).get('tint')
        known = recipe_tint is not None and recipe_tint[0] == 'm' and recipe_tint[2] == 0
        v = m.consts.get(recipe_tint[1] if known else 0x110)
        if not v or not (known or self.colour_shaders.get(m.shader)) or v[3] <= 0:
            return None
        return list(v)

    def uv_scale(self, m, slot):
        """The UV scale of the diffuse in `slot`: the one its shader's recipe reads it with (base, layer or mask),
        else +0x120 x for shaders that keep layer scales there (shaders where some material has a component above 1,
        which a colour never has). 1 otherwise."""
        recipe = RECIPES.get(m.shader)
        if recipe:
            uses = [recipe['base'], recipe['alpha']['mask']] + [x for L in recipe['layers'] for x in (L, L['alpha']['mask'])]
            for u in uses:
                if u and u['slot'] == slot and u['uv'] is not None:
                    s = 1.0
                    for r in u['scale']:
                        s *= r[1] if r[0] == 'k' else m.consts.get(r[1], (1.0,) * 4)[r[2]]
                    return s if 0.01 < s < 1000 else 1.0
            return 1.0  # the recipe doesn't read this slot with a scale; +0x120 is something else in this shader
        v = m.consts.get(0x120)
        if not v or not self.scale_shaders.get(m.shader) or not 0.01 < v[0] < 1000:
            return 1.0
        return v[0]

    @staticmethod
    def reflective(m, roles):
        """Reflects an environment map all over (glass, polished metal). Terrain shaders' WetCube reflects only where
        their WetMask paints wet patches: grass, roads and pavements stay matte."""
        names = SAMPLERS.get(m.shader)
        return any(r == 'E' and not (names and names[i] == 'WetCube') for i, r in enumerate(roles))

    def png(self, tex, suffix, rgba, clamp=0):
        """glTF texture index of a texture written as a PNG."""
        return self.g.texture(self.png_file(tex, suffix, rgba), clamp)

    def png_file(self, tex, suffix, rgba):
        """A texture written as a PNG, without a glTF texture: the uri. The layered materials' textures are files of
        their own, never glTF textures: Bevy's glTF loader loads every glTF texture (sRGB unless a material uses it
        as a normal map, with the glTF's sampler), and a path loaded twice keeps the first load's settings."""
        name = '%08x%s.png' % (tex.key, suffix)
        path = os.path.join(self.tex_dir, name)
        if not os.path.exists(path):
            with open(path, 'wb') as f:
                f.write(T.png(rgba(), tex.w, tex.h))
        return 'textures/' + name

    def cutout_mask(self, m, roles, base):
        """Mask layer of a cut-out shader: the last layer before the world-map and env slots. Only simple shaders
        (up to MASK_SHADER_LAYERS layers) are cut-outs; in the multi-layer terrain shaders that slot is a blend or
        puddle map, and baking it in cut whole roads away."""
        if self.layer_count(m, roles) > MASK_SHADER_LAYERS:
            return None
        i = len(m.textures) - 1 - self.world_slots.get(m.shader, 0)
        while i > base and roles[i] in 'WE':
            i -= 1
        t = self.textures.get(m.textures[i]) if i > base and roles[i] == 'L' else None
        return t if t and t.cutout_mask() else None

    def material(self, key):
        """(glTF material index or None, world-map slot count or None, UV0 scale, water?), or None when the mesh must
        be skipped."""
        if key not in self.cache:
            self.cache[key] = self._material(key)
        return self.cache[key]

    def _material(self, key):
        m = self.materials.get(key)
        if not m:
            return None, None, 1.0, False
        additive = m.blend == S.BLEND_ADDITIVE
        if additive or m.shader in SKIPPED_SHADERS or SKIPPED_TEXTURES & set(m.textures):
            return None  # light effects (shafts, cones, flares, glows): glTF has no additive blending; puddles
        if PINK_UNMATCHED and m.shader not in RECIPES:
            self.diffuse_slot[key] = 0
            return self.g.add('materials', {'name': 'pink_%08x' % m.shader, 'doubleSided': True,
                                             'pbrMetallicRoughness': {'baseColorFactor': [1.0, 0.0, 1.0, 1.0],
                                                                      'metallicFactor': 0.0, 'roughnessFactor': 0.9}}), \
                None, 1.0, False
        if m.shader in RECIPES and not additive:
            layered = self.layered_material(key, m, RECIPES[m.shader])
            if layered is not None:
                return layered
        roles = self.roles(m)
        mat = {'name': '%08x' % key, 'doubleSided': bool(m.flags & S.TWO_SIDED_FLAG),
               'pbrMetallicRoughness': {'metallicFactor': 0.0, 'roughnessFactor': 0.9}}
        n = next((i for i, r in enumerate(roles) if r == 'N'), None)
        normal = self.textures.get(m.textures[n]) if n is not None else None
        if roles[:1] == 'N' and normal and self.layer_count(m, roles) == 0:
            # Water: the game's shader draws it from scrolling normal maps and reflections alone, with no diffuse.
            # The app recognises the name and animates the normal map.
            mat.update(name='water_%08x' % key, alphaMode='BLEND',
                       normalTexture={'index': self.png(normal, '_n', lambda: T.normal_map(normal), m.address[n])})
            mat['pbrMetallicRoughness'] = {'baseColorFactor': WATER_COLOUR, 'metallicFactor': 0.0,
                                           'roughnessFactor': 0.05}
            return self.g.add('materials', mat), None, 1.0, True
        b = self.base_slot(m, roles)
        base = self.textures[m.textures[b]] if b is not None else None
        flat = base is not None and base.placeholder()
        tint = self.tint(m) or [1.0, 1.0, 1.0, 1.0]
        # the game multiplies in gamma space; glTF factors are linear, 0-1
        colour = [min(1.0, srgb_to_linear(tint[c] * (base.mean()[c] if flat else 1.0))) for c in range(3)]
        alpha = tint[3] if m.blend == S.BLEND_ALPHA else 1.0
        pbr = mat['pbrMetallicRoughness']
        if colour != [1.0, 1.0, 1.0] or alpha != 1.0:
            pbr['baseColorFactor'] = [round(x, 4) for x in colour] + [round(alpha, 4)]
        alpha_test = m.alpha_test
        mask = None
        if base and not flat:
            if (m.alpha_test or m.blend == S.BLEND_ALPHA) and not base.has_alpha():
                mask = self.cutout_mask(m, roles, b)
                if mask and m.shader in TWO_UV_MASK_SHADERS:
                    return None
                if not mask and self.layer_count(m, roles) > MASK_SHADER_LAYERS:
                    alpha_test = 0  # nothing in the exported material for the test to act on
            if additive:
                index = self.png(base, '_add', lambda: T.additive(base), m.address[b])
            elif mask:
                index = self.png(base, '_m%08x' % mask.key, lambda: T.masked(base, mask.cutout_mask()), m.address[b])
            else:
                index = self.png(base, '', base.rgba, m.address[b])
            pbr['baseColorTexture'] = {'index': index}
        if normal:
            mat['normalTexture'] = {'index': self.png(normal, '_n', lambda: T.normal_map(normal), m.address[n])}
        if flat and self.reflective(m, roles):
            # a flat tint with an environment map: glass, polished metal; reflections carry the look
            pbr['metallicFactor'], pbr['roughnessFactor'] = 0.8, 0.08
        world_slots = [i for i, r in enumerate(roles) if r == 'W']
        count = None
        if world_slots and m.textures[world_slots[0]] in self.textures:
            # the game's baked lighting; world maps read the last UV sets, in slot order
            count = len(world_slots)
            lightmap = self.textures[m.textures[world_slots[0]]]
            ref = {'index': self.png(lightmap, '', lightmap.rgba, m.address[world_slots[0]]), 'texCoord': 1}
            if (base is None or flat) and self.layer_count(m, roles) == 0 and 'E' not in roles:
                # only placeholders: the surface's shading comes entirely from the world map (cloth, tarps), tinted
                pbr['baseColorTexture'] = ref
            else:
                mat['occlusionTexture'] = ref
        if (m.blend == S.BLEND_ALPHA and alpha == 1.0 and base is not None and not flat and not mask
                and not base.has_alpha() and key not in self.vertex_alpha):
            return None  # a blended decal whose alpha comes from somewhere glTF can't express: it'd be a solid square
        if alpha_test and not (m.blend == S.BLEND_ALPHA and alpha_test <= BLEND_TEST_MAX):
            mat['alphaMode'], mat['alphaCutoff'] = 'MASK', round(alpha_test / 255, 3)
        elif m.blend in (S.BLEND_ADDITIVE, S.BLEND_ALPHA):
            mat['alphaMode'] = 'BLEND'
        scale = 1.0 if 'baseColorTexture' not in pbr or pbr['baseColorTexture'].get('texCoord') else self.uv_scale(m, b)
        # Meshes with a UV set per texture slot give each slot its own; the diffuse then isn't always on set 0.
        self.diffuse_slot[key] = b if b and not flat else 0
        return self.g.add('materials', mat), count, scale, False

    def layered_material(self, key, m, recipe):
        """A material composed like the game's shader (shader_recipes.py): glTF extras `thpg_layers` with the base
        layer, up to 3 lerped layers and the alpha factors, drawn by the app's layered material. None when the recipe
        doesn't fit (missing textures), so the plain export applies."""
        def ref(r):
            if r is None:
                return 1.0
            if r[0] == 'k':
                return r[1]
            return m.consts.get(r[1], (1.0, 1.0, 1.0, 1.0))[r[2]]

        def tint(r):
            if r and r[0] == 'm' and r[2] == 0:
                v = m.consts.get(r[1], (1.0, 1.0, 1.0, 1.0))
                return [round(srgb_to_linear(x), 4) for x in v[:3]]
            v = round(srgb_to_linear(ref(r)), 4)
            return [v, v, v]

        def scale(refs):
            s = 1.0
            for r in refs:
                s *= ref(r)
            return round(s, 5)

        def tex(slot, colour):
            if slot is None or slot >= len(m.textures) or m.textures[slot] not in self.textures:
                return None
            t = self.textures[m.textures[slot]]
            if t.usage == 1 or t.key in self.world:
                return None
            # its own file: the app loads layer textures as linear data, apart from the glTF's sRGB textures
            return self.png_file(t, '_l', t.rgba)

        def mask(a):
            if not a or not a['mask']:
                return None
            uri = tex(a['mask']['slot'], False)
            if uri is None:
                return None
            return {'tex': uri, 'uv': a['mask']['uv'], 'scale': scale(a['mask']['scale']),
                    'channel': 'xyzw'.index(a['mask']['ch']), 'clamp': m.address[a['mask']['slot']]}

        # Guards: a recipe that doesn't fit this material (a decoding mistake, or a program variant the log never
        # showed) falls back to the plain export, which handles flat tints, glass and normal-map-first shaders.
        roles = self.roles(m)
        names = SAMPLERS.get(m.shader)
        b = recipe['base']
        if b['uv'] is None or b['uv'] > 3 or b['slot'] >= len(roles) or roles[b['slot']] != 'L':
            return None
        if b['slot'] != self.base_slot(m, roles) or self.textures.get(m.textures[b['slot']]) is None:
            return None  # the recipe's base isn't the diffuse: a decoding mistake (e.g. a spec map read as the base)
        flat = self.textures[m.textures[b['slot']]].placeholder()
        decal = False
        if flat:
            # a flat tint: the plain export handles plain ones (glass, metal, cloth); the layered material takes blended
            # decals shaped by a mask (blob shadows, stains), which the plain export can't cut out, and flat bases with
            # detail layers (painted kerbs, trims, curtains behind window glass)
            am = recipe['alpha']['mask']
            mask_tex = am and am['slot'] < len(m.textures) and self.textures.get(m.textures[am['slot']])
            decal = m.blend == S.BLEND_ALPHA and mask_tex and not mask_tex.placeholder() and roles[am['slot']] == 'L'
        dens = self.uv_density.get(key)
        overlay = m.alpha_test or m.blend == S.BLEND_ALPHA
        base_uv = b['uv']
        # UV 0, or the finest set when the mesh stores no UV 0 (its shader's vertex program doesn't read it)
        ref_density = dens[0] if dens and dens[0] > 0 else min((x for x in dens or () if x > 0), default=0)
        if dens and base_uv and not overlay and dens[base_uv] > BLURRY * ref_density:
            return None  # an opaque base far blurrier on its UV set than the mesh's texture UVs: not how the game maps it
        base_tex = tex(b['slot'], True)
        if base_tex is None:
            return None
        alpha = {'tex': recipe['alpha']['tex'], 'vc': recipe['alpha']['vc'],
                 'value': round(min(1.0, ref(recipe['alpha']['const'])), 4), 'mask': mask(recipe['alpha'])}  # some set 100
        am = recipe['alpha']['mask']
        if am and (am['slot'] >= len(roles) or roles[am['slot']] != 'L'):
            # the recipe's alpha reads an environment / normal map here: that program variant writes something else
            # to alpha (the log never showed this material's); its cut-out is the base texture's alpha
            alpha = {'tex': True, 'vc': False, 'value': 1.0, 'mask': None}
        out = {'base': {'tex': base_tex, 'uv': base_uv, 'scale': scale(b['scale']), 'tint': tint(b['tint']),
                        'clamp': m.address[b['slot']]},
               'alpha': alpha, 'layers': []}
        # the normal map: its own fetch (UV set and tiling, often not the diffuse's: m_psPass0Tiling.y,
        # m_psNormalTiling); recipes without one (kept from older logs) use the Pass0Normal slot on the base's
        rn = recipe.get('normal')
        n = rn['slot'] if rn and rn['slot'] < len(roles) and roles[rn['slot']] == 'N' else next(
            (i for i, r in enumerate(roles) if r == 'N' and (not names or names[i] == 'Pass0Normal')),
            next((i for i, r in enumerate(roles) if r == 'N'), None))
        normal = self.textures.get(m.textures[n]) if n is not None else None
        if normal and not normal.placeholder():
            nuv, nscale = (rn['uv'], scale(rn['scale'])) if rn and rn['slot'] == n and rn['uv'] <= 3 else \
                (base_uv, out['base']['scale'])
            out['normal'] = {'tex': self.png_file(normal, '_ln', lambda: T.normal_map(normal)), 'uv': nuv,
                             'scale': nscale}
        # a colour layer on UV coordinates as coarse as a world map's (repeating less than every WORLD_UV_METRES) is one
        # flat colour over the mesh: the vertex program feeds that layer other coordinates. Masks on coarse sets are
        # leaf patches, as in the game.
        dens = dens or [1.0] * 4
        detail = False  # a layer adding texture detail
        for L in recipe['layers']:
            if L['slot'] >= len(roles) or roles[L['slot']] != 'L':
                continue  # the material fills this layer's slot with something else (a world map): unused
            if names and 'Diffuse' not in names[L['slot']]:
                continue  # a spec or mask map decoded as a colour layer
            if L['uv'] is not None and L['uv'] <= 3 and dens[L['uv']] > WORLD_UV_METRES:
                continue
            t = tex(L['slot'], True)
            a = L['alpha']
            weight = ref(a['const']) if a['const'] else 1.0
            if t is None or L['uv'] is None or L['uv'] > 3 or weight <= 0:
                continue
            if self.textures[m.textures[L['slot']]].placeholder() and not a['mask']:
                continue  # an unused layer slot
            detail = detail or not self.textures[m.textures[L['slot']]].placeholder() or bool(
                a['mask'] and a['mask']['slot'] < len(m.textures) and m.textures[a['mask']['slot']] in self.textures
                and not self.textures[m.textures[a['mask']['slot']]].placeholder())
            out['layers'].append({'tex': t, 'uv': L['uv'], 'scale': scale(L['scale']), 'tint': tint(L['tint']),
                                  'clamp': m.address[L['slot']],
                                  'alpha': {'tex': a['tex'], 'vc': a['vc'], 'value': round(weight, 4),
                                            'mask': mask(a)}})
        if any(x['mask'] and x['mask']['uv'] > 3 for x in [out['alpha']] + [l['alpha'] for l in out['layers']]):
            return None
        if flat and not decal and not detail:
            return None  # only the flat tint: the plain export draws it
        mat = {'name': '%08x' % key, 'doubleSided': bool(m.flags & S.TWO_SIDED_FLAG), 'extras': {'thpg_layers': out},
               'pbrMetallicRoughness': {'metallicFactor': 0.0, 'roughnessFactor': 0.9}}
        if self.reflective(m, roles) and (flat or m.blend == S.BLEND_ALPHA):
            mat['pbrMetallicRoughness']['roughnessFactor'] = 0.1  # glass: the game reflects its environment map
        # Transparent draws can't batch, so blending is kept only where the recipe can really fade: an alpha below 1
        # or vertex alpha. Texture alpha and masks alone are cut-outs (as in most of the game's blended layers).
        base_alpha = out['alpha']['tex'] and self.textures[m.textures[b['slot']]].has_alpha()
        cutout = base_alpha or out['alpha']['mask'] is not None
        # decals (blob shadows, stains) fade by their mask's soft edges, not a cut-out of it
        mask = out['alpha']['mask']
        soft_mask = decal and mask and self.textures[m.textures[recipe['alpha']['mask']['slot']]].soft_alpha(
            mask['channel'])
        fades = (out['alpha']['value'] < 0.999 or out['alpha']['vc'] and key in self.vertex_alpha
                 or base_alpha and self.textures[m.textures[b['slot']]].soft_alpha() or soft_mask)
        if m.alpha_test and not (m.blend == S.BLEND_ALPHA and m.alpha_test <= BLEND_TEST_MAX):
            mat['alphaMode'], mat['alphaCutoff'] = 'MASK', round(m.alpha_test / 255, 3)
        elif m.blend == S.BLEND_ALPHA and fades:
            mat['alphaMode'] = 'BLEND'
        elif m.blend == S.BLEND_ALPHA and cutout:
            mat['alphaMode'], mat['alphaCutoff'] = 'MASK', 0.5
        self.layered.add(key)
        return self.g.add('materials', mat), None, 1.0, False

    def export(self, out_path, include_hidden, center=None, instances=(), gated=None, removed=(), local=()):
        """Write the scene under one root node placed at `center` (default: the centre of its own bounds), with
        vertices relative to it, so every mesh shares the zone's origin for distance-based LOD switching.
        `instances`: (master object key, position, quaternion, scale, creation variable or None) of node-array
        placements of hidden master objects (props modelled around their own origin).
        `gated`: {object owner: (creation variable, node count of that variable)} of objects not created at level
        start but by a script variable (unlocked areas, game progress); they're kept, except alternate states (see
        resolve_alternates). `removed`: owners left out (breakables). `local`: LevelObject owners, modelled around
        their own origin and placed only through `instances`, even when created at level start. Returns (stats, center, bounds min, bounds max)."""
        g = self.g
        gated = gated or {}
        stats = {'objects': 0, 'hidden_skipped': 0, 'unsupported_skipped': 0, 'triangles': 0, 'instances': 0,
                 'gated': 0, 'alternates_dropped': 0, 'removed': 0}
        masters = {m for m, *_ in instances}
        decoded = []  # (owner, [(material index, pos, nrm, col, t0, t1, idx)], bounds, variable or None)
        master_meshes = {}
        for obj in S.objects(self.scn):
            if obj.owner in removed and obj.owner not in masters:
                stats['removed'] += 1
                continue
            master = obj.owner in masters and (not obj.created or obj.owner in local)
            if obj.owner in local and not master:
                stats['hidden_skipped'] += 1
                continue
            g_ = None if obj.created or include_hidden or master else gated.get(obj.owner)
            var = g_[0] if g_ else None
            if not obj.created and not include_hidden and not master and var is None:
                stats['hidden_skipped'] += 1
                continue
            meshes = self.decode_object(obj, stats)
            if not meshes:
                continue
            if master:
                master_meshes[obj.owner] = meshes
                continue
            blo, bhi = [float('inf')] * 3, [float('-inf')] * 3
            for m in meshes:
                p = m[1]
                for k in range(3):
                    blo[k], bhi[k] = min(blo[k], *p[k::3]), max(bhi[k], *p[k::3])
            decoded.append((obj.owner, meshes, (blo, bhi), var))
        decoded, losers = resolve_alternates(decoded, gated, stats)
        instances = [i for i in instances if i[4] not in losers]
        lo, hi = [float('inf')] * 3, [float('-inf')] * 3
        for _, _, (blo, bhi), var in decoded:
            stats['gated'] += var is not None
            for k in range(3):
                lo[k], hi[k] = min(lo[k], blo[k]), max(hi[k], bhi[k])
        if not decoded:
            lo = hi = [0.0] * 3
        if center is None:
            center = [(a + b) / 2 for a, b in zip(lo, hi)]
        root = g.add('nodes', {'name': 'zone', 'translation': center, 'children': []})
        g.j['scenes'][0]['nodes'].append(root)
        for owner, meshes, _, _ in decoded:
            node = g.add('nodes', {'name': '%08x' % owner, 'mesh': self.mesh(meshes, center, stats)})
            g.j['nodes'][root]['children'].append(node)
            stats['objects'] += 1
        shared = {}
        for k, (master, pos, rot, scale, _) in enumerate(instances):
            if master not in master_meshes:
                continue
            if master not in shared:
                shared[master] = self.mesh(master_meshes[master], (0.0, 0.0, 0.0), stats)
            node = {'name': '%08x_%d' % (master, k), 'mesh': shared[master],
                    'translation': [pos[i] - center[i] for i in range(3)], 'rotation': list(rot)}
            if scale != (1.0, 1.0, 1.0):
                node['scale'] = list(scale)
            g.j['nodes'][root]['children'].append(g.add('nodes', node))
            stats['instances'] += 1
        g.save(out_path)
        stats.update(materials=len(g.j['materials']), textures=len(g.j['images']))
        return stats, center, lo, hi

    def decode_object(self, obj, stats):
        meshes = []
        turn = S.normal_turn(obj.meshes, self.scv)
        for rec in obj.meshes:
            if S.vertex_count(rec) == 0:
                continue
            mat = self.material(S.mesh_material(rec))
            if mat is None:
                stats['unsupported_skipped'] += 1
                continue
            index, world_count, scale, water = mat
            if S.mesh_material(rec) in self.layered:
                pos, nrm, col, _, _, idx = S.decode_mesh(rec, self.scv, None, turn=turn)
                if not idx:
                    continue
                shader = self.materials[S.mesh_material(rec)].shader
                raw = [input_uv(rec, self.scv, shader, k) for k in range(4)]  # the recipe's UV sets: In.UV0-3
                sets = [struct.unpack('<%df' % (2 * S.vertex_count(rec)), r) for r in raw]
                tan = struct.pack('<%df' % (4 * S.vertex_count(rec)), *(
                    x for v in range(S.vertex_count(rec)) for x in (*sets[2][2 * v:2 * v + 2], *sets[3][2 * v:2 * v + 2])))
                meshes.append((index, struct.unpack('<%df' % (len(pos) // 4), pos), nrm, col,
                               raw[0], raw[1], idx, tan))
                continue
            nuv = S.uv_set_count(rec)
            second = nuv - world_count if world_count and nuv - world_count >= 0 else None
            slot = self.diffuse_slot.get(S.mesh_material(rec), 0)
            first = slot if slot and nuv == len(self.materials[S.mesh_material(rec)].textures) else 0
            pos, nrm, col, t0, t1, idx = S.decode_mesh(rec, self.scv, second, first, turn)
            if not idx:
                continue
            p = struct.unpack('<%df' % (len(pos) // 4), pos)
            if water:
                scale = WATER_TILE_METRES and metres_per_uv(p, t0, idx) / WATER_TILE_METRES
            if scale != 1.0:
                t0 = struct.pack('<%df' % (len(t0) // 4), *(x * scale for x in struct.unpack('<%df' % (len(t0) // 4), t0)))
            meshes.append((index, p, nrm, col, t0, t1, idx, None))
        return meshes

    def mesh(self, meshes, origin, stats):
        """glTF mesh of decoded meshes, positions relative to `origin`."""
        g = self.g
        prims = []
        for index, p, nrm, col, t0, t1, idx, tan in meshes:
            vc = len(p) // 3
            pos = struct.pack('<%df' % len(p), *(v - origin[i % 3] for i, v in enumerate(p)))
            attrs = {'POSITION': g.accessor(pos, FLOAT, vc, 'VEC3', ARRAY_BUFFER, 3),
                     'NORMAL': g.accessor(nrm, FLOAT, vc, 'VEC3', ARRAY_BUFFER),
                     'COLOR_0': g.accessor(col, FLOAT, vc, 'VEC4', ARRAY_BUFFER),
                     'TEXCOORD_0': g.accessor(t0, FLOAT, vc, 'VEC2', ARRAY_BUFFER)}
            if t1 is not None:
                attrs['TEXCOORD_1'] = g.accessor(t1, FLOAT, vc, 'VEC2', ARRAY_BUFFER)
            elif index is not None and uses_uv1(g.j['materials'][index]):
                attrs['TEXCOORD_1'] = attrs['TEXCOORD_0']
            if tan is not None:
                attrs['TANGENT'] = g.accessor(tan, FLOAT, vc, 'VEC4', ARRAY_BUFFER)  # UV sets 2 and 3, packed
            prim = {'attributes': attrs, 'indices': g.accessor(struct.pack('<%dH' % len(idx), *idx), USHORT,
                                                               len(idx), 'SCALAR', ELEMENT_ARRAY_BUFFER)}
            if index is not None:
                prim['material'] = index
            prims.append(prim)
            stats['triangles'] += len(idx) // 3
        return g.add('meshes', {'primitives': prims})


def srgb_to_linear(x):
    """A gamma-space colour factor (the game's shaders multiply textures, tints and vertex colours as stored) as the
    linear factor that gives the same result on linear colours; above 1 (overbright tints) by the 2.2 power."""
    if x <= 0:
        return 0.0
    if x > 1:
        return x ** 2.2
    return x / 12.92 if x <= 0.04045 else ((x + 0.055) / 1.055) ** 2.4


def input_uv(rec, scv, shader, k):
    """Little-endian f32x2 buffer of vertex UV input In.UVk, the UV set index recipes use. Meshes store only the inputs
    their shader's vertex program reads (UV_INPUTS), packed; an input it doesn't read is zero."""
    inputs = UV_INPUTS.get(shader)
    if not inputs or S.uv_set_count(rec) != len(inputs):
        return S.uv_set(rec, scv, k)
    if k not in inputs:
        return bytes(8 * S.vertex_count(rec))
    return S.uv_set(rec, scv, inputs.index(k))


def metres_per_uv(p, t0, idx):
    """World distance per UV unit of a mesh's first UV set (area-weighted)."""
    uv = struct.unpack('<%df' % (len(t0) // 4), t0)
    wa = ua = 0.0
    for k in range(0, len(idx), 3):
        a, b, c = idx[k:k + 3]
        e1 = [p[3 * b + i] - p[3 * a + i] for i in range(3)]
        e2 = [p[3 * c + i] - p[3 * a + i] for i in range(3)]
        cx = (e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0])
        wa += math.sqrt(sum(x * x for x in cx))
        ua += abs((uv[2 * b] - uv[2 * a]) * (uv[2 * c + 1] - uv[2 * a + 1]) -
                  (uv[2 * c] - uv[2 * a]) * (uv[2 * b + 1] - uv[2 * a + 1]))
    return math.sqrt(wa / ua) if ua > 0 else 1.0


def quaternion(angles):
    """Node `angles` (radians, x y z) as a glTF quaternion (x, y, z, w): yaw about Y, then pitch about X, then roll
    about Z, i.e. R = Ry * Rx * Rz."""
    def q(axis, a):
        s = math.sin(a / 2)
        return [s if i == axis else 0.0 for i in range(3)] + [math.cos(a / 2)]

    def mul(a, b):
        ax, ay, az, aw = a
        bx, by, bz, bw = b
        return [aw * bx + ax * bw + ay * bz - az * by, aw * by - ax * bz + ay * bw + az * bx,
                aw * bz + ax * by - ay * bx + az * bw, aw * bw - ax * bx - ay * by - az * bz]
    return mul(mul(q(1, angles[1]), q(0, angles[0])), q(2, angles[2]))


def same_bounds(a, b):
    return all(abs(a[0][k] - b[0][k]) < ALT_STATE_TOLERANCE and abs(a[1][k] - b[1][k]) < ALT_STATE_TOLERANCE
               for k in range(3))


def resolve_alternates(decoded, gated, stats):
    """Drop alternate states among gated objects. A gated object matching the bounds of one created at start is a
    replacement for it (dropped); gated objects matching ones of another variable link the two variables, and of
    each linked group only the variable with the most nodes is kept. Returns (kept objects, dropped variables)."""
    same = same_bounds
    parent = {}
    def find(v):
        while parent.setdefault(v, v) != v:
            v = parent[v]
        return v
    dropped = set()
    for i, (owner, _, box, var) in enumerate(decoded):
        if var is None:
            continue
        for other, _, obox, ovar in decoded:
            if ovar == var or not same(box, obox):
                continue
            if ovar is None:
                dropped.add(owner)
            else:
                parent[find(var)] = find(ovar)
    groups = {}
    for v in list(parent):
        groups.setdefault(find(v), []).append(v)
    counts = dict(gated.values())
    losers = set()
    for vs in groups.values():
        keep = min(vs, key=lambda v: (-counts.get(v, 0), str(v)))  # a variable may be a tuple of them
        losers.update(v for v in vs if v != keep)
    kept = [d for d in decoded if d[0] not in dropped and d[3] not in losers]
    stats['alternates_dropped'] = len(decoded) - len(kept)
    return kept, losers


def mission_scripts(data_dir):
    """The scripts and node arrays of all missions (MISSIONS/*.PAK.PS3), concatenated."""
    out = []
    mdir = os.path.join(data_dir, 'MISSIONS')
    for name in sorted(os.listdir(mdir)) if os.path.isdir(mdir) else ():
        if name.upper().endswith('.PAK.PS3'):
            files = pak_files(os.path.join(mdir, name))
            out += [files[k] for k in (qbkey('.qb'), qbkey('.nqb')) if k in files]
    return b''.join(out)


def mission_variable(var, missions):
    """Whether a creation variable is set by a mission: its objects are that mission's set (a competition stage),
    not part of the world, and aren't exported."""
    for v in var if isinstance(var, tuple) else (var,):
        if isinstance(v, int) and (struct.pack('>I', v) in missions or struct.pack('<I', v) in missions):
            return True
    return False


def lzss(src, size):
    """Decompress a script body (LZSS: 4 KiB window starting at 4078, flag byte per 8 items, LSB first)."""
    ring, r, out, i, flags = bytearray(4096), 4078, bytearray(), 0, 0
    while len(out) < size and i < len(src):
        flags >>= 1
        if not flags & 0x100:
            flags, i = src[i] | 0xFF00, i + 1
        if flags & 1:
            run, i = src[i:i + 1], i + 1
        else:
            off, n = src[i] | (src[i + 1] & 0xF0) << 4, (src[i + 1] & 0x0F) + 3
            run, i = bytes(ring[(off + k) & 4095] for k in range(n)), i + 2
        for c in run:
            out.append(c)
            ring[r], r = c, (r + 1) & 4095
    return bytes(out)


def qb_scripts(qb):
    """{name: decompressed body} of the script items (type 0x00200700) of a QB file, or of QB.PAB's concatenation."""
    out, i = {}, 0
    while True:
        i = qb.find(b'\x00\x20\x07\x00', i)
        if i < 0 or i + 32 > len(qb):
            return out
        name, _, _, _, _, usize, csize = struct.unpack_from('>7I', qb, i + 4)
        if 0 < csize <= usize < 1 << 20 and i + 32 + csize <= len(qb):
            body = qb[i + 32:i + 32 + csize]
            try:
                out.setdefault(name, lzss(body, usize) if csize < usize else body)
            except IndexError:
                pass
        i += 4


# The global script setting every world-state variable to its initial value: `{ var = 0|1 }` structs in a row.
WORLD_STATE_SCRIPT = 0x4C763C30
# `area_unlock_*` structs (QB.PAB) list per locked area the variables of its unlocked state (open gate, ramps, the
# tunnel boat) and of its locked state (closed gate and doors).
UNLOCKED_VARS, LOCKED_VARS = 0x798AF645, 0xED79286A


def world_state(data_dir):
    """{creation variable: created?} of the world as at game start, but with every area unlocked."""
    pab = open(os.path.join(data_dir, 'PAK', 'QB.PAB.PS3'), 'rb').read()
    script = qb_scripts(pab).get(WORLD_STATE_SCRIPT, b'')
    state = {struct.unpack('<I', v)[0]: struct.unpack('<i', x)[0] != 0
             for v, x in re.findall(rb'\x03\x16(.{4})\x17(.{4})\x04', script, re.S)}
    for key, value in ((UNLOCKED_VARS, True), (LOCKED_VARS, False)):
        # struct item: 008c0000 key value-offset next-offset, then the checksum array: 00010d00 count [offset] items
        for m in re.finditer(re.escape(b'\x00\x8c\x00\x00' + struct.pack('>I', key)), pab):
            i = m.end() + 8
            if pab[i:i + 4] == b'\x00\x01\x0d\x00':
                n = struct.unpack_from('>I', pab, i + 4)[0]
                for v in struct.unpack_from('>%dI' % n, pab, i + 8 + (4 if n > 1 else 0)):
                    state[v] = value
    return state


def in_default_world(var, missions, state):
    """Whether objects of a creation variable are exported: created at start (unknown variables: yes), and for one a
    mission sets, only when the world starts with it on (the before state of a mission's change: horror movie poster,
    scaffolding before the mod); off ones are mission sets and after states."""
    if mission_variable(var, missions):
        return all(state.get(v) is True for v in (var if isinstance(var, tuple) else (var,)))
    return created_at_start(var, state)


def created_at_start(var, state):
    """Whether objects of a creation variable exist in the default world (unknown variables: yes)."""
    return all(state.get(v, True) for v in (var if isinstance(var, tuple) else (var,)))


TS = qbkey('TriggerScript')
TRIGGER_KEYS = {qbkey(k) for k in ('name', 'pos', 'angles', 'class', 'CollisionMode', 'CreatedFromVariable',
                                    'TriggerScript')}


def gated_objects(nodes, missions, state):
    """{node name: (creation variable, node count of that variable)} of nodes created by a script variable
    (`CreatedFromVariable`) rather than at level start. Left out: variables off in the default world (world_state)
    or set by a mission (mission_variable), and bare trigger volumes: nodes with only a `TriggerScript` and
    `CollisionMode` besides the placement, which are invisible walls closing locked areas."""
    count, out = {}, {}
    for n in nodes:
        if isinstance(n, dict) and CFV in n:
            count[n[CFV]] = count.get(n[CFV], 0) + 1
    for n in nodes:
        if isinstance(n, dict) and CFV in n and qbkey('name') in n and not (TS in n and set(n) <= TRIGGER_KEYS):
            if in_default_world(n[CFV], missions, state):
                out[n[qbkey('name')]] = (n[CFV], count[n[CFV]])
    return out


# Objects removed by hand that no rule catches: the museum's timed grate, river foam masks, and level objects
# reported in the app (report mode, "object") as unwanted. Scene object owners or node names.
REMOVED = {
    'Z_MUSEUM_INT': {0xE9E2F7DE},
    'Z_BW_BRIDGE': {0xB0ACA0EB},
    'Z_PB_BRIDGE': {0x6BCEA4B0, 0x2E449109, 0xB74DC0B3, 0x7D1E133D, 0x0A1923AB, 0x9AA63E3A},
    'Z_MONUMENTS': {0xB659DEF7, 0x2F508F4D, 0x5857BFDB, 0xC6332A78, 0xB1341AEE, 0x283D4B54,
                    0xAB9F12F4, 0x3296434E, 0x459173D8, 0xDBF5E67B, 0xACF2D6ED, 0x35FB8757},
    'Z_MUSEUMS': {0x7A347625, 0x0D3346B3, 0xE33D279F, 0x943A1709, 0x7D59B23C, 0x0A5E82AA},
    'Z_FDR': {0xAE012DC6, 0x37087C7C, 0x400F4CEA, 0xDE6BD949},
}
# Breakable objects kept anyway: large windows (glass panes and their frames) the drone should not fly through.
UNBROKEN = {'Z_PB_BRIDGE': {0x467FCD7C, 0x0A7D0B98, 0x93745A22, 0x3178FDEA},
            'Z_WP_BRIDGE': {0x70BBA7B8, 0x07BC972E, 0xE9B2F602}}
# Moving trains and trams (level objects driven along the tracks by their TriggerScript); static here, so left out.
TRAINS = {qbkey(n) for n in ('Z_bcity_train_01', 'Z_bcity_train_02', 'Z_Slums_train', 'z_slums_train2',
                              'Z_WP_Bridge_Train_01', 'Z_WP_Bridge_Train_02', 'Z_WP_Bridge_Train_03',
                              'Z_WP_Bridge_Train_04')}
# Career pickups and ambient animals, named `<zone>_<pattern % n>`: the floating cash icons (bill and shadow) and the
# seagull flocks that scatter when skated through. Static here, so they're left out.
AMBIENT_NAMES = ('GetCash_%02d_icon', 'PH_Seagulls_Scatter%02d', 'PH_FDR_Seagulls_Scatter%02d',
                 'PH_FDR_Seagulls_Under%02d', 'PH_Seagull_Under_Single%02d')


def ambient_objects(zone):
    return {qbkey('%s_%s' % (zone, p % n)) for p in AMBIENT_NAMES for n in range(100)}


# Textures only the game's chalk markers use: the arrows and lines on the ground showing goal lines (Chalk_Arrow_*,
# Chalk_Manual_*, Chalk_Height_Start, ...), in every zone. Objects with a mesh drawn with one are left out.
CHALK_TEXTURES = {0x35D23614, 0x248FFED4}


def chalk_objects(scn):
    mats = S.materials(scn)
    return {o.owner for o in S.objects(scn)
            if any(CHALK_TEXTURES & set(mats[S.mesh_material(r)].textures) for r in o.meshes if S.mesh_material(r) in mats)}
KILL_NAME = b'\x16' + struct.pack('<I', qbkey('Kill')) + b'\x16' + struct.pack('<I', qbkey('name')) + b'\x07'


def breakables(files, zone):
    """Names of the zone's objects a script destroys (`Kill name = X`), directly or by passing the object as `name`
    to a script that kills `<name>` (node TriggerScripts calling a shared break script): breakable glass, crates,
    boards. Left out so the drone can fly through, except UNBROKEN; plus REMOVED."""
    scripts = {}
    for key in (qbkey('.qb'), qbkey('.nqb')):
        if key in files:
            scripts.update(qb_scripts(files[key]))
    out, killers = set(REMOVED.get(zone, ())), set()
    name_le, name_be = struct.pack('<I', qbkey('name')), struct.pack('>I', qbkey('name'))
    for name, body in scripts.items():
        for m in re.finditer(re.escape(KILL_NAME), body):
            arg = body[m.end():m.end() + 5]
            if arg[:1] == b'\x16':
                out.add(struct.unpack('<I', arg[1:])[0])
            elif arg[:2] == b'\x2d\x16':  # <name>
                killers.add(name)
        # `Kill` with a packed struct argument (0x4a): ... 008d0000 name object, both big-endian
        for m in re.finditer(re.escape(KILL_NAME[:5]) + rb'\x4a', body):
            out.update(struct.unpack('>I', t)[0]
                       for t in re.findall(re.escape(name_be) + rb'(.{4})', body[m.end():m.end() + 40], re.S))
    for body in scripts.values():
        for m in re.finditer(rb'\x16(.{4})', body, re.S):
            if struct.unpack('<I', m.group(1))[0] in killers:
                args = body[m.end():m.end() + 60]
                out.update(struct.unpack('<I', t)[0]
                           for t in re.findall(rb'\x16' + re.escape(name_le) + rb'\x07\x16(.{4})', args, re.S))
                out.update(struct.unpack('>I', t)[0] for t in re.findall(re.escape(name_be) + rb'(.{4})', args, re.S))
    return out - UNBROKEN.get(zone, set())


def node_instances(nodes, missions, state, removed=()):
    """Placements of master objects: levelgeometry nodes with a `mastername`, and LevelObject nodes (their scene
    object, modelled around its own origin, is the master), created at level start or by a script variable that no
    mission sets, and not in `removed`: (master, position, quaternion, scale, variable or None)."""
    out = []
    for n in nodes:
        if not isinstance(n, dict) or n.get(qbkey('name')) in removed:
            continue
        if n.get(qbkey('class')) == qbkey('levelobject') and qbkey('name') in n:
            n = {**n, qbkey('mastername'): n[qbkey('name')]}
        if qbkey('mastername') not in n:
            continue
        if qbkey('CreatedAtStart') not in n.get(FLAGS, ()) and CFV not in n:
            continue
        if CFV in n and not in_default_world(n[CFV], missions, state):
            continue
        scale = n.get(qbkey('scale'), (1.0, 1.0, 1.0))
        if isinstance(scale, float):
            scale = (scale,) * 3
        out.append((n[qbkey('mastername')], tuple(n.get(qbkey('pos'), (0.0, 0.0, 0.0))),
                    quaternion(n.get(qbkey('angles'), (0.0, 0.0, 0.0))), tuple(scale), n.get(CFV)))
    return out


def level_objects(nodes):
    return {n[qbkey('name')] for n in nodes
            if isinstance(n, dict) and n.get(qbkey('class')) == qbkey('levelobject') and qbkey('name') in n}


def node_array(nqb, zone):
    return QB(nqb).globals.get(qbkey(zone + '_nodearray'), []) if nqb else []


def occluders(nodes):
    """The zone's occluder quads, placed by the level designers to hide what is behind buildings: 4 world-space
    corners each, the two bottom ones, then the two above them."""
    return [[[round(c, 3) for c in p] for p in n[qbkey('quad')]] for n in nodes
            if isinstance(n, dict) and n.get(qbkey('class')) == qbkey('Occluder') and len(n.get(qbkey('quad'), ())) == 4]


def spawn_point(nodes):
    """Position of the zone's first restart node."""
    for node in nodes:
        if isinstance(node, dict) and node.get(qbkey('class')) == qbkey('restart') and qbkey('pos') in node:
            return list(node[qbkey('pos')])
    return DEFAULT_SPAWN


def export_zone(data_dir, zone, out_dir, global_tex, missions, state, parent=None):
    """Write <out_dir>/<zone>/<zone>.glb, <zone>_LOD.glb (when the zone has one) and textures/. Returns the
    world.json entry. `missions`: mission_scripts(); `state`: world_state(). `parent`: the world.json entry of the
    segment this zone belongs to (see PART_OF); the zone then shares its origin and LOD switching."""
    zones = os.path.join(data_dir, 'ZONES')
    zdir = os.path.join(out_dir, zone)
    shutil.rmtree(zdir, ignore_errors=True)
    tex_dir = os.path.join(zdir, 'textures')
    os.makedirs(tex_dir)
    files = pak_files(os.path.join(zones, zone + '.PAK.PS3'))
    if qbkey('.scn') not in files:
        raise SystemExit('%s: no scene in %s' % (zone, os.path.join(zones, zone + '.PAK.PS3')))
    vram = pak_files(os.path.join(zones, zone + '_VRAM.PAK.PS3'))
    nodes = node_array(files.get(qbkey('.nqb')), zone)
    entry = {'spawn': spawn_point(nodes), 'glb': '%s/%s.glb' % (zone, zone), 'occluders': occluders(nodes)}
    removed = breakables(files, zone) | ambient_objects(zone) | chalk_objects(files[qbkey('.scn')]) | TRAINS
    stats, center, lo, hi = SceneExport(files, vram, global_tex, tex_dir).export(
        os.path.join(out_dir, entry['glb']), include_hidden=False, center=parent and parent['center'],
        instances=node_instances(nodes, missions, state, removed), gated=gated_objects(nodes, missions, state),
        removed=removed, local=level_objects(nodes))
    tris = world_collision(files.get(qbkey('.hkc')))
    if tris:
        entry['collision'] = '%s/%s.col' % (zone, zone)
        with open(os.path.join(out_dir, entry['collision']), 'wb') as f:
            array('f', tris).tofile(f)  # little-endian f32, 9 per triangle, world space
    if parent:
        entry.update(lod_parent=PART_OF[zone], center=center, radius=parent['radius'])
        entry['stats'] = stats
        return entry
    # horizontal half-diagonal of the full-detail bounds: the app keeps full detail within this distance (+ margin)
    entry.update(center=center, radius=round(((hi[0] - lo[0]) ** 2 + (hi[2] - lo[2]) ** 2) ** 0.5 / 2, 1))
    lod = pak_files(os.path.join(zones, zone + '_LOD.PAK.PS3'))
    if qbkey('.scn') in lod:
        entry['lod_glb'] = '%s/%s_LOD.glb' % (zone, zone)
        lod_vram = pak_files(os.path.join(zones, zone + '_LOD_VRAM.PAK.PS3'))
        SceneExport(lod, lod_vram, global_tex, tex_dir).export(os.path.join(out_dir, entry['lod_glb']),
                                                              include_hidden=True, center=center)
    entry['stats'] = stats
    return entry


def world_zones(data_dir):
    """The open world: the segments (zones with a distant LOD shell), then the zones that are part of one."""
    zones = os.path.join(data_dir, 'ZONES')
    segments = sorted(n[:-len('_LOD.PAK.PS3')] for n in os.listdir(zones) if n.upper().endswith('_LOD.PAK.PS3'))
    return segments + [z for z, p in PART_OF.items() if p in segments]
