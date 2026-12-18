"""Symbolic evaluation of RPCS3-logged RSX fragment programs (GLSL) into expression trees, and extraction of the
diffuse layer recipe: base layer and the chain of lerped layers with their alpha factors."""
import re

COMP = 'xyzw'
TOK = re.compile(r'\s*(?:(\d+\.\d*(?:e[-+]?\d+)?f?|\d+\.?(?:e[-+]?\d+)?f?)|([A-Za-z_]\w*)|(\.[xyzw]{1,4})|(.))')


def tokens(s):
    out = []
    for num, name, sw, ch in TOK.findall(s):
        if num:
            out.append(('num', float(num.rstrip('f'))))
        elif name:
            out.append(('name', name))
        elif sw:
            out.append(('sw', sw[1:]))
        elif ch.strip():
            out.append(('op', ch))
    return out


def node(*a):
    return a


def mul(a, b):
    if a == ('num', 1.0):
        return b
    if b == ('num', 1.0):
        return a
    if a == ('num', 0.0) or b == ('num', 0.0):
        return ('num', 0.0)
    return ('mul', a, b)


def add(a, b):
    if a == ('num', 0.0):
        return b
    if b == ('num', 0.0):
        return a
    return ('add', a, b)


def neg(a):
    if a[0] == 'neg':
        return a[1]
    if a[0] == 'num':
        return ('num', -a[1])
    return ('neg', a)


IDENT = {'clamp16', 'precision_clamp', '_saturate', 'f16vec4', 'vec4', 'vec3', 'vec2', 'float16_t', 'float',
         '_builtin_f16_32_clamp', 'uvec4', 'ivec4'}


class Prog:
    def __init__(self, text):
        self.regs = {}
        self.text = text
        for line in text.split('\n'):
            line = line.strip()
            m = re.match(r'^([hr]\d+|cc\d|ocol\d)(?:\.([xyzw]+))?\s*=\s*(.*);$', line)
            if not m:
                continue
            reg, mask, expr = m.groups()
            try:
                val = self.expr(tokens(expr))
            except Exception as e:  # noqa: BLE001 - unknown syntax: leave the register opaque
                val = [('opaque', line)] * 4
            if not mask:
                self.regs[reg] = list(val)
            else:
                cur = list(self.regs.get(reg, [('num', 0.0)] * 4))
                # RPCS3 writes `lhs.mask = (expr).mask`: the i-th component of the value goes to the i-th mask letter
                for i, c in enumerate(mask):
                    cur[COMP.index(c)] = val[i]
                self.regs[reg] = cur

    # --- recursive descent over a token list ---
    def expr(self, t):
        self.t, self.i = t, 0
        v = self.sum()
        return v

    def peek(self):
        return self.t[self.i] if self.i < len(self.t) else (None, None)

    def take(self):
        tok = self.t[self.i]
        self.i += 1
        return tok

    def sum(self):
        v = self.prod()
        while self.peek() in (('op', '+'), ('op', '-')):
            op = self.take()[1]
            w = self.prod()
            v = [add(a, b if op == '+' else neg(b)) for a, b in zip(v, w)]
        return v

    def prod(self):
        v = self.unary()
        while self.peek() in (('op', '*'), ('op', '/')):
            op = self.take()[1]
            w = self.unary()
            v = [mul(a, b) if op == '*' else ('div', a, b) for a, b in zip(v, w)]
        return v

    def unary(self):
        if self.peek() == ('op', '-'):
            self.take()
            return [neg(a) for a in self.unary()]
        return self.postfix(self.atom())

    def postfix(self, v):
        while self.peek()[0] == 'sw':
            sw = self.take()[1]
            v = [v[COMP.index(c)] for c in sw]
            v = (v * 4)[:4] if len(v) == 1 else v + [v[-1]] * (4 - len(v))
        return v

    def args(self):
        self.take()  # (
        out = []
        if self.peek() == ('op', ')'):
            self.take()
            return out
        while True:
            out.append(self.sum())
            tok = self.take()
            if tok == ('op', ')'):
                return out
            assert tok == ('op', ','), tok

    def atom(self):
        kind, val = self.take()
        if kind == 'num':
            return [('num', val)] * 4
        if kind == 'op' and val == '(':
            v = self.sum()
            assert self.take() == ('op', ')')
            return v
        if kind != 'name':
            raise ValueError(val)
        if self.peek() == ('op', '('):
            a = self.args()
            return self.call(val, a)
        if re.match(r'^[hr]\d+$|^cc\d$', val):
            return list(self.regs.get(val, [('num', 0.0)] * 4))
        if re.match(r'^tc\d$', val):
            return [('tc', int(val[2:]), c) for c in COMP]
        if val == 'diff_color':
            return [('vc', c) for c in COMP]
        if val == 'gl_FragCoord':
            return [('fragcoord', c) for c in COMP]
        return [('var', val, c) for c in COMP]

    def call(self, name, a):
        if name in IDENT and len(a) == 1:
            return a[0]
        if name in IDENT and len(a) > 1:
            comps = []
            for x in a:
                comps.append(x[0])
            return (comps + [comps[-1]] * 4)[:4]
        if name == '_fetch_constant':
            k = int(a[0][0][1])
            return [('c', k, c) for c in COMP]
        if name == 'fma':
            return [add(mul(x, y), z) for x, y, z in zip(*a)]
        if name in ('TEX2D', 'TEX3D', 'TEX2D_PROJ', 'TEX2D_SHADOWPROJ', 'TEX2D_SHADOW', 'TEXCUBE', 'TEX2D_LOD',
                    'TEX2D_BIAS'):
            u = int(a[0][0][1])
            coord = (a[1][0], a[1][1])
            return [('tex', u, name, coord, c) for c in COMP]
        if name == '_select':
            return a[1]  # the new value; the condition only skips work when it wouldn't matter
        if name == 'mix':
            return [add(mul(t, add(y, neg(x))), x) for x, y, t in zip(*a)]
        if name in ('dot',):
            return [('dot',) + tuple(tuple(x) for x in a)] * 4
        return [('fn', name) + tuple(tuple(x) for x in a)] * 4


