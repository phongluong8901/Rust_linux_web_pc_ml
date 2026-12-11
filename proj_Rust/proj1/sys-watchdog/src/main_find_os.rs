use std::process::Command; //Nạp công cụ Command có sẵn trong thư viện chuẩn của Rust để tạo và điều khiển các tiến trình con của hệ điều hành (giống subprocess bên Python).

fn main() {
    // 1. Chọn lệnh phù hợp theo từng hệ điều hành (Windows vs Linux/macOS)
    let mut cmd = if cfg!(target_os = "windows") {
        //if cfg!(target_os = "windows"): Hỏi trình biên dịch xem code này đang được build cho Windows phải không (trả về true hoặc false).
        let mut c = Command::new("cmd"); //Khởi tạo một bộ cấu hình lệnh gọi tới trình thông dịch dòng lệnh cmd.exe của Windows. Biến c phải có mut vì dòng ngay sau sẽ gắn thêm tham số vào nó.
                                         // "/C": Bảo cmd chạy xong chuỗi lệnh thì tự đóng lại.
                                         // "echo ... && whoami": In câu chào rồi chạy lệnh whoami để lấy tên tài khoản Windows đang đăng nhập.
        c.args(["/C", "echo Xin chao tu Windows! && whoami"]);
        c //cLưu ý dòng này không có dấu chấm phẩy ;: Trong Rust, biểu thức cuối cùng trong khối { ... } không có dấu ; chính là giá trị trả về của khối đó. Ở đây nó trả toàn bộ biến c ra ngoài để gán vào cmd.
    } else {
        let mut c = Command::new("sh"); //Cấu trúc y hệt nhánh trên, nhưng dành cho Linux/macOS: gọi sh với cờ "-c" thay vì cmd và "/C".
        c.args(["-c", "echo Xin chao tu Linux! && whoami"]);
        c
    };

    println!("Đang gọi tiến trình hệ điều hành...");

    // 2. Chạy lệnh, đứng chờ hoàn thành và hứng toàn bộ kết quả trả về
    //cmd.output(): Ra lệnh cho hệ điều hành chạy thật tiến trình vừa cấu hình, đứng chờ tới khi nó chạy xong hẳn và gom toàn bộ dữ liệu xuất ra thành một hộp Result<Output, Error>.
    let ket_qua = cmd.output().expect("Không thực thi được lệnh hệ thống");

    // 3. Kiểm tra mã thoát (exit code) và dữ liệu in ra
    println!("Trạng thái thoát: {}", ket_qua.status);
    println!(
        "Kết quả (stdout): {}",
        //String::from_utf8_lossy(...): Chuyển mảng byte đó thành chữ UTF-8 đọc được (tự thay thế ký tự lỗi nếu có).
        String::from_utf8_lossy(&ket_qua.stdout).trim()
    );
}

// cfg!(target_os = "windows"): Đây là macro kiểm tra hệ điều hành ngay lúc biên dịch. Khi bạn compile trên Windows, Rust chỉ giữ lại nhánh cmd /C; khi mang sang Linux (như Ubuntu hay Orange Pi), Rust tự động compile nhánh sh -c — một file source chạy chuẩn trên cả hai OS.
// Command::new("...").args([...]): Rust tách riêng tên chương trình (cmd) và mảng tham số (["/C", "..."]). Cách này chống tuyệt đối lỗ hổng Command Injection vì OS không bao giờ hiểu nhầm tham số thành lệnh mới.

// cmd.output(): Chạy lệnh đồng bộ (đứng chờ lệnh chạy xong hẳn), rồi gói 3 thứ vào struct Output:

// status: Mã thoát (exit code: 0 là thành công, khác 0 là lỗi).

// stdout: Dữ liệu chuẩn mà lệnh in ra màn hình.

// stderr: Dữ liệu báo lỗi (nếu lệnh chạy thất bại).
