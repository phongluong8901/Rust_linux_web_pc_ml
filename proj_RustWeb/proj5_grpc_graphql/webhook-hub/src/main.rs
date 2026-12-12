// 6. Chạy và kiểm tra
// Mở 2 cửa sổ PowerShell tại thư mục webhook-hub:

// Cửa sổ 1: cargo run --bin receiver

// Cửa sổ 2: cargo run --bin sender

// Bạn sẽ thấy gói 1 trả 200 OK | Webhook accepted, còn gói 2 (chỉ sửa đúng 1 con số trong body) bị chặn ngay với 401 Unauthorized | Invalid HMAC signature.

// ---
// Sang Bước 2: Chống Replay Attack (X-Timestamp) & Idempotency (event_id).

// Chống Replay Attack: Nếu kẻ tấn công bắt được 1 gói Webhook hợp lệ rồi gửi lại sau đó 5 phút, chữ ký cũ vẫn đúng. Giải pháp (giống Stripe) là gộp timestamp vào chuỗi ký ("{timestamp}.{body}") và từ chối mọi gói lệch quá 60 giây.

// Idempotency: Mạng chập chờn có thể khiến Sender gửi trùng 1 sự kiện 2 lần. Receiver lưu các event_id đã xử lý vào HashSet — nếu gặp lại thì trả 200 OK nhưng không chạy lại nghiệp vụ.

// 4. Chạy và kiểm tra
// Tắt receiver cũ (Ctrl + C) rồi chạy lại trên 2 cửa sổ PowerShell:

// Cửa sổ 1: cargo run --bin receiver

// Cửa sổ 2: cargo run --bin sender

// Kết quả sẽ thấy:

// Gói 1: 200 OK | Webhook accepted

// Gói 2: 200 OK | Duplicate event 'evt_100' ignored

// Gói 3: 401 Unauthorized | Expired timestamp (Replay rejected)

// ---
// Sang Bước 3 (bước cuối của webhook-hub): Retry tự động với Exponential Backoff phía Sender khi Receiver gặp lỗi tạm thời (500 Internal Server Error hoặc lỗi mạng).

// Nguyên tắc thực tế của Webhook Retry:

// Chỉ retry khi gặp lỗi mạng hoặc 5xx / 429 — không retry lỗi 400 / 401 (vì sai dữ liệu hoặc sai chữ ký thì gửi lại vẫn sai).

// Exponential Backoff: Tăng thời gian chờ theo cấp số nhân (1s -> 2s -> 4s) để tránh làm sập Receiver đang quá tải.

// Ký lại X-Timestamp mới ở mỗi lần retry (nhưng giữ nguyên event_id cũ) để tránh bị từ chối do quá hạn timestamp.

// 3. Chạy và kiểm tra
// Tắt receiver cũ (Ctrl + C) rồi chạy lại trên 2 cửa sổ PowerShell:

// Cửa sổ 1: cargo run --bin receiver

// Cửa sổ 2: cargo run --bin sender

// Bạn sẽ thấy Sender tự động xử lý trọn chu trình:

// Lần 1: Receiver trả 500 → Sender chờ 1s.

// Lần 2: Receiver trả 500 → Sender chờ 2s.

// Lần 3: Receiver trả 200 OK | Webhook accepted → Sender báo THANH CONG và dừng ngay.

// Chạy lại cargo run --bin sender thêm 1 lần nữa (không tắt receiver) sẽ thấy lần này ăn ngay 200 OK | Duplicate event 'evt_flaky_01' ignored nhờ cơ chế Idempotency ở Bước 2.
