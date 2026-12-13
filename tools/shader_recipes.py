"""Builds converter/thpg/shader_recipes.py: how each THPG material shader composes its diffuse, decoded from the game's
own fragment programs as RPCS3 logs and caches them.

    python tools/shader_recipes.py --log <rpcs3>/shaderlog --cache <rpcs3>/cache/<serial>/<ppu-...>/shaders_cache/raw

Needs RPCS3's "Log shader programs" (config.yml, Video section) on while playing, after clearing the game's shader
cache, so every program is both logged (GLSL) and cached (raw RSX ucode).

1. Raw ucode: texture units in instruction order, and the inline constants (each instruction that reads a constant is
   followed by it, as four halfword-swapped floats). The engine writes the material's constants into the program, so a
   cached program carries the values of the material it was first drawn with.
2. Each logged GLSL program pairs with the raw program that has the same texture unit sequence and constant count.
3. Each game shader (the material record's +0xA0) pairs with programs whose constants match its materials' constants.
4. tools/fpsym.py evaluates the GLSL symbolically and finds the diffuse recipe (base layer, lerped layers, alpha factors);
   constant references become material constant addresses, intersected over all programs of the shader. Where that
   stays ambiguous (values like 1.0 that most materials share) the usual layout decides: base tint at BASE_TINT, layer
   i's tint at LAYER_TINT + i * LAYER_STRIDE, each followed by its scales (x colour, y mask); alphas are the tints' w.
"""
import argparse
import collections
import json
import os
import re
import struct
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(ROOT, 'converter'))
import fpsym  # noqa: E402
from convert import find_data_dir  # noqa: E402
from thpg.pak import pak_files, qbkey  # noqa: E402
from thpg import scene as S  # noqa: E402
from thpg.export import world_zones  # noqa: E402

TEXOPS = {0x17, 0x18, 0x19, 0x2E, 0x30}  # TEX, TXP, TXD, TXL, TXB
ENGINE_UNITS = {12, 13, 14, 15}  # noise and shadow maps
BASE_TINT, LAYER_TINT, LAYER_STRIDE = 0x110, 0x140, 0x20
C = 'xyzw'


def swap(x):
    return ((x << 16) | (x >> 16)) & 0xFFFFFFFF


def parse_ucode(d):
    """(texture units in order, inline constants) of a raw RSX fragment program."""
    i, texs, consts = 0, [], []
    while i + 16 <= len(d):
        w = [swap(x) for x in struct.unpack('>4I', d[i:i + 16])]
        i += 16
        if (w[0] >> 24) & 0x3F in TEXOPS:
            texs.append((w[0] >> 17) & 0xF)
        if any((w[k] & 3) == 2 for k in (1, 2, 3)):
            consts.append(tuple(struct.unpack('>f', struct.pack('>I', swap(x)))[0]
                                for x in struct.unpack('>4I', d[i:i + 16])))
            i += 16
        if w[0] & 1:
            break
    return texs, consts


def glsl_body(text):
    i = text.find('void fs_main(')
    return text[i:] if i >= 0 else text


def load_programs(log_dir, cache_dir):
    """{raw program name: (texture units, constants, GLSL body)} of the logged programs."""
    raw = {fn: parse_ucode(open(os.path.join(cache_dir, fn), 'rb').read())
           for fn in os.listdir(cache_dir) if fn.endswith('.fp')}
    by_key = collections.defaultdict(list)
    for fn, (texs, consts) in raw.items():
        by_key[(tuple(texs), len(consts))].append(fn)
    programs = {}
    for fn in os.listdir(log_dir):
        if not fn.startswith('FragmentProgram'):
            continue
        body = glsl_body(open(os.path.join(log_dir, fn), encoding='utf-8', errors='replace').read())
        seq = tuple(int(x) for x in re.findall(r'TEX\w*\((\d+)', body))
        nconst = max([int(x) for x in re.findall(r'_fetch_constant\((\d+)\)', body)] or [-1]) + 1
        for r in by_key.get((seq, nconst), []):
            programs.setdefault(r, (raw[r][0], raw[r][1], body))
    return programs


def material_values(m):
    return {round(x, 3) for a, v in m.consts.items() if a != 0x100 for x in v if x not in (0.0, 1.0)}


def uvset(uv):
    return None if not uv or not uv[0] else 2 * uv[0]['tc'] + (uv[0]['comp'] in 'zw')


