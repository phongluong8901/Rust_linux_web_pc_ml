// Sang Bước 3 của fast-astar: Giải phóng GIL (py.allow_threads) + rayon để chạy tìm đường song song đa nhân.

// Trong Python, threading bị khóa bởi GIL (Global Interpreter Lock) nên không thể tận dụng nhiều nhân CPU cho tác vụ tính toán nặng. Ở bước này, ta dùng py.allow_threads(|| ...) để nhả GIL ngay khi vào Rust, rồi dùng rayon chia hàng trăm truy vấn (start, goal) ra chạy song song trên toàn bộ nhân CPU.

use pyo3::prelude::*;
use rayon::prelude::*; // [MỚI] Đa luồng song song dữ liệu
use std::cmp::Ordering;
use std::collections::BinaryHeap;

#[derive(Copy, Clone, Eq, PartialEq)]
struct State {
    f: u32,
    g: u32,
    idx: usize,
}

impl Ord for State {
    fn cmp(&self, other: &Self) -> Ordering {
        other.f.cmp(&self.f).then_with(|| self.g.cmp(&other.g))
    }
}

impl PartialOrd for State {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[inline]
fn manhattan(x1: usize, y1: usize, x2: usize, y2: usize) -> u32 {
    (x1.abs_diff(x2) + y1.abs_diff(y2)) as u32
}

fn astar_core(
    grid: &[u8],
    width: usize,
    height: usize,
    start: (usize, usize),
    goal: (usize, usize),
) -> Option<Vec<(usize, usize)>> {
    let n = width * height;
    if grid.len() != n
        || start.0 >= width
        || start.1 >= height
        || goal.0 >= width
        || goal.1 >= height
    {
        return None;
    }

    let start_idx = start.1 * width + start.0;
    let goal_idx = goal.1 * width + goal.0;
    if grid[start_idx] != 0 || grid[goal_idx] != 0 {
        return None;
    }

    let mut g_score = vec![u32::MAX; n];
    let mut came_from = vec![usize::MAX; n];
    let mut open = BinaryHeap::new();

    g_score[start_idx] = 0;
    open.push(State {
        f: manhattan(start.0, start.1, goal.0, goal.1),
        g: 0,
        idx: start_idx,
    });

    while let Some(State { g, idx, .. }) = open.pop() {
        if idx == goal_idx {
            let mut path = Vec::new();
            let mut cur = goal_idx;
            while cur != usize::MAX {
                path.push((cur % width, cur / width));
                if cur == start_idx {
                    break;
                }
                cur = came_from[cur];
            }
            path.reverse();
            return Some(path);
        }

        if g > g_score[idx] {
            continue;
        }

        let x = idx % width;
        let y = idx / width;
        let next_g = g + 1;

        let neighbors = [
            (x.checked_sub(1), Some(y)),
            (if x + 1 < width { Some(x + 1) } else { None }, Some(y)),
            (Some(x), y.checked_sub(1)),
            (Some(x), if y + 1 < height { Some(y + 1) } else { None }),
        ];

        for (nx_opt, ny_opt) in neighbors {
            if let (Some(nx), Some(ny)) = (nx_opt, ny_opt) {
                let n_idx = ny * width + nx;
                if grid[n_idx] == 0 && next_g < g_score[n_idx] {
                    g_score[n_idx] = next_g;
                    came_from[n_idx] = idx;
                    let f = next_g + manhattan(nx, ny, goal.0, goal.1);
                    open.push(State {
                        f,
                        g: next_g,
                        idx: n_idx,
                    });
                }
            }
        }
    }

    None
}

#[pyfunction]
fn find_path(
    grid: Vec<u8>,
    width: usize,
    height: usize,
    start: (usize, usize),
    goal: (usize, usize),
) -> Option<Vec<(usize, usize)>> {
    astar_core(&grid, width, height, start, goal)
}

/// [MỚI] Tìm hàng loạt đường đi song song bằng Rayon sau khi giải phóng GIL.
/// - `queries`: danh sách `[(start, goal), ...]`
#[pyfunction]
fn find_paths_batch(
    py: Python<'_>,
    grid: Vec<u8>,
    width: usize,
    height: usize,
    queries: Vec<((usize, usize), (usize, usize))>,
) -> Vec<Option<Vec<(usize, usize)>>> {
    // Nhả GIL để toàn bộ luồng Rayon chạy song song thật sự trên các nhân CPU
    py.allow_threads(|| {
        queries
            .par_iter()
            .map(|&(start, goal)| astar_core(&grid, width, height, start, goal))
            .collect()
    })
}

#[pymodule]
fn fast_astar(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(find_path, m)?)?;
    m.add_function(wrap_pyfunction!(find_paths_batch, m)?)?;
    Ok(())
}
