"""Convert THPG (PS3) level zones into the glTF assets the drone app loads.

    python converter/convert.py --game "D:\\Games\\Tony Hawk's Proving Ground"   (first run; the path is remembered)
    python converter/convert.py                                                  (later runs)

--game may point at the game folder, PS3_GAME, USRDIR or DATA. Output: assets/world.json plus, per zone,
assets/<zone>/<zone>.glb, <zone>_LOD.glb and textures/. Standard library only.
"""
import argparse
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from thpg.export import export_zone, global_textures  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
GAME_PATH_FILE = os.path.join(ROOT, '.game-path')
DEFAULT_ZONES = ['Z_LANSDOWNE']


def find_data_dir(game):
    """The game's DATA folder (the one holding ZONES and PAK) under any of the usual starting points."""
    for sub in ('', 'DATA', os.path.join('USRDIR', 'DATA'), os.path.join('PS3_GAME', 'USRDIR', 'DATA')):
        d = os.path.join(game, sub)
        if os.path.isdir(os.path.join(d, 'ZONES')) and os.path.isdir(os.path.join(d, 'PAK')):
            return os.path.normpath(d)
    return None


def main():
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    ap.add_argument('--game', help='THPG game folder (remembered in .game-path)')
    ap.add_argument('--zones', nargs='+', default=DEFAULT_ZONES, help='zones to convert (default: %(default)s)')
    ap.add_argument('--out', default=os.path.join(ROOT, 'assets'))
    a = ap.parse_args()

    game = a.game
    if not game and os.path.exists(GAME_PATH_FILE):
        game = open(GAME_PATH_FILE, encoding='utf-8').read().strip()
    if not game:
        ap.error('point --game at your THPG game folder (needed once)')
    data_dir = find_data_dir(game)
    if not data_dir:
        ap.error('no THPG DATA folder (with ZONES and PAK) found under %s' % game)
    with open(GAME_PATH_FILE, 'w', encoding='utf-8') as f:
        f.write(game)

    print('Game data: %s' % data_dir)
    os.makedirs(a.out, exist_ok=True)
    start = time.time()
    global_tex = global_textures(data_dir)
    world = {'format': 'thpg-world/1', 'units': 'metres', 'up': '+Y', 'zones': {}}
    for zone in (z.upper() for z in a.zones):
        t = time.time()
        entry = export_zone(data_dir, zone, a.out, global_tex)
        world['zones'][zone] = entry
        print('%s: %s (%.0f s)' % (zone, ', '.join('%s %s' % (v, k.replace('_', ' '))
                                                    for k, v in entry['stats'].items()), time.time() - t))
    with open(os.path.join(a.out, 'world.json'), 'w') as f:
        json.dump(world, f, indent=1)
    print('Done in %.0f s -> %s' % (time.time() - start, a.out))


if __name__ == '__main__':
    main()
