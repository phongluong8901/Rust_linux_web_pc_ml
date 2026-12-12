use wasm_bindgen::prelude::*; // Nhập macro #[wasm_bindgen] để xuất hàm Rust ra cho JavaScript

#[wasm_bindgen] // Đánh dấu hàm này sẽ được sinh wrapper JS và gọi được từ trình duyệt
pub fn greet(name: &str) -> String {
    // Nhận chuỗi từ JS và trả về chuỗi mới
    format!("Xin chao {}, day la Rust chay bang WebAssembly!", name) // Trả chuỗi kết quả về JS
}

#[wasm_bindgen] // Xuất thêm hàm tính toán nặng để thử tốc độ chạy native trên trình duyệt
pub fn heavy_sum(n: u64) -> u64 {
    // Tính tổng từ 1 đến n (dùng u64 -> BigInt trong JS)
    let mut total: u64 = 0; // Biến tích lũy kết quả
    for i in 1..=n {
        // Vòng lặp chạy trực tiếp bằng mã máy WASM
        total = total.wrapping_add(i); // Cộng dồn an toàn không bị panic nếu tràn số
    }
    total // Trả kết quả về JavaScript
}
