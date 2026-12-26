"""Builds data/shader_recipes.json: how each THPG material shader composes its diffuse, decoded from the game's
own fragment programs as RPCS3 logs and caches them.

    python tools/shader_recipes.py --log <rpcs3>/shaderlog --cache <rpcs3>/cache/<serial>/<ppu-...>/shaders_cache/raw

Repeat --log/--cache for several logging runs (each log folder with the raw cache of the same run; back both up before
clearing the cache for a new run). --keep leaves the entries already in the output, including hand fixes, and only adds
shaders it lacks. Shaders without a recipe are listed with the reason and their zones.

Needs RPCS3's "Log shader programs" (config.yml, Video section) on while playing, after clearing the game's shader
cache, so every program is both logged (GLSL) and cached (raw RSX ucode).

1. The game's material library (tools/material_library.py) holds each shader's fragment program, with named uniforms
   and the material constant address of each.
2. The raw cached programs are that ucode with the material's constants filled in: with the constants zeroed, the
   library program finds its cached copies, and through them their logged GLSL (paired by texture units and constant
   count). Of several logged programs, depth-pass compiles (no colour output) are dropped, then any whose destination
   registers don't follow the ucode's.
3. tools/fpsym.py evaluates the GLSL symbolically and finds the diffuse recipe (base layer, lerped layers, alpha
   factors); each constant it reads becomes the material address the library names for it.
"""
import argparse
import collections
import configparser
import json
import os
import re
import struct
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, HERE)
import fpsym  # noqa: E402
from material_library import Library  # noqa: E402
from uv_routes import unit_inputs  # noqa: E402
from thpg_files import find_data_dir, materials, pak_files, qbkey, world_zones  # noqa: E402

TEXOPS = {0x17, 0x18, 0x19, 0x2E, 0x30}  # TEX, TXP, TXD, TXL, TXB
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


def masked(d):
    """(ucode up to its last instruction with the inline constants zeroed, ucode offsets of those constants)."""
    i, out, offs = 0, bytearray(), []
    while i + 16 <= len(d):
        out += d[i:i + 16]
        w = [swap(x) for x in struct.unpack('>4I', d[i:i + 16])]
        i += 16
        if any((w[k] & 3) == 2 for k in (1, 2, 3)):
            offs.append(i)
            out += bytes(16)
            i += 16
        if w[0] & 1:
            break
    return bytes(out), offs


def glsl_body(text):
    """The program's code from fs_main, after an `// out <register>` line naming its colour output (RPCS3's
    `#define col0 h0` or `r0`): programs writing r0 also use h0 as a temporary."""
    i = text.find('void fs_main(')
    m = re.search(r'#define col0 (\w+)', text)
    return ('// out %s\n' % m.group(1) if m else '') + '\n'.join((text[i:] if i >= 0 else text).splitlines())


def spec_to_diffuse(entry, names):
    """Lit shaders lerp the specular colour with the same masks as the diffuse, and the decoder may take that chain:
    a base or layer read with a Spec sampler whose mask is a Diffuse texture's alpha. The colour is that Diffuse
    texture (its alpha the coverage), tinted by the material colour whose alpha is the weight; a second mask the chain
    had (the pass's Mask texture) becomes its mask. `names`: the sampler of each slot (Library.samplers), or None."""
    if not names:
        names = None

    def fix(c, a):
        m = a and a.get('mask')
        if not (c and c['slot'] < len(names) and 'Spec' in names[c['slot']] and m and m['ch'] == 'w'
                and m['slot'] < len(names) and 'Diffuse' in names[m['slot']]):
            return
        c.update(slot=m['slot'], uv=m['uv'], scale=m['scale'])
        const = a.get('const')
        c['tint'] = ('m', const[1], 0) if const and const[0] == 'm' and const[2] == 3 else c['tint']
        a.update(tex=True, mask=a.pop('mask2', None))

    if names:
        fix(entry['base'], entry['alpha'])
        for L in entry['layers']:
            fix(L, L['alpha'])
    for a in [entry['alpha']] + [L['alpha'] for L in entry['layers']]:
        a.pop('mask2', None)
    return entry


def unit_slots(entry, slots):
    """Map an entry's texture units to material slots (Library.slots). Units it doesn't list stay as they are."""
    def slot(u):
        return slots.get(u, u)

    def fix(a):
        if a and a.get('mask'):
            a['mask']['slot'] = slot(a['mask']['slot'])

    entry['base']['slot'] = slot(entry['base']['slot'])
    if entry.get('normal'):
        entry['normal']['slot'] = slot(entry['normal']['slot'])
    fix(entry['alpha'])
    for L in entry['layers']:
        L['slot'] = slot(L['slot'])
        fix(L['alpha'])
    return entry


def colour_pass(body):
    """False for programs RPCS3 compiled without colour outputs (depth passes): it strips their colour code."""
    m = re.search(r'_MRT_BUFFERS_COUNT (\d+)', body)
    return not m or int(m.group(1)) > 0


