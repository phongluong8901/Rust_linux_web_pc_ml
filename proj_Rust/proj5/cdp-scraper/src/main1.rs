// Nhập `Browser` (đối tượng điều khiển trình duyệt) và `BrowserConfig` (cấu hình khởi chạy Chrome) từ `chromiumoxide`.
use chromiumoxide::browser::{Browser, BrowserConfig};
// Nhập `ScreenshotParams` để cấu hình tham số chụp ảnh màn hình (như chụp toàn trang).
use chromiumoxide::page::ScreenshotParams;
// Nhập trait `StreamExt` từ `futures` để gọi `.next().await` trên luồng sự kiện CDP (`handler`).
use futures::StreamExt;
// Nhập `Instant` từ thư viện chuẩn để đo tổng thời gian chạy từ lúc khởi tạo đến lúc đóng trình duyệt.
use std::time::Instant;

// Macro của Tokio khởi tạo runtime bất đồng bộ đa luồng cho hàm `main`.
#[tokio::main]
// Hàm `main` bất đồng bộ, trả về `Result` với kiểu lỗi tổng quát `Box<dyn Error>` để dùng toán tử `?`.
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Lưu mốc thời gian bắt đầu chương trình.
    let start = Instant::now();
    // Khai báo URL mục tiêu cần mở và trích xuất dữ liệu.
    let target_url = "https://example.com";

    // In thông báo đang khởi động trình duyệt headless.
    println!("[cdp-scraper] Dang khoi chay Headless Chrome qua CDP...");

    // 1. Tạo cấu hình trình duyệt bằng builder pattern.
    let config = BrowserConfig::builder()
        // Đặt kích thước cửa sổ viewport là 1280x800 pixel.
        .window_size(1280, 800)
        // Hoàn tất cấu hình; mặc định `chromiumoxide` tự tìm file thực thi Chrome/Chromium/Edge trên máy.
        .build()
        // Chuyển lỗi dạng chuỗi của builder thành `String` để tương thích với `?`.
        .map_err(|e| format!("Loi cau hinh BrowserConfig: {}", e))?;

    // Khởi chạy tiến trình Chrome ở chế độ headless và nhận về:
    // - `browser`: tay cầm gửi lệnh CDP (mở tab, đóng trình duyệt...)
    // - `handler`: luồng (`Stream`) chuyên bơm và xử lý gói tin giao tiếp WebSocket CDP.
    let (mut browser, mut handler) = Browser::launch(config).await?;

    // 2. Spawn 1 task nền trên Tokio để liên tục poll `handler`.
    // (Bắt buộc phải có: nếu `handler` không được poll, mọi lệnh gửi qua `browser` hay `page` sẽ bị treo.)
    let handler_task = tokio::spawn(async move {
        // Lặp nhận từng sự kiện/phản hồi từ luồng CDP cho tới khi đóng kết nối.
        while let Some(event) = handler.next().await {
            // Nếu kết nối CDP bị ngắt hoặc gặp lỗi thì thoát vòng lặp nền.
            if event.is_err() {
                break;
            }
        }
    });

    // 3. In URL sắp mở.
    println!("[cdp-scraper] Dang mo trang: {}", target_url);
    // Tạo một tab mới trong trình duyệt và điều hướng tới `target_url`, chờ trang sẵn sàng.
    let page = browser.new_page(target_url).await?;

    // 4. Lấy tiêu đề thẻ `<title>` của trang qua lệnh CDP.
    let title = page
        // Gọi bất đồng bộ trả về `Result<Option<String>>`.
        .get_title()
        // Dùng `?` để đẩy lỗi lên nếu lệnh CDP thất bại.
        .await?
        // Nếu trang không có thẻ `<title>` (`None`), thay bằng chuỗi mặc định.
        .unwrap_or_else(|| "(khong co tieu de)".to_string());

    // 5. Chạy đoạn JavaScript trực tiếp trong ngữ cảnh DOM của trang để lấy nội dung thẻ `<h1>`.
    let heading: String = page
        // Thực thi biểu thức JS và chờ kết quả trả về từ V8 engine của Chrome.
        .evaluate("document.querySelector('h1')?.innerText || ''")
        // Chờ phản hồi CDP và kiểm tra lỗi thực thi.
        .await?
        // Giải tuần tự (deserialize) giá trị JSON trả về từ JS sang kiểu `String` của Rust.
        .into_value()?;

    // Chạy đoạn JS gom toàn bộ thẻ `<a>` trên trang và trích xuất thuộc tính `href` thành mảng chuỗi.
    let links: Vec<String> = page
        // `Array.from(...)` chuyển `NodeList` sang mảng JS chuẩn để trả về JSON array.
        .evaluate("Array.from(document.querySelectorAll('a')).map(a => a.href)")
        // Chờ kết quả thực thi JS.
        .await?
        // Giải tuần tự JSON array sang `Vec<String>` của Rust.
        .into_value()?;

    // In tiêu đề trang đã lấy được.
    println!("  - Title   : {}", title);
    // In nội dung thẻ `<h1>`.
    println!("  - H1      : {}", heading);
    // In danh sách tất cả đường dẫn (`href`) tìm thấy trên trang.
    println!("  - Links   : {:?}", links);

    // 6. Đặt tên file ảnh chụp màn hình đầu ra.
    let screenshot_path = "example.png";
    // Gửi lệnh chụp ảnh màn hình tới Chrome và lưu trực tiếp xuống đĩa.
    page.save_screenshot(
        // Bật `full_page(true)` để chụp toàn bộ chiều dài trang thay vì chỉ khung nhìn 1280x800.
        ScreenshotParams::builder().full_page(true).build(),
        // Đường dẫn file PNG sẽ được ghi ra.
        screenshot_path,
    )
    // Chờ ghi file ảnh xong.
    .await?;
    // In thông báo đã lưu ảnh thành công.
    println!("  - Da luu anh chup man hinh: {}", screenshot_path);

    // 7. Gửi lệnh đóng toàn bộ tiến trình trình duyệt Chrome sạch sẽ (tránh để lại tiến trình zombie).
    browser.close().await?;
    // Chờ task nền `handler_task` kết thúc hoàn toàn sau khi kết nối CDP đóng.
    let _ = handler_task.await;

    // In tổng thời gian hoàn thành (tính bằng giây, làm tròn 2 chữ số thập phân).
    println!(
        "\n[cdp-scraper] Hoan tat trong {:.2}s!",
        start.elapsed().as_secs_f64()
    );
    // Trả về `Ok(())` báo chương trình kết thúc thành công.
    Ok(())
}

// Chạy thử Bước 1:
// PowerShell


// cargo run
// (Nếu máy bạn cài Chrome/Edge ở đường dẫn tùy chỉnh mà chromiumoxide không tự thấy, báo mình lỗi terminal để mình thêm .chrome_executable(...) trỏ thẳng tới file .exe.)