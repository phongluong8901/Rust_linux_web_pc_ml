Sang Project 2 (Nhóm 7 — RustPC): file-vault (aes-gcm + argon2 + rpassword) — công cụ mã hóa và khóa file/thư mục cục bộ chuẩn quân sự AES-256-GCM, dẫn xuất khóa bằng Argon2id từ mật khẩu nhập ẩn trên terminal.

Lộ trình 3 bước cho file-vault:
Bước 1: Mã hóa (lock <file>) và giải mã (unlock <file.vault>) một file bất kỳ bằng AES-256-GCM + Argon2id (tự sinh salt 16 byte + nonce 12 byte ngẫu nhiên gắn vào đầu file .vault và xác thực toàn vẹn dữ liệu).

Bước 2: Hỗ trợ kéo-thả (Drag & Drop) file trực tiếp lên file chạy .exe (tự động nhận diện đuôi .vault để mở khóa, file thường thì khóa lại) + cờ --delete (-d) xóa file gốc sau khi khóa.

Bước 3: Hỗ trợ khóa/mở khóa cả thư mục (Folder Vault) — đóng gói đệ quy toàn bộ cây thư mục kèm đường dẫn tương đối thành một file <folder>.vault duy nhất và khôi phục nguyên vẹn cấu trúc thư mục khi giải mã.