def ucode_dests(d):
    """Destination registers ('h0', 'r1', ...) of a raw program's instructions, in order."""
    i, out = 0, []
    while i + 16 <= len(d):
        w = [swap(x) for x in struct.unpack('>4I', d[i:i + 16])]
        i += 16
        if not (w[0] >> 30) & 1:
            out.append(('h' if (w[0] >> 7) & 1 else 'r') + str((w[0] >> 1) & 63))
        if any((w[k] & 3) == 2 for k in (1, 2, 3)):
            i += 16
        if w[0] & 1:
            break
    return out


def glsl_dests(body):
    """Destination registers of a logged program's assignments, to tell apart programs logged for the same ucode."""
    return re.findall(r'^\s*([hr]\d+)(?:\.\w+)?\s*=', body, re.M)


def load_programs(log_dir, cache_dir, tag=''):
    """{raw program name: (texture units, constants, GLSL body, ucode with constants zeroed)} of the logged programs.
    `tag` prefixes the names, so several logging runs (each a log folder with its own raw cache) can be merged."""
    raw = {}
    for fn in os.listdir(cache_dir):
        if fn.endswith('.fp'):
            d = open(os.path.join(cache_dir, fn), 'rb').read()
            raw[fn] = parse_ucode(d) + (masked(d)[0],)
    by_key = collections.defaultdict(list)
    for fn, (texs, consts, _) in raw.items():
        by_key[(tuple(texs), len(consts))].append(fn)
    programs = {}
    for fn in os.listdir(log_dir):
        if not fn.startswith('FragmentProgram'):
            continue
        body = glsl_body(open(os.path.join(log_dir, fn), encoding='utf-8', errors='replace').read())
        seq = tuple(int(x) for x in re.findall(r'TEX\w*\((\d+)', body))
        nconst = max([int(x) for x in re.findall(r'_fetch_constant\((\d+)\)', body)] or [-1]) + 1
        for r in by_key.get((seq, nconst), []):
            programs.setdefault(tag + r, (raw[r][0], raw[r][1], body, raw[r][2]))
    return programs


def uvset(uv):
    return None if not uv or not uv[0] else 2 * uv[0]['tc'] + (uv[0]['comp'] in 'zw')


def skeleton(rec, consts, mat, addrs=None):
    """Recipe structure plus, per constant reference, the material addresses holding its value. `addrs` (constant
    index: material address) gives them exactly instead."""
    refs = {}

    def ref(key, k, comp):
        if addrs is not None and k in addrs:
            refs[key] = frozenset({(addrs[k], C.index(comp))})
            return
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
          'normal': colour(('normal',), rec.get('normal')),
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
                m = {'slot': f['slot'], 'ch': f['ch'], 'uv': f['uv'],
                     'scale': [refs.get(prefix + (j, 'scale', i), ('k', 1.0)) for i in range(f['scales'])]}
                if out['mask'] is None:
                    out['mask'] = m
                elif 'mask2' not in out:
                    out['mask2'] = m  # a second mask: used when spec_to_diffuse turns the first into the colour
            elif f.get('const'):
                out['const'] = refs.get(prefix + (j, 'const'))
            elif f.get('vc'):
                out['vc'] = True
        return out

    base = colour(('base',), st['base'])
    e = {'base': base, 'alpha': alpha(('alpha',), st['alpha'], base and base['slot']), 'layers': []}
    n = colour(('normal',), st.get('normal'))
    if n:
        e['normal'] = {k: n[k] for k in ('slot', 'uv', 'scale')}
    for i, L in enumerate(st['layers']):
        c = colour(('layer', i), L['colour'])
        if c:
            c['alpha'] = alpha(('layer', i, 'alpha'), L['alpha'], c['slot'])
            e['layers'].append(c)
    return e


def route_uvs(entry, lib, shader, samplers):
    """Sets each fetch's `uv` to the vertex UV input the game's programs feed it from (see uv_routes)."""
    slots = lib.slots(shader) if shader in samplers else {}
    routed = {slots.get(unit, unit): k for unit, k in unit_inputs(lib, shader).items()}
    fetches = [entry['base'], entry.get('normal'), entry['alpha']['mask']]
    for layer in entry['layers']:
        fetches += [layer, layer['alpha']['mask']]
    for f in fetches:
        if f and f['uv'] is not None:
            f['uv'] = routed.get(f['slot'], f['uv'])


def write_table(path, tables):
    """The recipe table as JSON, one shader per line, keyed by shader checksum in hex (see src/convert/recipes.rs)."""
    parts = []
    for name, table in tables.items():
        rows = ',\n'.join('    "%08x": %s' % (k, json.dumps(v, separators=(',', ':'))) for k, v in sorted(table.items()))
        parts.append('  %s: {\n%s\n  }' % (json.dumps(name), rows))
    with open(path, 'w', encoding='utf-8', newline='\n') as f:
        f.write('{\n' + ',\n'.join(parts) + '\n}\n')


def configured_game():
    """The game folder set in the launcher: thpg_fpv/config.ini, [launcher] game."""
    cp = configparser.ConfigParser(interpolation=None)
    cp.read(os.path.join(ROOT, 'thpg_fpv', 'config.ini'), encoding='utf-8')
    return cp.get('launcher', 'game')


