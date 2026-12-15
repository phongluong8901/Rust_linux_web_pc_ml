use aes_gcm::aead::rand_core::RngCore; // Trait sinh byte ngẫu nhiên an toàn mật mã cho salt và nonce
use aes_gcm::aead::{Aead, KeyInit, OsRng}; // Các trait mã hóa/giải mã AEAD, khởi tạo khóa và nguồn ngẫu nhiên của OS
use aes_gcm::{Aes256Gcm, Nonce}; // Thuật toán mã hóa đối xứng AES-256-GCM và số dùng một lần Nonce (96-bit)
use argon2::Argon2; // Thuật toán băm dẫn xuất khóa Argon2id chống tấn công vét cạn bằng GPU
use std::env; // Đọc tham số dòng lệnh (`lock` | `unlock`)
use std::fs; // Đọc và ghi toàn bộ nội dung file nhị phân
use std::path::{Path, PathBuf}; // Xử lý đường dẫn và phần mở rộng `.vault`

const MAGIC_HEADER: &[u8; 4] = b"RVLT"; // 4 byte chữ ký nhận diện định dạng file của Rust Vault
const SALT_LEN: usize = 16; // Độ dài chuỗi muối ngẫu nhiên (16 byte = 128-bit)
const NONCE_LEN: usize = 12; // Độ dài vector khởi tạo chuẩn của AES-GCM (12 byte = 96-bit)
const HEADER_LEN: usize = 4 + SALT_LEN + NONCE_LEN; // Tổng kích thước phần đầu file: 32 byte

// Dẫn xuất khóa mã hóa 32 byte (256-bit) từ mật khẩu văn bản và 16 byte salt bằng Argon2id
fn derive_key(password: &str, salt: &[u8]) -> Result<[u8; 32], String> {
    let mut key = [0_u8; 32]; // Mảng 32 byte chứa khóa AES-256 đầu ra
    Argon2::default() // Khởi tạo cấu hình Argon2id chuẩn mặc định
        .hash_password_into(password.as_bytes(), salt, &mut key) // Băm mật khẩu + salt đổ trực tiếp vào `key`
        .map_err(|e| format!("Loi dan xuat khoa Argon2: {e}"))?; // Chuyển lỗi Argon2 sang chuỗi thông báo
    Ok(key) // Trả về khóa 256-bit sẵn sàng nạp vào AES-256-GCM
}

// Hỏi mật khẩu ẩn trên terminal (bật `confirm = true` khi khóa file để tránh gõ nhầm)
fn ask_password(confirm: bool) -> Result<String, Box<dyn std::error::Error>> {
    let pw = rpassword::prompt_password("Nhap mat khau: ")?; // Đọc mật khẩu lần 1 (ẩn ký tự)
    if pw.is_empty() {
        // Không cho phép đặt mật khẩu rỗng
        return Err("Mat khau khong duoc de trong!".into()); // Trả lỗi ngay nếu người dùng chỉ bấm Enter
    }
    if confirm {
        // Nếu đang ở bước khóa file mới
        let pw2 = rpassword::prompt_password("Xac nhan mat khau: ")?; // Yêu cầu nhập lại lần 2 để đối chiếu
        if pw != pw2 {
            // Nếu 2 lần nhập không khớp nhau
            return Err("Mat khau xac nhan khong khop!".into()); // Hủy thao tác để tránh mất dữ liệu vĩnh viễn
        }
    }
    Ok(pw) // Trả về mật khẩu hợp lệ
}

// Mã hóa 1 file gốc thành `<ten_file>.vault`
fn lock_file(input_path: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let plaintext = fs::read(input_path)?; // Đọc toàn bộ byte của file gốc vào RAM
    let password = ask_password(true)?; // Hỏi và xác nhận mật khẩu khóa file

    let mut salt = [0_u8; SALT_LEN]; // Khởi tạo bộ đệm 16 byte cho salt
    let mut nonce_bytes = [0_u8; NONCE_LEN]; // Khởi tạo bộ đệm 12 byte cho nonce
    OsRng.fill_bytes(&mut salt); // Lấy 16 byte ngẫu nhiên từ phần cứng/OS cho salt
    OsRng.fill_bytes(&mut nonce_bytes); // Lấy 12 byte ngẫu nhiên từ phần cứng/OS cho nonce

    let key = derive_key(&password, &salt)?; // Dẫn xuất khóa 256-bit từ mật khẩu và salt vừa sinh
    let cipher = Aes256Gcm::new_from_slice(&key) // Khởi tạo bộ mã hóa AES-256-GCM từ khóa 32 byte
        .map_err(|e| format!("Loi khoi tao khoa AES: {e}"))?; // Chuyển lỗi độ dài khóa (nếu có)
    let nonce = Nonce::from_slice(&nonce_bytes); // Bọc mảng 12 byte thành kiểu Nonce của aes-gcm

    let ciphertext = cipher // Thực hiện mã hóa dữ liệu gốc kèm 16 byte thẻ xác thực GCM Tag
        .encrypt(nonce, plaintext.as_ref()) // Mã hóa toàn bộ `plaintext`
        .map_err(|e| format!("Loi ma hoa du lieu: {e}"))?; // Báo lỗi nếu quá trình mã hóa thất bại

    let mut output_bytes = Vec::with_capacity(HEADER_LEN + ciphertext.len()); // Cấp phát sẵn dung lượng file đầu ra
    output_bytes.extend_from_slice(MAGIC_HEADER); // Ghi 4 byte chữ ký "RVLT" ở đầu file
    output_bytes.extend_from_slice(&salt); // Ghi tiếp 16 byte salt (cần để giải mã sau này)
    output_bytes.extend_from_slice(&nonce_bytes); // Ghi tiếp 12 byte nonce
    output_bytes.extend_from_slice(&ciphertext); // Ghi toàn bộ dữ liệu đã mã hóa + tag xác thực

    let mut out_path = input_path.as_os_str().to_os_string(); // Sao chép đường dẫn file gốc
    out_path.push(".vault"); // Nối thêm đuôi `.vault` (vd: `secret.txt` -> `secret.txt.vault`)
    let out_path = PathBuf::from(out_path); // Chuyển về kiểu PathBuf

    fs::write(&out_path, &output_bytes)?; // Ghi toàn bộ gói tin đã mã hóa xuống ổ đĩa
    Ok(out_path) // Trả về đường dẫn file `.vault` vừa tạo
}

