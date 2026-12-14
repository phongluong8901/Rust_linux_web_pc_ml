// 5. Chạy và kiểm tra trên 3 cửa sổ PowerShell
// Cửa sổ 1 (Backend nội bộ):

// PowerShell

// cargo run --bin backend
// Cửa sổ 2 (WAF Reverse Proxy):

// PowerShell

// cargo run --bin waf
// Cửa sổ 3 (Test gửi request đi qua WAF):

// PowerShell

// curl.exe -X POST "http://127.0.0.1:18081/api/login?user=phong" -d "hello=world"
// Nếu cửa sổ 3 in ra [Backend :13001] Xu ly thanh cong! kèm đúng Method: POST, URI: /api/login?user=phong, Body: hello=world thì Reverse Proxy đã thông.

// ---
// Sang Bước 2: Gắn WAF Engine — Chặn SQLi, XSS, Path Traversal và Bot/Scanner.

// Mọi request đi qua mini-waf sẽ bị soi qua bộ luật Regex biên dịch sẵn trong WafState (không biên dịch lại mỗi request để giữ độ trễ cực thấp). Nếu dính luật, WAF trả thẳng 403 Forbidden và chặn đứng trước cửa — backend không hề bị chạm tới.

// 3. Chạy và thử tấn công vào WAF
// Khởi động lại waf (giữ nguyên backend đang chạy ở cửa sổ 1):

// PowerShell

// cargo run --bin waf
// Ở cửa sổ PowerShell 3, bắn lần lượt 5 lệnh curl.exe sau:

// Request sạch (phải lọt qua 200 OK vào Backend):

// PowerShell

// curl.exe -i "http://127.0.0.1:18081/api/products?id=42"
// Thử SQL Injection (403 Forbidden):

// PowerShell

// curl.exe -i "http://127.0.0.1:18081/api/login?user=admin' OR 1=1--"
// Thử XSS trong Body (403 Forbidden):

// PowerShell

// curl.exe -i -X POST "http://127.0.0.1:18081/api/comment" -d "msg=<script>alert(1)</script>"
// Thử Path Traversal (403 Forbidden):

// PowerShell

// curl.exe -i "http://127.0.0.1:18081/files?path=../../etc/passwd"
// Thử giả lập Scanner sqlmap (403 Forbidden):

// PowerShell

// curl.exe -i -A "sqlmap/1.7" "http://127.0.0.1:18081/api/products"

// ---
// Sang Bước 3 (bước cuối của mini-waf): Luật động (Dynamic Rules) & Ghi Attack Log (JSONL).

// Ta nâng cấp waf.rs thêm 2 tính năng thực chiến của WAF production:

// Chặn nóng không cần restart: Mở API quản trị /_waf/block-ip, /_waf/unblock-ip và /_waf/block-keyword để cập nhật danh sách chặn trực tiếp trong RAM (RwLock).

// Ghi nhật ký tấn công (Attack Log): Mọi request bị chặn 403 đều được ghi nối tiếp vào file waf_attacks.jsonl (mỗi dòng 1 JSON) và xem lại nhanh qua GET /_waf/logs.
