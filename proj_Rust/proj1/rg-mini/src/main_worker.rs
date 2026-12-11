use crossbeam_channel::unbounded;
use std::thread;
use std::time::Duration;

fn main() {
    // Tạo 1 channel không giới hạn sức chứa, trả về cặp (đầu_gửi, đầu_nhận)
    let (tx, rx) = unbounded::<String>();

    // Tạo 2 worker cùng gửi báo cáo về cho main
    for worker_id in 1..=2 {
        // Nhân bản đầu gửi `tx` để đưa cho từng worker
        let tx_clone = tx.clone();

        thread::spawn(move || {
            for step in 1..=3 {
                let tin_nhan = format!("Worker {} xong việc số {}", worker_id, step);

                // Gửi chuỗi qua ống (chuyển luôn quyền sở hữu chuỗi sang main)
                tx_clone.send(tin_nhan).unwrap();

                thread::sleep(Duration::from_millis(200));
            }
            // Khi worker chạy hết vòng lặp này, `tx_clone` của nó tự động bị hủy (drop)
        });
    }

    // QUAN TRỌNG: Hủy đầu gửi `tx` gốc nằm ở main thread!
    // Vì main không gửi gì cả, chỉ nhận. Nếu giữ lại `tx` gốc này, `rx` sẽ tưởng vẫn còn người sắp gửi nữa.
    drop(tx);

    // Main đứng hứng dữ liệu: vòng lặp `for` sẽ tự động dừng khi TẤT CẢ đầu gửi `tx` đều đã bị hủy
    for msg in rx {
        println!("[Main nhận được]: {}", msg);
    }

    println!("--- Tất cả worker đã gửi xong và đóng ống! ---");
}

// Giải pháp là Channel — tưởng tượng nó như một cái ống nước một chiều có 2 đầu:

// tx (Transmitter - đầu gửi): Thread con nhét dữ liệu vào đầu này. Có thể .clone() ra nhiều đầu gửi cho nhiều worker cùng nhét vào chung 1 ống.

// rx (Receiver - đầu nhận): Thread main đứng ở đầu kia hứng dữ liệu ra theo đúng thứ tự. (Với crate crossbeam-channel bạn đã cài ở đầu bài, đầu rx cũng .clone() được để nhiều worker cùng tranh nhau lấy việc).

// 2 cơ chế cốt lõi cần nắm ở Bước 4:
// tx.send(tin_nhan) là hành động chuyển quyền sở hữu (Move): Ngay sau dòng .send(), biến tin_nhan không còn thuộc về worker nữa mà đã nằm trong tay main. Nhờ vậy không bao giờ xảy ra chuyện 2 luồng cùng sửa 1 biến.

// Cách đóng Channel sạch sẽ bằng drop(tx): Vòng lặp for msg in rx hoạt động theo nguyên tắc: "Chừng nào còn ít nhất 1 đầu gửi tx tồn tại trên đời, tôi còn đứng chờ". Khi 2 worker chạy xong, 2 bản tx_clone của chúng tự biến mất; cộng thêm bản tx gốc ở main đã bị drop(tx) từ trước -> tổng số đầu gửi về 0 -> vòng lặp for msg in rx tự thoát êm đẹp.