// Giải mã file `.vault` trở lại thành file gốc ban đầu
fn unlock_file(vault_path: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let raw = fs::read(vault_path)?; // Đọc toàn bộ file `.vault` vào RAM
    if raw.len() < HEADER_LEN || &raw[..4] != MAGIC_HEADER {
        // Kiểm tra kích thước tối thiểu và 4 byte chữ ký "RVLT"
        return Err("File khong dung dinh dang Rust Vault (.vault)!".into()); // Từ chối nếu không phải file do tool tạo
    }

    let salt = &raw[4..4 + SALT_LEN]; // Tách 16 byte salt từ vị trí byte 4..20
    let nonce_bytes = &raw[4 + SALT_LEN..HEADER_LEN]; // Tách 12 byte nonce từ vị trí byte 20..32
    let ciphertext = &raw[HEADER_LEN..]; // Phần còn lại từ byte 32 trở đi là dữ liệu mã hóa + GCM Tag

    let password = ask_password(false)?; // Hỏi mật khẩu mở khóa (chỉ cần nhập 1 lần)
    let key = derive_key(&password, salt)?; // Tái tạo đúng khóa 256-bit từ mật khẩu và salt lưu trong header
    let cipher = Aes256Gcm::new_from_slice(&key) // Khởi tạo bộ giải mã AES-256-GCM
        .map_err(|e| format!("Loi khoi tao khoa AES: {e}"))?; // Xử lý lỗi khởi tạo
    let nonce = Nonce::from_slice(nonce_bytes); // Đọc lại nonce từ header

    let plaintext = cipher // Giải mã và tự động kiểm tra chữ ký toàn vẹn GCM Tag
        .decrypt(nonce, ciphertext) // Nếu sai mật khẩu hoặc file bị sửa 1 bit -> hàm này trả về Err ngay
        .map_err(|_| "Sai mat khau hoac file da bi chinh sua/hong!")?; // Thông báo rõ nguyên nhân

    let out_path = if vault_path.extension().and_then(|e| e.to_str()) == Some("vault") {
        // Kiểm tra đuôi `.vault`
        vault_path.with_extension("") // Cắt bỏ đuôi `.vault` để khôi phục tên gốc (vd: `secret.txt.vault` -> `secret.txt`)
    } else {
        // Phòng trường hợp người dùng đổi tên file mất đuôi `.vault`
        vault_path.with_extension("unlocked") // Thêm đuôi `.unlocked` để tránh ghi đè nhầm
    };

    fs::write(&out_path, &plaintext)?; // Ghi dữ liệu gốc đã giải mã ra ổ đĩa
    Ok(out_path) // Trả về đường dẫn file đã khôi phục
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect(); // Thu thập tham số dòng lệnh

    match args.get(1).map(String::as_str) {
        // Phân nhánh theo lệnh chính `lock` hoặc `unlock`
        Some("lock") => {
            // Nhánh mã hóa file
            let Some(file) = args.get(2) else {
                // Kiểm tra người dùng có truyền đường dẫn file không
                eprintln!("Cach dung: cargo run -- lock <duong_dan_file>"); // In cú pháp đúng nếu thiếu
                return Ok(()); // Thoát sớm
            };
            let out = lock_file(Path::new(file))?; // Thực hiện mã hóa file
            println!("[OK] Da khoa file -> {}", out.display()); // In đường dẫn file `.vault` đầu ra
        }
        Some("unlock") => {
            // Nhánh giải mã file
            let Some(file) = args.get(2) else {
                // Kiểm tra người dùng có truyền file `.vault` không
                eprintln!("Cach dung: cargo run -- unlock <duong_dan_file.vault>"); // In cú pháp đúng nếu thiếu
                return Ok(()); // Thoát sớm
            };
            let out = unlock_file(Path::new(file))?; // Thực hiện giải mã file
            println!("[OK] Da mo khoa file -> {}", out.display()); // In đường dẫn file gốc đã khôi phục
        }
        _ => {
            // Trường hợp chạy không tham số hoặc sai tên lệnh
            eprintln!("Cach dung:"); // In hướng dẫn sử dụng tổng quát
            eprintln!("  cargo run -- lock <file>"); // Lệnh khóa
            eprintln!("  cargo run -- unlock <file.vault>"); // Lệnh mở khóa
        }
    }

    Ok(()) // Kết thúc chương trình thành công
}

// 4. Chạy và kiểm tra
// # 1. Tạo 1 file văn bản bí mật để test
// "Mat khau ngan hang: 123456" | Out-File -Encoding utf8 secret.txt

// # 2. Mã hóa file thành secret.txt.vault (nhập mật khẩu 2 lần)
// cargo run -- lock secret.txt

// # 3. Xóa file gốc rồi giải mã lại từ secret.txt.vault
// Remove-Item secret.txt
// cargo run -- unlock secret.txt.vault
// Get-Content secret.txt
