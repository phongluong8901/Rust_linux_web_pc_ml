Sang Project 2 của Tầng 4: cdp-scraper — High-Speed Headless Scraper & Web Automator (chromiumoxide, reqwest, tokio).

Ở Bước 1, ta dựng lõi điều khiển trình duyệt headless qua Chrome DevTools Protocol (CDP) bằng chromiumoxide:

Tự động khởi chạy Chrome/Chromium ở chế độ headless và nối vào vòng lặp sự kiện CDP trên 1 task tokio::spawn.

Mở trang web, trích xuất tiêu đề (get_title), chạy JavaScript trực tiếp trong DOM (page.evaluate) để lấy danh sách link.

Chụp ảnh toàn trang (example.png) và đóng trình duyệt sạch sẽ.

# ---
cargo add chromiumoxide
cargo add reqwest

cargo add serde --features derive
cargo add serde_json

# ---
cdp-scraper là một Hybrid Web Scraper & Browser Automator (bộ cào dữ liệu và tự động hóa trình duyệt lai) viết bằng Rust, đóng gói thành 1 file binary duy nhất.

Nó kết hợp hai cơ chế song song trong cùng một pipeline:

Fast HTTP Pool (reqwest + Semaphore + Rate Limiter + Proxy Pool): Tải cực nhanh các API và trang HTML tĩnh, tái sử dụng kết nối Keep-Alive, tự giới hạn tốc độ để tránh bị chặn IP (429).

Headless Chrome qua CDP (chromiumoxide): Tự động fallback (chuyển hướng) sang trình duyệt thật khi gặp trang SPA nặng JavaScript (React, Next.js) hoặc trang chặn bot (403/503) để render DOM, chạy JS trực tiếp và chụp màn hình.

Chịu lỗi & Xuất dữ liệu (Retry Backoff + JSONL): Tự thử lại khi rớt mạng và ghi nối đuôi từng dòng ra scraped.jsonl theo kiểu streaming, không dồn dữ liệu gây tràn RAM.

Ứng dụng thực tế
Làm công cụ thu thập dữ liệu cho AI Agent / RAG: Thay vì dùng Selenium/Playwright mở trình duyệt cho mọi URL (rất nặng RAM), engine này cho 80% trang tĩnh đi qua HTTP siêu nhẹ và chỉ bật tab Chrome cho 20% trang cần render JS. Tốc độ cao mà vẫn đọc được nội dung động.

Tự động hóa thao tác web & giám sát (Monitoring): Tự động theo dõi biến động giá, kiểm tra trang web có bị lỗi trắng trang hay không, chụp ảnh đối chứng, hoặc thực thi chuỗi thao tác trên các trang web phức tạp.

Triển khai làm Worker siêu nhẹ: Vì biên dịch ra 1 file binary độc lập (không cần cài Python hay Node.js), bạn có thể dễ dàng nhúng nó làm skill cào web/tìm kiếm cho app desktop (như Desktop Mate) hoặc chạy ngầm trên server Linux/Windows.