def skeleton(rec, consts, mat):
    """Recipe structure plus, per constant reference, the material addresses holding its value."""
    refs = {}

    def ref(key, k, comp):
        v = consts[k][C.index(comp)] if k < len(consts) else None
        if v is None:
            return
        hits = frozenset((a, c) for a, vec in mat.consts.items() if a != 0x100 for c in range(4)
                         if abs(vec[c] - v) < 1e-3)
        refs[key] = hits or ('lit', round(v, 4))

    def colour(key, c):
        if not c:
            return None
        for i, (k, cc) in enumerate(c['uv'][0]['scale'] if c['uv'][0] else []):
            ref(key + ('scale', i), k, cc)
        for i, (k, cc) in enumerate(c['tint']):
            ref(key + ('tint', i), k, cc)
        return {'slot': c['unit'], 'uv': uvset(c['uv']), 'scales': len(c['uv'][0]['scale']) if c['uv'][0] else 0,
                'tints': len(c['tint'])}

    def alpha(key, fs):
        out = []
        for j, f in enumerate(fs):
            if 'tex' in f:
                for i, (k, cc) in enumerate(f['uv'][0]['scale'] if f['uv'][0] else []):
                    ref(key + (j, 'scale', i), k, cc)
                out.append({'slot': f['tex'], 'ch': f['channel'], 'uv': uvset(f['uv']),
                            'scales': len(f['uv'][0]['scale']) if f['uv'][0] else 0})
            elif 'const' in f:
                ref(key + (j, 'const'), *f['const'])
                out.append({'const': True})
            elif 'vc' in f or f.get('other') == 'tc':
                out.append({'vc': True})
            else:
                out.append({'other': f.get('other')})
        return out

    st = {'base': colour(('base',), rec.get('base')), 'alpha': alpha(('alpha',), rec['alpha']),
          'layers': [{'colour': colour(('layer', i), L['colour']), 'alpha': alpha(('layer', i, 'alpha'), L['alpha'])}
                     for i, L in enumerate(rec['layers'])]}
    return st, refs


def resolve(st, groups, mats):
    """Constant references of a structure, intersected over its programs: ('m', addr, comp) or ('k', value).
    `mats`: the shader's materials."""
    keys = set().union(*(g.keys() for g in groups))
    cand = {}
    for key in keys:
        sets = [g[key] for g in groups if key in g]
        hs = [s for s in sets if isinstance(s, frozenset)]
        lits = [s for s in sets if isinstance(s, tuple)]
        if hs:
            inter = frozenset.intersection(*hs)
            cand[key] = sorted(inter) if inter else sorted(hs[0])
        elif lits:
            cand[key] = ('k', lits[0][1])

    def tint_addr(prefix):
        c = cand.get(prefix + ('tint', 0))
        if isinstance(c, list) and len(c) == 1 and c[0][1] == 0:
            return c[0][0]
        # the alpha constant is the tint's w; its value is usually distinctive where the tint's (often 1.0) is not
        ws = {tuple(x) for k, v in cand.items() if k[:len(prefix) + 1] == prefix + ('alpha',) and k[-1] == 'const'
              and isinstance(v, list) and len(v) == 1 for x in v}
        if len(ws) == 1 and next(iter(ws))[1] == 3 and (c is None or (next(iter(ws))[0], 0) in map(tuple, c)):
            return next(iter(ws))[0]
        default = BASE_TINT if prefix == ('base',) else LAYER_TINT + LAYER_STRIDE * prefix[1]
        if c is None or (isinstance(c, list) and (default, 0) in [tuple(x) for x in c]):
            return default
        return None

    def pick(key, expected):
        c = cand.get(key)
        if isinstance(c, tuple) and expected and (key[-2] == 'tint' or key[-1] == 'const'):
            # a value the paired material doesn't hold: the program was first drawn with another material. If the
            # shader's materials disagree with it at the usual address, it's theirs to set, not the program's.
            addr = (expected[0], key[-1] if key[-2] == 'tint' else expected[1])
            held = {round(m.consts[addr[0]][addr[1]], 4) for m in mats if addr[0] in m.consts}
            if held and held != {c[1]}:
                return ('m',) + addr
        if c is None or isinstance(c, tuple):
            return c
        if len(c) == 1:
            return ('m',) + tuple(c[0])
        if expected and tuple(expected) in [tuple(x) for x in c]:
            return ('m',) + tuple(expected)
        return None

    final = {}
    base_t = tint_addr(('base',))
    for key in keys:
        exp = None
        if key[0] == 'base' and base_t is not None:
            exp = (base_t + 16, 0) if key[1] == 'scale' else (base_t, 0)
        elif key[0] == 'alpha' and base_t is not None:
            exp = (base_t, 3) if key[-1] == 'const' else (base_t + 16, 0)
        elif key[0] == 'layer':
            t = tint_addr(('layer', key[1]))
            if t is not None:
                if key[2] == 'tint':
                    exp = (t, 0)
                elif key[2] == 'scale':
                    exp = (t + 16, 0)
                elif key[-1] == 'const':
                    exp = (t, 3)
                elif key[-2] == 'scale':
                    slot = st['layers'][key[1]]['alpha'][key[3]].get('slot')
                    exp = (t + 16, 0 if slot == st['layers'][key[1]]['colour']['slot'] else 1)
        r = pick(key, exp)
        if r is None:
            r = ('k', 1.0)  # still ambiguous: nearly always the shared 1.0
        final[key] = r
    return final


