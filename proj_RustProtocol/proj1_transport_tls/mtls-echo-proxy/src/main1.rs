use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose,
}; // Import các kiểu cấu hình chứng chỉ X.509 và cặp khóa từ crate rcgen
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error> cho hàm main
use std::fs; // Thao tác tạo thư mục và ghi file chứng chỉ PEM xuống đĩa
use std::path::Path; // Kiểu đường dẫn thư mục/file

// Hàm tiện ích ghi cặp file chứng chỉ (.crt) và khóa bí mật (.key) ra thư mục certs/
fn save_pem(dir: &Path, name: &str, cert_pem: &str, key_pem: &str) -> Result<(), Box<dyn Error>> {
    let cert_path = dir.join(format!("{name}.crt")); // Đường dẫn file chứng chỉ công khai
    let key_path = dir.join(format!("{name}.key")); // Đường dẫn file khóa bí mật (Private Key)
    fs::write(&cert_path, cert_pem)?; // Ghi nội dung chứng chỉ định dạng PEM xuống đĩa
    fs::write(&key_path, key_pem)?; // Ghi nội dung khóa bí mật định dạng PEM xuống đĩa
    println!(
        "  [OK] Da tao {} va {}",
        cert_path.display(),
        key_path.display()
    ); // In thông báo hoàn tất
    Ok(()) // Trả về thành công
}

fn main() -> Result<(), Box<dyn Error>> {
    let certs_dir = Path::new("certs"); // Thư mục chứa toàn bộ chứng chỉ sẽ sinh ra
    fs::create_dir_all(certs_dir)?; // Tạo thư mục certs/ nếu chưa tồn tại

    println!("[PKI] Bat dau sinh chuoi chung chi mTLS trong thu muc 'certs/'...\n");

    // === 1. Tạo Root CA (Tổ chức chứng thực gốc dùng để ký cho Server và Client hợp lệ) ===
    let ca_key = KeyPair::generate()?; // Sinh cặp khóa ECDSA P-256 ngẫu nhiên cho Root CA
    let mut ca_params = CertificateParams::new(Vec::<String>::new())?; // Khởi tạo tham số chứng chỉ (CA không cần SAN domain)
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained); // Đánh dấu đây là chứng chỉ CA có quyền ký chứng chỉ con
    ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign]; // Cấp quyền ký chứng chỉ và ký danh sách thu hồi
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "RustProtocol Root CA"); // Đặt tên định danh (CN) cho Root CA
    let ca_cert = ca_params.self_signed(&ca_key)?; // Root CA tự ký chính nó bằng khóa bí mật của mình
    save_pem(certs_dir, "ca", &ca_cert.pem(), &ca_key.serialize_pem())?; // Lưu ca.crt và ca.key

    // === 2. Tạo Server Cert (Được ký bởi Root CA, gắn SAN = localhost & 127.0.0.1) ===
    let server_key = KeyPair::generate()?; // Sinh cặp khóa riêng cho Server
    let mut server_params =
        CertificateParams::new(vec!["localhost".to_string(), "127.0.0.1".to_string()])?; // Gắn Subject Alternative Name (SAN) bắt buộc trong TLS 1.3
    server_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth]; // Chỉ định chứng chỉ dùng để xác thực máy chủ
    server_params
        .distinguished_name
        .push(DnType::CommonName, "mtls-server.local"); // Đặt CN cho Server
    let server_cert = server_params.signed_by(&server_key, &ca_cert, &ca_key)?; // Dùng Root CA ký chứng chỉ Server
    save_pem(
        certs_dir,
        "server",
        &server_cert.pem(),
        &server_key.serialize_pem(),
    )?; // Lưu server.crt và server.key

    // === 3. Tạo Client Cert hợp lệ (Được ký bởi Root CA -> Server sẽ cho phép kết nối) ===
    let client_key = KeyPair::generate()?; // Sinh cặp khóa riêng cho Client hợp lệ
    let mut client_params = CertificateParams::new(Vec::<String>::new())?; // Client cert không bắt buộc SAN domain
    client_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth]; // Chỉ định chứng chỉ dùng để xác thực máy khách
    client_params
        .distinguished_name
        .push(DnType::CommonName, "trusted-client-01"); // Đặt CN định danh cho Client hợp lệ
    let client_cert = client_params.signed_by(&client_key, &ca_cert, &ca_key)?; // Dùng Root CA ký chứng chỉ Client
    save_pem(
        certs_dir,
        "client",
        &client_cert.pem(),
        &client_key.serialize_pem(),
    )?; // Lưu client.crt và client.key

    // === 4. Tạo Client Cert giả mạo (Tự ký, KHÔNG qua Root CA -> để test Server chặn ở Bước 2) ===
    let rogue_key = KeyPair::generate()?; // Sinh cặp khóa cho Client giả mạo
    let mut rogue_params = CertificateParams::new(Vec::<String>::new())?; // Tham số chứng chỉ giả mạo
    rogue_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth]; // Vẫn khai báo ClientAuth
    rogue_params
        .distinguished_name
        .push(DnType::CommonName, "rogue-client-99"); // Đặt CN cho Client giả mạo
    let rogue_cert = rogue_params.self_signed(&rogue_key)?; // Tự ký (không có chữ ký của Root CA)
    save_pem(
        certs_dir,
        "rogue_client",
        &rogue_cert.pem(),
        &rogue_key.serialize_pem(),
    )?; // Lưu rogue_client.crt và rogue_client.key

    println!("\n[DONE] Da sinh xong toan bo 4 cap chung chi (CA, Server, Client hop le, Client gia mao)!");
    Ok(())
}

// 4. Chạy và kiểm tra
// cargo run
// Get-ChildItem certs
