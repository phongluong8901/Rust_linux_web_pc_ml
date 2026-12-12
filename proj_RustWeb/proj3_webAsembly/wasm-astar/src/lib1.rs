use wasm_bindgen::prelude::*; // Nhập macro #[wasm_bindgen]

#[wasm_bindgen] // Xuất cả struct này thành một class trong JavaScript
pub struct Grid {
    width: usize,   // Số cột của lưới
    height: usize,  // Số hàng của lưới
    cells: Vec<u8>, // Mảng 1 chiều lưu trạng thái từng ô: 0 = trống, 1 = tường
}

#[wasm_bindgen] // Xuất các method của Grid sang JS
impl Grid {
    #[wasm_bindgen(constructor)] // Cho phép JS khởi tạo bằng cú pháp: new Grid(w, h)
    pub fn new(width: usize, height: usize) -> Grid {
        Grid {
            width,
            height,
            cells: vec![0; width * height], // Cấp phát mảng toàn số 0 (ô trống) trong bộ nhớ WASM
        }
    }

    pub fn width(&self) -> usize {
        self.width
    } // Getter trả số cột cho JS
    pub fn height(&self) -> usize {
        self.height
    } // Getter trả số hàng cho JS

    pub fn set_wall(&mut self, x: usize, y: usize, is_wall: bool) {
        // Đặt hoặc xóa tường tại ô (x, y)
        if x < self.width && y < self.height {
            // Kiểm tra tránh vượt biên mảng
            self.cells[y * self.width + x] = if is_wall { 1 } else { 0 }; // 1 = tường, 0 = trống
        }
    }

    pub fn get_cell(&self, x: usize, y: usize) -> u8 {
        // Đọc trạng thái 1 ô để JS vẽ màu
        if x < self.width && y < self.height {
            self.cells[y * self.width + x]
        } else {
            1 // Ngoài biên coi như tường
        }
    }

    pub fn clear(&mut self) {
        // Xóa sạch toàn bộ tường trên lưới
        self.cells.fill(0);
    }
}

// 5. Build và chạy thử
// PowerShell

// wasm-pack build --target web
// python -m http.server 8089 --bind 127.0.0.1
// Mở trình duyệt tại [http://127.0.0.1:8089](http://127.0.0.1:8089), kéo chuột vẽ vài bức tường rồi bấm Xoa het tuong