def walk(t, fn):
    """Pre-order walk of a tree (tuples), calling fn(node)."""
    stack = [t]
    seen = set()
    while stack:
        n = stack.pop()
        if not isinstance(n, tuple) or id(n) in seen:
            continue
        seen.add(id(n))
        fn(n)
        for x in n[1:]:
            if isinstance(x, tuple):
                stack.append(x)


def lerp_parts(t):
    """If t = P + a * (L - P) (any operand order), return (P, L, a)."""
    if t[0] != 'add':
        return None
    for prod, p in ((t[1], t[2]), (t[2], t[1])):
        if prod[0] != 'mul':
            continue
        for a, diff in ((prod[1], prod[2]), (prod[2], prod[1])):
            if diff[0] == 'add':
                for l_, np in ((diff[1], diff[2]), (diff[2], diff[1])):
                    if np == ('neg', p):
                        return p, l_, a
    return None


def factors(t):
    if t[0] == 'mul':
        return factors(t[1]) + factors(t[2])
    return [t]


def uv_of(coord):
    """(uv set, scale const refs) of a texture coordinate component tree: tcN.c * consts."""
    fs = factors(coord)
    tcs = [f for f in fs if f[0] == 'tc']
    consts = [(f[1], f[2]) for f in fs if f[0] == 'c']
    if len(tcs) != 1 or len(fs) != len(tcs) + len(consts):
        return None
    _, n, c = tcs[0]
    return {'tc': n, 'comp': c, 'scale': consts}


def describe_colour(t, lit=False):
    """A layer colour component: tex(u).c * consts -> {unit, uv, tint}. With lit, the colour may also be multiplied
    by vertex colour and lighting terms and have a specular term added, as in shaders lighting each layer before the
    lerp; the textured diffuse term must then be sampled with mesh UVs."""
    if lit and t[0] == 'add':
        ds = [d for d in (describe_colour(x, True) for x in (t[1], t[2])) if d]
        return ds[0] if len(ds) == 1 else None
    fs = factors(t)
    texs = [f for f in fs if f[0] == 'tex']
    if len(texs) != 1:
        return None
    tx = texs[0]
    rest = [f for f in fs if f is not tx]
    if lit:
        uv = (uv_of(tx[3][0]), uv_of(tx[3][1]))
        if not (uv[0] and uv[1] and uv[0]['tc'] < 2) or any(f[0] == 'tex' for f in rest):
            return None
        rest = [f for f in rest if f[0] == 'c']
    elif any(f[0] != 'c' for f in rest):
        return None
    return {'unit': tx[1], 'channel': tx[4], 'uv': (uv_of(tx[3][0]), uv_of(tx[3][1])),
            'tint': [(f[1], f[2]) for f in rest]}


def describe_alpha(t):
    out = []
    for f in factors(t):
        if f[0] == 'tex':
            out.append({'tex': f[1], 'channel': f[4], 'uv': (uv_of(f[3][0]), uv_of(f[3][1]))})
        elif f[0] == 'c':
            out.append({'const': (f[1], f[2])})
        elif f[0] == 'vc':
            out.append({'vc': f[1]})
        elif f[0] == 'tc' and f[1] == 7:
            out.append({'vc': f[2]})
        else:
            out.append({'other': f[0]})
    return out


