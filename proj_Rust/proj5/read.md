Tầng này có 3 project rất sát với nhu cầu tự động hóa PC/trình duyệt và quản trị hệ thống của bạn:

OS-Level Macro & GUI Automator (rdev, enigo, arboard, Windows API / X11-Wayland) — chạy ngầm < 5MB RAM, bắt global hotkey, điều khiển chuột/phím, đọc/ghi clipboard và chạy kịch bản.

High-Speed Headless Scraper & Web Automator (chromiumoxide, reqwest, tokio) — điều khiển trình duyệt qua CDP kết hợp pool request song song, xoay proxy, rate limit.

Real-Time File Sync (mini rsync) (notify, zstd, differential sync) — theo dõi thư mục real-time, rolling hash chỉ gửi đúng phần byte thay đổi qua mạng

# ---
cargo new sys-macro
cd sys-macro
cargo add rdev enigo arboard

cargo new cdp-scraper
cd cdp-scraper
cargo add tokio --features full
cargo add futures
cargo add chromiumoxide --no-default-features --features tokio-runtime

cargo new mini-rsync
cd mini-rsync
cargo add notify