def main():
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    ap.add_argument('--log', required=True, action='append',
                    help='RPCS3 shaderlog folder; repeat with --cache for several logging runs')
    ap.add_argument('--cache', required=True, action='append',
                    help="the game's shaders_cache/raw folder of the same run as the matching --log")
    ap.add_argument('--game', help="THPG game folder (default: the launcher's, thpg_fpv/config.ini)")
    ap.add_argument('--out', default=os.path.join(ROOT, 'data', 'shader_recipes.json'))
    ap.add_argument('--keep', action='store_true',
                    help='keep the entries already in --out (including hand fixes); only add shaders it lacks')
    a = ap.parse_args()
    if len(a.log) != len(a.cache):
        ap.error('give one --cache per --log')
    game = a.game or configured_game()
    data_dir = find_data_dir(game)
    programs = {}
    for i, (log, cache) in enumerate(zip(a.log, a.cache)):
        programs.update(load_programs(log, cache, '%d:' % i))
    bodies = collections.defaultdict(set)
    for units, consts, body, mk in programs.values():
        if colour_pass(body):
            bodies[mk].add(body)
    lib = Library(os.path.join(data_dir, 'FXFILES', 'MATERIALLIBRARY.BIN.PS3'))
    mats, zones = collections.defaultdict(list), collections.defaultdict(set)
    for zone in world_zones(data_dir):
        scn = pak_files(os.path.join(data_dir, 'ZONES', zone + '.PAK.PS3'))[qbkey('.scn')]
        for m in materials(scn).values():
            mats[m.shader].append(m)
            zones[m.shader].add(zone)
    kept, previous = {}, {}
    if os.path.exists(a.out):
        previous = {int(k, 16): v for k, v in json.load(open(a.out, encoding='utf-8'))['recipes'].items()}
        kept = previous if a.keep else {}
    table, stats, missing = dict(kept), collections.Counter(), []
    # per shader, the role of each material texture slot, by the sampler the program reads it with
    samplers = {}
    for shader, ml in sorted(mats.items()):
        names_ = [n for n, _ in lib.samplers(shader)] if shader in lib.shaders else []
        if names_ and {len(m.textures) for m in ml} == {len(names_)}:
            samplers[shader] = names_
    for shader, ml in sorted(mats.items()):
        if shader in kept:
            stats['kept'] += 1
            continue
        if shader not in lib.shaders:
            stats['not in library'] += 1
            missing.append((shader, 'not in the material library'))
            continue
        ucode, names = lib.fragment(shader)
        mk, offs = masked(ucode)
        found = bodies.get(mk, set())
        if len(found) > 1:
            found = {b for b in found if glsl_dests(b) == ucode_dests(ucode)}
        # the normal map's own fetch (its UV set and tiling differ from the diffuse's)
        nunit = next((u for n, u in lib.samplers(shader) if n == 'Pass0Normal'), None)
        uvs = lib.uv_inputs(shader)
        recs = {}
        for b in found:
            rec, prog = fpsym.recipe(b, max([2] + [k // 2 + 1 for k in uvs]))
            uv = fpsym.fetch_uv(prog, nunit) if nunit is not None else None
            if uv:
                rec['normal'] = {'unit': nunit, 'uv': uv, 'tint': []}
            recs[json.dumps(rec, sort_keys=True, default=str)] = rec
        if not recs and shader in previous:
            table[shader] = previous[shader]  # logged in an earlier run whose logs are gone: keep its recipe
            stats['kept (not logged now)'] += 1
            continue
        if len(recs) != 1:
            stats['not logged' if not recs else 'ambiguous'] += 1
            missing.append((shader, 'program not logged' if not recs else 'several logged programs fit'))
            continue
        layout = lib.layout(shader)
        addrs = {k: layout[names[o]] for k, o in enumerate(offs) if names.get(o) in layout}
        st, refs = skeleton(next(iter(recs.values())), parse_ucode(ucode)[1], ml[0], addrs)
        if not st['base']:
            stats['no base'] += 1
            missing.append((shader, 'no diffuse base'))
            continue
        # the declarations don't describe some shaders' materials: their units are taken as slots
        slots = lib.slots(shader) if shader in samplers else {}
        table[shader] = spec_to_diffuse(unit_slots(recipe_entry(st, resolve(st, [refs], ml)), slots),
                                        samplers.get(shader))
        stats['layered' if table[shader]['layers'] else 'single'] += 1
    for shader, entry in table.items():
        if shader in lib.shaders:
            route_uvs(entry, lib, shader, samplers)
    uv_inputs = {}
    for shader in sorted(mats):
        uv = lib.uv_inputs(shader) if shader in lib.shaders else []
        if uv and uv != list(range(len(uv))):
            uv_inputs[shader] = uv
    write_table(a.out, {'recipes': table, 'samplers': samplers, 'uv_inputs': uv_inputs})
    print('%d shaders: %s -> %s' % (len(mats), dict(stats), a.out))
    for shader, why in missing:
        print('  no recipe: %08x (%d materials, %s) %s' % (shader, len(mats[shader]), why,
                                                          ' '.join(sorted(zones[shader]))))


if __name__ == '__main__':
    main()
