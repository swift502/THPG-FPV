//! Which placed lamps can reach where: a grid over the map, so the shader only looks at the ones near a surface.

use super::inputs::GpuLight;

/// `LIGHT_RANGE` in `lightmap.wgsl`: a lamp lights nothing further away than this, metres.
const RANGE: f32 = 40.0;
/// The side of a grid cell, metres. `CELL` in `lightmap.wgsl`.
const CELL: f32 = 8.0;

/// `grid` in `lightmap.wgsl`: the origin (x, z), the size in cells (x, z), where each cell's lamps start (one more
/// than there are cells, the last is the end), then the lamps' numbers.
pub(super) fn grid(lights: &[GpuLight]) -> Vec<u32> {
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for &[x, _, z, ..] in lights {
        for (axis, v) in [x, z].into_iter().enumerate() {
            lo[axis] = lo[axis].min(v - RANGE);
            hi[axis] = hi[axis].max(v + RANGE);
        }
    }
    if lights.is_empty() {
        (lo, hi) = ([0.0; 2], [0.0; 2]);
    }
    let size = [0, 1].map(|i| ((hi[i] - lo[i]) / CELL).ceil() as u32);
    let mut cells = vec![Vec::new(); (size[0] * size[1]) as usize];
    for (i, &[x, _, z, ..]) in lights.iter().enumerate() {
        let first = [x, z].map(|v| v - RANGE);
        let first = [0, 1].map(|a| ((first[a] - lo[a]) / CELL) as u32);
        let last = [x, z].map(|v| v + RANGE);
        let last = [0, 1].map(|a| (((last[a] - lo[a]) / CELL) as u32).min(size[a] - 1));
        for cz in first[1]..=last[1] {
            for cx in first[0]..=last[0] {
                // the lamp's distance to the cell, seen from above
                let gap = |v: f32, axis: usize, cell: u32| {
                    let start = lo[axis] + cell as f32 * CELL;
                    v - v.clamp(start, start + CELL)
                };
                if gap(x, 0, cx).hypot(gap(z, 1, cz)) < RANGE {
                    cells[(cz * size[0] + cx) as usize].push(i as u32);
                }
            }
        }
    }
    let mut grid = vec![lo[0].to_bits(), lo[1].to_bits(), size[0], size[1]];
    let mut start = (grid.len() + cells.len() + 1) as u32;
    for cell in &cells {
        grid.push(start);
        start += cell.len() as u32;
    }
    grid.push(start);
    grid.extend(cells.into_iter().flatten());
    grid
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_lists_the_lamps_that_reach_it() {
        let lamp = |x: f32| [x, 3., 0., 0., 1., 1., 1., 0.];
        let grid = grid(&[lamp(0.), lamp(500.)]);
        let listed = |x: f32| {
            let [ox, oz] = [grid[0], grid[1]].map(f32::from_bits);
            let at = [((x - ox) / CELL) as u32, ((0. - oz) / CELL) as u32];
            let cell = (4 + at[1] * grid[2] + at[0]) as usize;
            grid[grid[cell] as usize..grid[cell + 1] as usize].to_vec()
        };
        assert_eq!(listed(20.), [0]);
        assert_eq!(listed(480.), [1]);
        assert!(listed(250.).is_empty());
    }
}
