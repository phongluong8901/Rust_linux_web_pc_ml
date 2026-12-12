// Sang Bước 2: Cài thuật toán A* Pathfinding trong Rust để tìm đường ngắn nhất từ điểm Start (xanh) đến Goal (đỏ) và đo tốc độ (ms).

// Hàm find_path sẽ chạy hoàn toàn trên mảng self.cells sẵn có trong RAM của WASM, rồi trả về một mảng phẳng Vec<usize> dạng [x1, y1, x2, y2, ...] (JS tự nhận thành Uint32Array).

use std::cmp::Ordering; // [M] Dùng để đảo thứ tự BinaryHeap từ Max-Heap thành Min-Heap
use std::collections::BinaryHeap; // [M] Hàng đợi ưu tiên chọn ô có chi phí f thấp nhất
use wasm_bindgen::prelude::*;

#[derive(Copy, Clone, Eq, PartialEq)] // [M] Node đưa vào hàng đợi ưu tiên của A*
struct Node {
    f: usize,   // [M] Tổng chi phí ước lượng: f = g + h
    idx: usize, // [M] Chỉ số 1 chiều của ô (y * width + x)
}

impl Ord for Node {
    // [M] Đảo ngược so sánh để BinaryHeap luôn lấy ra Node có f nhỏ nhất
    fn cmp(&self, other: &Self) -> Ordering {
        other.f.cmp(&self.f) // [M] f nhỏ hơn sẽ được ưu tiên hơn
    }
}

impl PartialOrd for Node {
    // [M] Bắt buộc phải cài kèm với Ord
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

    pub fn find_path(&self, sx: usize, sy: usize, gx: usize, gy: usize) -> Vec<usize> {
        // [M] Tìm đường A* trả về [x1, y1, x2, y2, ...]
        let total = self.width * self.height; // [M] Tổng số ô của lưới
        let start = sy * self.width + sx; // [M] Chỉ số 1D của điểm Start
        let goal = gy * self.width + gx; // [M] Chỉ số 1D của điểm Goal

        if sx >= self.width || sy >= self.height || gx >= self.width || gy >= self.height {
            return Vec::new(); // [M] Trả mảng rỗng nếu tọa độ ngoài biên
        }

        let mut g_score = vec![usize::MAX; total]; // [M] Chi phí thực tế ngắn nhất từ Start tới từng ô
        let mut came_from = vec![usize::MAX; total]; // [M] Lưu ô cha để truy ngược lại đường đi
        let mut open = BinaryHeap::new(); // [M] Tập các ô đang chờ xét

        g_score[start] = 0; // [M] Chi phí tại Start bằng 0
        open.push(Node {
            f: sx.abs_diff(gx) + sy.abs_diff(gy),
            idx: start,
        }); // [M] Đưa Start vào hàng đợi với heuristic Manhattan

        let dirs: [(isize, isize); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)]; // [M] 4 hướng đi: Phải, Trái, Xuống, Lên

        while let Some(Node { idx: cur, .. }) = open.pop() {
            // [M] Lấy ô có f nhỏ nhất ra xét
            if cur == goal {
                // [M] Đã chạm đích -> truy ngược đường đi
                let mut path = Vec::new();
                let mut step = goal;
                while step != usize::MAX {
                    path.push(step % self.width); // [M] Đẩy tọa độ x
                    path.push(step / self.width); // [M] Đẩy tọa độ y
                    if step == start {
                        break;
                    }
                    step = came_from[step]; // [M] Lùi về ô cha
                }
                return path; // [M] Trả mảng tọa độ về cho JS vẽ
            }

            let cx = cur % self.width; // [M] Tọa độ x hiện tại
            let cy = cur / self.width; // [M] Tọa độ y hiện tại
            let next_g = g_score[cur] + 1; // [M] Chi phí đi sang ô kề cạnh (+1 bước)

            for (dx, dy) in dirs {
                // [M] Duyệt 4 ô hàng xóm
                let nx = cx as isize + dx;
                let ny = cy as isize + dy;
                if nx < 0 || ny < 0 || nx >= self.width as isize || ny >= self.height as isize {
                    continue; // [M] Bỏ qua nếu vượt biên
                }
                let (nx, ny) = (nx as usize, ny as usize);
                let n_idx = ny * self.width + nx;
                if self.cells[n_idx] == 1 && n_idx != goal {
                    // [M] Bỏ qua nếu là tường
                    continue;
                }
                if next_g < g_score[n_idx] {
                    // [M] Tìm được đường tới ô n_idx ngắn hơn trước đó
                    came_from[n_idx] = cur; // [M] Cập nhật ô cha
                    g_score[n_idx] = next_g; // [M] Cập nhật chi phí g
                    let h = nx.abs_diff(gx) + ny.abs_diff(gy); // [M] Khoảng cách Manhattan tới đích
                    open.push(Node {
                        f: next_g + h,
                        idx: n_idx,
                    }); // [M] Đưa vào hàng đợi ưu tiên
                }
            }
        }

        Vec::new() // [M] Không tìm thấy đường (bị tường chặn kín)
    }
}
