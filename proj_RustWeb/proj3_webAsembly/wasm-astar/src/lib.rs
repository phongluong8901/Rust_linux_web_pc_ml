// Sang Bước 3 (bước cuối của wasm-astar): Tìm đường Realtime khi đang kéo chuột + Bản đồ lớn 100×100 ngẫu nhiên.

// Ta thêm hàm randomize trực tiếp trong Rust (dùng công thức sinh số ngẫu nhiên LCG nên không cần cài thêm crate nào) và nối find_path vào ngay sự kiện kéo chuột để thấy đường đi tự uốn lượn theo thời gian thực trên lưới 10.000 ô.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use wasm_bindgen::prelude::*;

#[derive(Copy, Clone, Eq, PartialEq)]
struct Node {
    f: usize,
    idx: usize,
}

impl Ord for Node {
    fn cmp(&self, other: &Self) -> Ordering {
        other.f.cmp(&self.f)
    }
}

impl PartialOrd for Node {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[wasm_bindgen]
pub struct Grid {
    width: usize,
    height: usize,
    cells: Vec<u8>,
}

#[wasm_bindgen]
impl Grid {
    #[wasm_bindgen(constructor)]
    pub fn new(width: usize, height: usize) -> Grid {
        Grid {
            width,
            height,
            cells: vec![0; width * height],
        }
    }

    pub fn width(&self) -> usize {
        self.width
    }
    pub fn height(&self) -> usize {
        self.height
    }

    pub fn set_wall(&mut self, x: usize, y: usize, is_wall: bool) {
        if x < self.width && y < self.height {
            self.cells[y * self.width + x] = if is_wall { 1 } else { 0 };
        }
    }

    pub fn get_cell(&self, x: usize, y: usize) -> u8 {
        if x < self.width && y < self.height {
            self.cells[y * self.width + x]
        } else {
            1
        }
    }

    pub fn clear(&mut self) {
        self.cells.fill(0);
    }

    pub fn randomize(&mut self, seed: u32, density: u32) {
        // [M] Sinh tường ngẫu nhiên bằng LCG (không cần thêm crate)
        let mut s = if seed == 0 { 123456789 } else { seed }; // [M] Khởi tạo hạt giống tránh giá trị 0
        for cell in self.cells.iter_mut() {
            // [M] Duyệt toàn bộ các ô trong lưới
            s = s.wrapping_mul(1664525).wrapping_add(1013904223); // [M] Công thức LCG sinh số ngẫu nhiên nhanh
            *cell = if (s % 100) < density { 1 } else { 0 }; // [M] Đặt tường theo tỉ lệ phần trăm (vd: 28%)
        }
    }

    pub fn find_path(&self, sx: usize, sy: usize, gx: usize, gy: usize) -> Vec<usize> {
        let total = self.width * self.height;
        let start = sy * self.width + sx;
        let goal = gy * self.width + gx;

        if sx >= self.width || sy >= self.height || gx >= self.width || gy >= self.height {
            return Vec::new();
        }

        let mut g_score = vec![usize::MAX; total];
        let mut came_from = vec![usize::MAX; total];
        let mut open = BinaryHeap::new();

        g_score[start] = 0;
        open.push(Node {
            f: sx.abs_diff(gx) + sy.abs_diff(gy),
            idx: start,
        });

        let dirs: [(isize, isize); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

        while let Some(Node { idx: cur, .. }) = open.pop() {
            if cur == goal {
                let mut path = Vec::new();
                let mut step = goal;
                while step != usize::MAX {
                    path.push(step % self.width);
                    path.push(step / self.width);
                    if step == start {
                        break;
                    }
                    step = came_from[step];
                }
                return path;
            }

            let cx = cur % self.width;
            let cy = cur / self.width;
            let next_g = g_score[cur] + 1;

            for (dx, dy) in dirs {
                let nx = cx as isize + dx;
                let ny = cy as isize + dy;
                if nx < 0 || ny < 0 || nx >= self.width as isize || ny >= self.height as isize {
                    continue;
                }
                let (nx, ny) = (nx as usize, ny as usize);
                let n_idx = ny * self.width + nx;
                if self.cells[n_idx] == 1 && n_idx != goal {
                    continue;
                }
                if next_g < g_score[n_idx] {
                    came_from[n_idx] = cur;
                    g_score[n_idx] = next_g;
                    let h = nx.abs_diff(gx) + ny.abs_diff(gy);
                    open.push(Node {
                        f: next_g + h,
                        idx: n_idx,
                    });
                }
            }
        }

        Vec::new()
    }
}

// 3. Build lại và kiểm tra
// PowerShell

// wasm-pack build --target web
// Quay lại trình duyệt tại [http://127.0.0.1:8089](http://127.0.0.1:8089), nhấn Ctrl + F5:

// Kéo chuột vẽ tường trên lưới 30×20 để thấy đường màu xanh tự né tường ngay lập tức.

// Bấm Map 100x100 (10.000 o) và bấm Tao me cung ngau nhien nhiều lần để xem Rust WASM tìm đường xuyên qua 10.000 ô chỉ trong khoảng 1–2 ms.

// python -m http.server 8089 --bind 127.0.0.1
