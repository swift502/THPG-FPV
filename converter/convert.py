"""Convert THPG (PS3) level zones into the glTF assets the drone app loads.

    python converter/convert.py --game "D:\\Games\\Tony Hawk's Proving Ground"   (first run; the path is remembered)
    python converter/convert.py                                                  (later runs)

--game may point at the game folder, PS3_GAME, USRDIR or DATA. Converts every world segment (zone with a LOD
shell) unless --zones is given. Output: assets/world.json plus, per zone,
assets/<zone>/<zone>.glb, <zone>_LOD.glb and textures/. Standard library only.
"""
import argparse
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from thpg import export  # noqa: E402
from thpg.export import PART_OF, export_zone, global_textures, mission_scripts, world_state, world_zones  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
GAME_PATH_FILE = os.path.join(ROOT, '.game-path')
START_ZONE = 'Z_LANSDOWNE'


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
    ap.add_argument('--zones', nargs='+', help='zones to convert (default: every world segment, i.e. zone with a LOD)')
    ap.add_argument('--out', default=os.path.join(ROOT, 'assets'))
    ap.add_argument('--pink-unmatched', action='store_true',
                    help='debug: solid pink materials for shaders without a recipe')
    a = ap.parse_args()
    export.PINK_UNMATCHED = a.pink_unmatched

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
    missions = mission_scripts(data_dir)
    state = world_state(data_dir)
    zones = [z.upper() for z in a.zones] if a.zones else world_zones(data_dir)
    # a zone that is part of a segment needs that segment converted first
    zones += [PART_OF[z] for z in zones if z in PART_OF and PART_OF[z] not in zones]
    zones = [z for z in zones if z not in PART_OF] + [z for z in zones if z in PART_OF]
    start_zone = START_ZONE if START_ZONE in zones else zones[0]
    world = {'format': 'thpg-world/2', 'units': 'metres', 'up': '+Y', 'start_zone': start_zone, 'zones': {}}
    for zone in zones:
        t = time.time()
        parent = world['zones'].get(PART_OF.get(zone))
        entry = export_zone(data_dir, zone, a.out, global_tex, missions, state, parent)
        world['zones'][zone] = entry
        print('%s: %s (%.0f s)' % (zone, ', '.join('%s %s' % (v, k.replace('_', ' '))
                                                    for k, v in entry['stats'].items()), time.time() - t))
    with open(os.path.join(a.out, 'world.json'), 'w') as f:
        json.dump(world, f, indent=1)
    print('Done in %.0f s -> %s' % (time.time() - start, a.out))


if __name__ == '__main__':
    main()