def fetch_uv(p, unit):
    """(u, v) coordinates (uv_of each) of the first 2D fetch of a texture unit with mesh UVs, anywhere in a program's
    registers (e.g. the normal map, which feeds lighting rather than the diffuse chain); None if it has none."""
    found = []
    for v in p.regs.values():
        for comp in v:
            walk(comp, lambda n: found.append(n) if n[0] == 'tex' and n[1] == unit and n[2] == 'TEX2D' else None)
    for t in found:
        uv = (uv_of(t[3][0]), uv_of(t[3][1]))
        if uv[0] and uv[1]:
            return uv
    return None


def is_cube(t):
    """A colour sampled from an environment map (possibly tinted): a cube map, or a texture read at computed, non-mesh
    coordinates (RPCS3 compiles the same program with the env map as 2D or 3D, depending on what was bound)."""
    texs = [f for f in factors(t) if f[0] == 'tex']
    return len(texs) == 1 and (texs[0][2] in ('TEX3D', 'TEXCUBE') or not uv_of(texs[0][3][0]))


def inner_lerp(t):
    """The first lerp to an environment reflection found under a lit term (through sums and products, not into
    textures): a lit base lerped with its reflection, under a specular term and lighting factors."""
    queue = [t]
    while queue:
        n = queue.pop(0)
        if n[0] not in ('add', 'mul'):
            continue
        lp = lerp_parts(n)
        if lp and n is not t and describe_colour(lp[0]) and is_cube(lp[1]):
            return n
        queue.extend(x for x in n[1:] if isinstance(x, tuple))
    return None


def recipe(text, mesh_tc=2):
    """Diffuse recipe: the longest chain of lerps between tinted textures, else the texture feeding the output colour;
    plus the output alpha factors. `mesh_tc`: how many tcN registers carry mesh UVs (two UV sets each), where lit
    layers' masks may read."""
    p = Prog(text)
    m = re.match(r'// out (\w+)', text)
    out_rgb = p.regs.get(m.group(1)) if m else None
    if out_rgb is None:
        out_rgb = p.regs.get('h0', p.regs.get('r0', [('num', 0.0)] * 4))
    cands = []
    for v in p.regs.values():
        walk(v[0], lambda n: cands.append(n) if n[0] == 'add' else None)

    def chain(t, lit):
        out = []
        while True:
            lp = lerp_parts(t)
            if not lp and lit and out:
                inner = inner_lerp(t)  # the lit layers' base: specular + lighting x (base lerped with reflection)
                lp = inner and lerp_parts(inner)
            if not lp:
                return out, t
            if is_cube(lp[1]):
                out.append(lp)  # environment reflection: a layer without mesh UVs
                t = lp[0]
                continue
            if not describe_colour(lp[1], lit):
                return out, t
            if lit and not all(f['uv'][0] and f['uv'][0]['tc'] < mesh_tc for f in describe_alpha(lp[2]) if 'tex' in f) or \
                    lit and not any('tex' in f for f in describe_alpha(lp[2])):
                return out, t  # lit chains also lerp lighting terms; real layers are masked by mesh-UV textures
            out.append(lp)
            t = lp[0]

    best = None
    for lit in (False, True):
        for c in cands:
            ch, b = chain(c, lit)
            if ch and describe_colour(b, lit) and (best is None or len(ch) > len(best[0])):
                best = (ch, b, lit)
    res = {'layers': []}
    if best:
        ch, base, lit = best
        res['base'] = describe_colour(base, lit)
        for P, L, a in reversed(ch):
            res['layers'].append({'colour': describe_colour(L, lit) or describe_colour(L), 'alpha': describe_alpha(a)})
    else:
        texs = []
        walk(out_rgb[0], lambda n: texs.append(n) if n[0] == 'tex' and n[1] < 12 and n[2] == 'TEX2D' else None)
        for t in texs:
            uv = (uv_of(t[3][0]), uv_of(t[3][1]))
            if uv[0]:
                # its tint: the constants of the largest product it is a factor of (beside lighting and vertex colour)
                prods = []
                walk(out_rgb[0], lambda n: prods.append(factors(n)) if n[0] == 'mul' and t in factors(n) else None)
                tint = [(f[1], f[2]) for f in max(prods, key=len, default=[]) if f[0] == 'c']
                res['base'] = {'unit': t[1], 'channel': t[4], 'uv': uv, 'tint': tint}
                break
    a = out_rgb[3]
    if a[0] == 'add' and res.get('base'):
        # glazing shaders sum the alpha of each layer (and lighting terms) into the output: the base's own term
        # (texture alpha x tint alpha x vertex alpha) is the one carrying the base texture's alpha
        terms, stack = [], [a]
        while stack:
            t = stack.pop()
            stack.extend((t[1], t[2])) if t[0] == 'add' else terms.append(t)
        own = [t for t in terms if any(f[0] == 'tex' and f[1] == res['base']['unit'] and f[4] == 'w'
                                       for f in factors(t))]
        if len(own) == 1:
            a = own[0]
    res['alpha'] = describe_alpha(a)
    return res, p
