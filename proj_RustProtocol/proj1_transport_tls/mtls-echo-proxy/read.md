Sang Project 2 của Nhóm 1 (Transport, Framing & TLS): mtls-echo-proxy (tokio-rustls + rcgen) — tự sinh chuỗi chứng chỉ PKI (CA / Server / Client) và dựng TCP Proxy xác thực 2 chiều mTLS (TLS 1.3), chỉ cho phép Client có chứng chỉ do CA cấp mới được kết nối.
Lộ trình 3 bước cho mtls-echo-proxy:
Bước 1: Dùng rcgen tự sinh Root CA, Server Cert (ký bởi CA), Client Cert hợp lệ (ký bởi CA) và Client Cert giả mạo (tự ký, không qua CA), lưu toàn bộ ra thư mục certs/ dưới dạng PEM.
Bước 2: Dựng mTLS Echo Server & Client bằng tokio-rustls: Server bật xác thực chứng chỉ Client (WebPkiClientVerifier), chấp nhận Client hợp lệ và chặn ngay Client giả mạo.
Bước 3: Nâng cấp thành mTLS TCP Reverse Proxy chuyển tiếp 2 chiều (copy_bidirectional) từ Client đã xác thực mTLS vào một Backend TCP nội bộ.