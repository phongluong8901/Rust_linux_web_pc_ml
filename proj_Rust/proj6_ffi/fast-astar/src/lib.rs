// ết quả đẹp: 200 truy vấn A* trên map 250x250 giảm từ 219.56 ms xuống 36.06 ms (tăng tốc thêm 6.1x trên 8 luồng CPU sau khi nhả GIL).

// Sang Bước 4 (Bước cuối của fast-astar): 2D LiDAR Raycast đa luồng (thuật toán DDA) — bắn hàng trăm tia quét 360° từ vị trí robot trên lưới 2D để đo khoảng cách tới vật cản, giải phóng GIL và tính song song bằng rayon.

// 1. Cập nhật src/lib.rs
// Thêm hàm lidar_scan và lidar_scan_batch (dùng thuật toán DDA — Digital Differential Analyzer để bước chính xác qua từng ô lưới mà không bị lọt tường):

use pyo3::prelude::*;
use rayon::prelude::*;
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::f64::consts::TAU; // 2 * PI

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

// =========================================================================
// [MỚI] 2D LIDAR RAYCAST (DDA ALGORITHM)
// =========================================================================
#[inline]
fn cast_single_ray(
    grid: &[u8],
    width: usize,
    height: usize,
    ox: f64,
    oy: f64,
    angle: f64,
    max_range: f64,
) -> f64 {
    let dx = angle.cos();
    let dy = angle.sin();

    let mut map_x = ox.floor() as isize;
    let mut map_y = oy.floor() as isize;

    let delta_x = if dx.abs() < 1e-12 {
        f64::INFINITY
    } else {
        (1.0 / dx).abs()
    };
    let delta_y = if dy.abs() < 1e-12 {
        f64::INFINITY
    } else {
        (1.0 / dy).abs()
    };

    let (step_x, mut side_x) = if dx < 0.0 {
        (-1isize, (ox - map_x as f64) * delta_x)
    } else {
        (1isize, (map_x as f64 + 1.0 - ox) * delta_x)
    };

    let (step_y, mut side_y) = if dy < 0.0 {
        (-1isize, (oy - map_y as f64) * delta_y)
    } else {
        (1isize, (map_y as f64 + 1.0 - oy) * delta_y)
    };

    let mut dist = 0.0;
    while dist < max_range {
        if side_x < side_y {
            dist = side_x;
            side_x += delta_x;
            map_x += step_x;
        } else {
            dist = side_y;
            side_y += delta_y;
            map_y += step_y;
        }

        if dist >= max_range {
            return max_range;
        }

        // Ra ngoài biên bản đồ -> coi như chạm tường
        if map_x < 0 || map_y < 0 || map_x >= width as isize || map_y >= height as isize {
            return dist;
        }

        if grid[map_y as usize * width + map_x as usize] != 0 {
            return dist;
        }
    }

    max_range
}

fn lidar_scan_core(
    grid: &[u8],
    width: usize,
    height: usize,
    origin: (f64, f64),
    num_rays: usize,
    max_range: f64,
) -> Vec<f64> {
    let step = TAU / num_rays as f64;
    (0..num_rays)
        .map(|i| {
            cast_single_ray(
                grid,
                width,
                height,
                origin.0,
                origin.1,
                i as f64 * step,
                max_range,
            )
        })
        .collect()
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

#[pyfunction]
fn find_paths_batch(
    py: Python<'_>,
    grid: Vec<u8>,
    width: usize,
    height: usize,
    queries: Vec<((usize, usize), (usize, usize))>,
) -> Vec<Option<Vec<(usize, usize)>>> {
    py.allow_threads(|| {
        queries
            .par_iter()
            .map(|&(start, goal)| astar_core(&grid, width, height, start, goal))
            .collect()
    })
}

/// [MỚI] Quét LiDAR 360° tại nhiều vị trí (hoặc nhiều bước mô phỏng) song song bằng Rayon
#[pyfunction]
fn lidar_scan_batch(
    py: Python<'_>,
    grid: Vec<u8>,
    width: usize,
    height: usize,
    origins: Vec<(f64, f64)>,
    num_rays: usize,
    max_range: f64,
) -> Vec<Vec<f64>> {
    py.allow_threads(|| {
        origins
            .par_iter()
            .map(|&origin| lidar_scan_core(&grid, width, height, origin, num_rays, max_range))
            .collect()
    })
}

#[pymodule]
fn fast_astar(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(find_path, m)?)?;
    m.add_function(wrap_pyfunction!(find_paths_batch, m)?)?;
    m.add_function(wrap_pyfunction!(lidar_scan_batch, m)?)?;
    Ok(())
}

// 3. Build .pyd và chạy thử
// PowerShell

// maturin develop --release
// python bench_lidar.py
