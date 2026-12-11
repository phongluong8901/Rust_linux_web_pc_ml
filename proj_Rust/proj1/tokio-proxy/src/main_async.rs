use tokio::io::{AsyncReadExt, AsyncWriteExt}; //Nạp 2 bộ kỹ năng mở rộng (trait) của Tokio để cấp cho đường ống mạng (socket) hai hàm .read() và .write_all() chạy bất đồng bộ. Nếu thiếu dòng này, Rust sẽ báo không tìm thấy hàm đọc/ghi trên socket.
use tokio::net::TcpListener; //Nạp cấu trúc TcpListener dùng để mở cổng mạng và lắng nghe kết nối TCP từ bên ngoài.

//Mặc định hàm main() của Rust chỉ chạy đồng bộ (từng dòng một, gặp mạng chậm là đứng hình cả chương trình). Dòng đánh dấu (macro) này tự động dựng bộ điều phối của Tokio đứng sau hậu trường để quản lý các tác vụ bất đồng bộ.
#[tokio::main]
async fn main() { //Khai báo main là hàm bất đồng bộ. Bên trong hàm async, bạn mới được phép dùng từ khóa .await.
    // Đổi sang cổng 18080 để tránh dải cổng bị Windows/WSL khóa
    //bind("127.0.0.1:18080"): Xin hệ điều hành mở cổng 18080 tại địa chỉ 127.0.0.1 (localhost — chỉ máy bạn tự gọi được cho chính mình).
    // .await: Chờ hệ điều hành cấp cổng xong (nhưng không làm nghẽn CPU).
    // .unwrap(): Mở hộp kết quả Result — thành công thì lấy listener ra dùng, thất bại (ví dụ cổng bị khóa như lỗi 10013 lúc nãy) thì báo lỗi dừng ngay.
    let listener = TcpListener::bind("127.0.0.1:18080").await.unwrap();
    //Hỏi lại listener xem nó đang bám thực tế ở địa chỉ nào (local_addr()), bóc hộp bằng .unwrap() rồi in lên màn hình để xác nhận.
    println!("Server đang nghe tại {}...", listener.local_addr().unwrap());

    // Đứng chờ 1 khách kết nối tới
    //listener.accept().await: Đứng chờ tại dòng này cho tới khi có khách kết nối tới.
    // Khi có khách, hàm trả về một cặp 2 giá trị và tách luôn ra thành 2 biến:
    // mut socket: Đường ống giao tiếp riêng với vị khách đó. Phải có mut (cho phép sửa đổi) vì lát nữa ta sẽ đọc và ghi dữ liệu trực tiếp qua ống này.
    // addr: Địa chỉ IP và cổng nguồn của vị khách (ví dụ 127.0.0.1:54321).
    let (mut socket, addr) = listener.accept().await.unwrap();
    println!("Có khách kết nối từ: {}", addr);

    // Tạo một mảng cố định gồm đúng 1024 số 0 thuộc kiểu u8 (1 byte). Hãy hình dung đây là cái xô chứa tối đa 1KB dữ liệu thô nằm trên bộ nhớ Stack, có mut để lát nữa đổ dữ liệu mạng đè lên các số 0 này.
    let mut buf = [0u8; 1024];

    // Đọc dữ liệu từ mạng đổ vào xô
    // socket.read(&mut buf): Cho phép hàm read mượn tạm quyền sửa (&mut) cái xô buf để đổ các byte khách gửi qua mạng vào đó.
    // let n = ...: Hàm trả về số nguyên n (usize) cho biết thực tế đã nhận được bao nhiêu byte (ví dụ khách gõ "hello" thì n = 5, 1019 ô còn lại trong xô vẫn là số 0).
    let n = socket.read(&mut buf).await.unwrap();
    //&buf[..n]: Cắt lấy đúng n byte đầu tiên có dữ liệu thật (bỏ qua đống số 0 thừa phía sau).
    // String::from_utf8_lossy(...): Dịch mảng byte thô thành chuỗi chữ đọc được. Từ lossy (chấp nhận mất mát) giúp an toàn tuyệt đối: nếu khách gửi byte rác không phải chữ UTF-8, Rust sẽ thay bằng ký tự `` chứ không làm sập server.
    println!("Nhận {} bytes: {}", n, String::from_utf8_lossy(&buf[..n]));

    // Đẩy ngược toàn bộ n byte vừa cắt qua đường ống socket trả lại cho khách. Dùng write_all để đảm bảo Tokio gửi cho bằng hết toàn bộ n byte chứ không gửi nửa vời.
    socket.write_all(&buf[..n]).await.unwrap();
    println!("Đã gửi trả xong, tắt server!");
}