def recipe_entry(st, refs):
    """Compact table entry: slots, UV set indices and constant references per role."""
    def scale(prefix, n):
        return [refs.get(prefix + ('scale', i), ('k', 1.0)) for i in range(n)]

    def colour(prefix, c):
        if not c:
            return None
        return {'slot': c['slot'], 'uv': c['uv'], 'scale': scale(prefix, c['scales']),
                'tint': refs.get(prefix + ('tint', 0))}

    def alpha(prefix, fs, own_slot):
        out = {'tex': False, 'vc': False, 'const': None, 'mask': None}
        for j, f in enumerate(fs):
            if 'slot' in f and f['slot'] == own_slot and f['ch'] == 'w':
                out['tex'] = True
            elif 'slot' in f:
                if out['mask'] is None:
                    out['mask'] = {'slot': f['slot'], 'ch': f['ch'], 'uv': f['uv'],
                                   'scale': [refs.get(prefix + (j, 'scale', i), ('k', 1.0)) for i in range(f['scales'])]}
            elif f.get('const'):
                out['const'] = refs.get(prefix + (j, 'const'))
            elif f.get('vc'):
                out['vc'] = True
        return out

    base = colour(('base',), st['base'])
    e = {'base': base, 'alpha': alpha(('alpha',), st['alpha'], base and base['slot']), 'layers': []}
    for i, L in enumerate(st['layers']):
        c = colour(('layer', i), L['colour'])
        if c:
            c['alpha'] = alpha(('layer', i, 'alpha'), L['alpha'], c['slot'])
            e['layers'].append(c)
    return e


def main():
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    ap.add_argument('--log', required=True, help='RPCS3 shaderlog folder')
    ap.add_argument('--cache', required=True, help="the game's shaders_cache/raw folder")
    ap.add_argument('--game', help='THPG game folder (default: .game-path)')
    ap.add_argument('--out', default=os.path.join(ROOT, 'converter', 'thpg', 'shader_recipes.py'))
    a = ap.parse_args()
    game = a.game or open(os.path.join(ROOT, '.game-path'), encoding='utf-8').read().strip()
    data_dir = find_data_dir(game)
    programs = load_programs(a.log, a.cache)
    fpvals = {r: {round(x, 3) for c in p[1] for x in c} for r, p in programs.items()}
    mats = collections.defaultdict(list)
    for zone in world_zones(data_dir):
        scn = pak_files(os.path.join(data_dir, 'ZONES', zone + '.PAK.PS3'))[qbkey('.scn')]
        for m in S.materials(scn).values():
            mats[m.shader].append(m)
    table, stats = {}, collections.Counter()
    for shader, ml in sorted(mats.items()):
        nslots = len(ml[0].textures)
        cands = []
        for r, (units, consts, body) in programs.items():
            u = set(units) - ENGINE_UNITS
            if not u or max(u) >= nslots:
                continue
            best = max(((len(material_values(m) & fpvals[r]), len(material_values(m) & fpvals[r]) /
                         max(1, len(material_values(m))), m) for m in ml if material_values(m)),
                       key=lambda x: (x[1], x[0]), default=None)
            if best and best[1] >= 0.8:
                cands.append((best[0], len(u), r, best[2]))
        if not cands:
            stats['no program'] += 1
            continue
        # most matching constants first, then the program using most of the shader's texture slots
        cands.sort(key=lambda c: (-c[0], -c[1]))
        parsed = []
        for n, _, r, m in cands:
            rec, _ = fpsym.recipe(programs[r][2])
            st, refs = skeleton(rec, programs[r][1], m)
            parsed.append((n, json.dumps(st, sort_keys=True), st, refs, r))
        # The engine builds per-material programs without the layers a material leaves unused, so the program with the
        # most layers shows the shader's full recipe. Only programs using all of the best match's texture units
        # qualify, matching at least half as many constants: shaders with few constants also match unrelated programs.
        best_units = set(programs[cands[0][2]][0]) - ENGINE_UNITS
        full = [p for p in parsed if best_units <= set(programs[p[4]][0]) and p[0] >= max(2, parsed[0][0] / 2)] or parsed[:1]
        top = max(full, key=lambda p: (len(p[2]['layers']), p[0]))[1]
        group = [p for p in full if p[1] == top]
        st = group[0][2]
        if not st['base']:
            stats['no base'] += 1
            continue
        table[shader] = recipe_entry(st, resolve(st, [p[3] for p in group], ml))
        stats['layered' if table[shader]['layers'] else 'single'] += 1
    with open(a.out, 'w', encoding='utf-8', newline='\n') as f:
        f.write('"""Generated by tools/shader_recipes.py from the game\'s fragment programs; see that file and README '
                '"Conversion".\n\nPer material shader: the diffuse base and lerped layers (texture slot, UV set, '
                'scale and tint\nreferences, alpha factors). References are (\'m\', constant address, component) or '
                '(\'k\', value)."""\n\n')
        f.write('RECIPES = {\n')
        for shader, e in sorted(table.items()):
            f.write('    0x%08X: %r,\n' % (shader, e))
        f.write('}\n')
    print('%d shaders: %s -> %s' % (len(mats), dict(stats), a.out))


if __name__ == '__main__':
    main()
