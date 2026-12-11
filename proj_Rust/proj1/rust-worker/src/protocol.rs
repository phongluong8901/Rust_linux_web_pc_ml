// Sang Bước 2: Chuẩn hóa gói tin JSON bằng serde (Register, Heartbeat, ExecTask, TaskOutput).

// Ở Bước 1, hai bên mới chỉ gửi chữ tự do nên rất khó phân biệt đâu là tin báo danh, đâu là nhịp tim, đâu là lệnh thực thi. Bước này ta định nghĩa một bộ giao thức JSON dùng chung để cả Master và Worker giao tiếp có cấu trúc chặt chẽ (bạn đã cài sẵn serde và serde_json trong Cargo.toml ở Bước 1 nên không cần cài thêm gì).

use serde::{Deserialize, Serialize}; //Nạp 2 bộ kỹ năng của thư viện serde: Serialize giúp biến dữ liệu Rust thành chuỗi JSON, còn Deserialize giúp dịch ngược chuỗi JSON thành dữ liệu Rust

#[derive(Serialize, Deserialize, Debug)]
//Nhờ trình biên dịch tự động viết sẵn code chuyển đổi JSON (Serialize, Deserialize) và code in ra màn hình để kiểm tra (Debug) cho kiểu dữ liệu bên dưới — bạn không phải tự ngồi viết tay từng dòng phân tích chuỗi.
//Quy định hình dáng chuỗi JSON khi xuất ra:
// tag = "type": Tự động chèn thêm trường "type" vào JSON để đánh dấu xem gói tin thuộc loại nào.
// rename_all = "snake_case": Tự động đổi tên viết hoa kiểu Rust (ExecTask) thành chữ thường có dấu gạch dưới chuẩn JSON ("exec_task").
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Packet {
    //Khai báo một kiểu liệt kê tên là Packet có từ khóa pub (public) để các file khác (main.rs và master.rs) đều nhìn thấy và dùng chung được. Khác với enum ở ngôn ngữ khác chỉ chứa hằng số, mỗi nhánh của enum trong Rust có thể gói kèm một nhóm dữ liệu riêng:
    Register {
        //Gói tin báo danh, mang theo tên máy Worker và tên hệ điều hành.
        worker_id: String,
        os: String,
    },
    Heartbeat {
        //Gói tin nhịp tim định kỳ, kèm dung lượng RAM đang dùng (số nguyên không âm 64-bit u64).
        worker_id: String,
        ram_used_mb: u64,
    },
    ExecTask {
        //Gói tin giao lệnh từ Master xuống, gồm mã công việc, tên lệnh và danh sách mảng động (Vec<String>) các tham số.
        task_id: String,
        cmd: String,
        args: Vec<String>,
    },
    TaskOutput {
        //Gói tin Worker gửi từng dòng log kết quả ngược về Master, kèm cờ is_done (true/false) báo lệnh đã chạy xong hay chưa.
        task_id: String,
        line: String,
        is_done: bool,
    },
}
