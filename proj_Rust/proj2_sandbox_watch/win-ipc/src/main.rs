// // Bước 1: Kênh Named Pipe 2 chiều (Server & Client)

// use std::env; //Đọc tham số dòng lệnh (server hoặc client).
// use std::io::{self, BufRead, Write}; //Đọc từng dòng người dùng gõ từ bàn phím (stdin.lock().lines()). (Lưu ý: Write ở đây chưa dùng tới, có thể xóa để tránh warning).
// use std::ptr::{null, null_mut}; //Tạo con trỏ NULL chỉ-đọc và có-thể-ghi truyền vào các tham số tùy chọn của Win32 API.
// use windows_sys::Win32::Foundation::{
//     CloseHandle, GetLastError, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE,
//     INVALID_HANDLE_VALUE,
// };
// //HANDLE, CloseHandle, GetLastError: Tay cầm đối tượng nhân Windows, hàm đóng handle và hàm lấy mã lỗi gần nhất.
// //INVALID_HANDLE_VALUE: Giá trị -1 báo lỗi của CreateNamedPipeW và CreateFileW.
// //ERROR_PIPE_CONNECTED: Mã lỗi đặc biệt 535 báo rằng Client đã kịp nối vào Pipe trước khi Server kịp gọi ConnectNamedPipe (vẫn tính là kết nối thành công).
// //GENERIC_READ | GENERIC_WRITE: Quyền đọc và ghi khi Client mở Pipe
// use windows_sys::Win32::Storage::FileSystem::{
//     CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, OPEN_EXISTING,
//     PIPE_ACCESS_DUPLEX,
// };
// //CreateFileW, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL: Mở đường ống đã tồn tại phía Client.
// //ReadFile, WriteFile: Đọc/ghi byte qua Pipe.
// //FlushFileBuffers: Ép nhân Windows đẩy sạch dữ liệu trong bộ đệm sang đầu bên kia trước khi tiếp tục.
// //PIPE_ACCESS_DUPLEX: Mở đường ống 2 chiều (cả Server và Client đều đọc/ghi được).
// use windows_sys::Win32::System::Pipes::{
//     ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW, PIPE_READMODE_MESSAGE,
//     PIPE_TYPE_MESSAGE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
// };
// //CreateNamedPipeW: Tạo một instance Named Pipe mới trong nhân Windows.
// //ConnectNamedPipe / DisconnectNamedPipe: Đợi Client nối vào / ngắt kết nối phía Server.
// //WaitNamedPipeW: Client đứng chờ nếu Server đang bận khởi tạo instance Pipe.
// //PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE: Truyền và đọc theo từng gói tin trọn vẹn (bảo toàn ranh giới message).
// //PIPE_WAIT: Chế độ đồng bộ (blocking — gọi đọc/ghi sẽ chờ cho tới khi xong).
// //PIPE_UNLIMITED_INSTANCES: Cho phép tạo không giới hạn số instance cho cùng một tên Pipe (tối đa 255).

// // Tên đường ống chuẩn trên Windows bắt buộc phải có tiền tố `\\.\pipe\`
// const PIPE_NAME: &str = r"\\.\pipe\rust_win_ipc";

// //Chuyển chuỗi UTF-8 của Rust sang chuỗi UTF-16 có ký tự kết thúc \0 cho các hàm Win32 đuôi W
// fn to_wide(s: &str) -> Vec<u16> {
//     format!("{}\0", s).encode_utf16().collect()
// }

// // =========================================================================
// // KHỐI 1: NAMED PIPE SERVER — TẠO ĐƯỜNG ỐNG VÀ CHỜ CLIENT KẾT NỐI
// // =========================================================================
// fn run_server() {
//     let pipe_w = to_wide(PIPE_NAME); //Chuẩn bị tên Pipe dạng UTF-16.

//     unsafe {
//         // 1. Xin nhân Windows tạo đối tượng Named Pipe trong không gian kernel
//         //    - PIPE_ACCESS_DUPLEX : Truyền nhận 2 chiều (Server <-> Client)
//         //    - PIPE_TYPE_MESSAGE  : Gửi nhận theo từng gói tin trọn vẹn (không bị dính byte như TCP)
//         //Tạo đường ống trong nhân OS: truyền 2 chiều, chế độ gói tin, blocking, không giới hạn instance, bộ đệm Out/In mỗi chiều 4096 byte, timeout mặc định 0 (50ms), quyền bảo mật mặc định (null()).
//         let h_pipe: HANDLE = CreateNamedPipeW(
//             pipe_w.as_ptr(),
//             PIPE_ACCESS_DUPLEX,
//             PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT,
//             PIPE_UNLIMITED_INSTANCES,
//             4096, // Kích thước đệm ghi (Out buffer)
//             4096, // Kích thước đệm đọc (In buffer)
//             0,    // Timeout mặc định (50ms)
//             null(),
//         );

//         //Dừng chương trình nếu tạo Pipe thất bại.
//         if h_pipe == INVALID_HANDLE_VALUE {
//             panic!("CreateNamedPipeW loi: {}", GetLastError());
//         }

//         println!("[Server] Da tao kenh IPC: {}", PIPE_NAME);
//         println!("[Server] Dang cho Client ket noi...");

//         // 2. Ngủ chờ cho tới khi có một Client mở đường ống này
//         //    Lưu ý: Nếu Client nối vào ngay giữa lúc CreateNamedPipeW và ConnectNamedPipe,
//         //    hàm trả về 0 nhưng GetLastError() == ERROR_PIPE_CONNECTED (vẫn tính là thành công).

//         //Block luồng hiện tại chờ Client kết nối. Nếu Client đã nối vào từ trước,
//         let connected =
//             ConnectNamedPipe(h_pipe, null_mut()) != 0 || GetLastError() == ERROR_PIPE_CONNECTED;

//         //Đóng handle rồi báo lỗi nếu quá trình chờ kết nối gặp sự cố.
//         if !connected {
//             CloseHandle(h_pipe);
//             panic!("ConnectNamedPipe loi: {}", GetLastError());
//         }

//         println!("[Server] Client da ket noi thanh cong!\n");

//         // 3. Vòng lặp nhận gói tin từ Client và gửi phản hồi lại
//         let mut buf = [0u8; 4096]; //Cấp phát mảng 4 KB trên Stack và vào vòng lặp nhận dữ liệu.
//         loop {
//             let mut bytes_read: u32 = 0;
//             //Đọc trọn vẹn 1 gói tin từ Client vào buf, số byte thực tế đọc được ghi vào bytes_read.
//             let ok_read = ReadFile(
//                 h_pipe,
//                 buf.as_mut_ptr() as _,
//                 buf.len() as u32,
//                 &mut bytes_read,
//                 null_mut(),
//             );

//             //Nếu Client đóng kết nối (lỗi ERROR_BROKEN_PIPE) hoặc không còn dữ liệu thì thoát vòng lặp.
//             if ok_read == 0 || bytes_read == 0 {
//                 println!("[Server] Client da ngat ket noi.");
//                 break;
//             }

//             //Chuyển lát cắt byte vừa đọc thành chuỗi để in ra màn hình.
//             let msg = String::from_utf8_lossy(&buf[..bytes_read as usize]);
//             println!("[Server nhan] {}", msg);

//             //Nếu Client gửi "quit" (không phân biệt hoa/thường), gửi lại câu tạm biệt bằng WriteFile, ép đẩy buffer bằng FlushFileBuffers(h_pipe) rồi thoát vòng lặp.
//             if msg.trim().eq_ignore_ascii_case("quit") {
//                 let bye = b"Server xac nhan dong phien.";
//                 let mut written: u32 = 0;
//                 WriteFile(
//                     h_pipe,
//                     bye.as_ptr() as _,
//                     bye.len() as u32,
//                     &mut written,
//                     null_mut(),
//                 );
//                 FlushFileBuffers(h_pipe);
//                 break;
//             }

//             // Đóng gói phản hồi gửi ngược lại cho Client
//             //Tạo chuỗi phản hồi ACK, ghi ngược về cho Client và xả bộ đệm ngay lập tức.
//             let reply = format!(
//                 "ACK tu Windows Kernel Pipe | Da nhan {} bytes: '{}'",
//                 bytes_read, msg
//             );
//             let mut written: u32 = 0;
//             WriteFile(
//                 h_pipe,
//                 reply.as_ptr() as _,
//                 reply.len() as u32,
//                 &mut written,
//                 null_mut(),
//             );
//             FlushFileBuffers(h_pipe);
//         }

//         // 4. Ngắt kết nối phía Server và đóng Handle
//         //Ngắt đầu nối phía Server và giải phóng đối tượng Pipe khỏi nhân Windows.
//         DisconnectNamedPipe(h_pipe);
//         CloseHandle(h_pipe);
//         println!("[Server] Da don dep xong Named Pipe.");
//     }
// }

// // =========================================================================
// // KHỐI 2: NAMED PIPE CLIENT — KẾT NỐI VÀO ĐƯỜNG ỐNG NHƯ MỘT FILE THÔNG THƯỜNG
// // =========================================================================
// fn run_client() {
//     let pipe_w = to_wide(PIPE_NAME);

//     unsafe {
//         // Chờ tối đa 3000ms nếu Server đang bận khởi tạo instance
//         //Kiểm tra xem Server đã mở Pipe chưa; nếu Server chưa sẵn sàng, chờ tối đa 3000 ms rồi mới báo lỗi.
//         if WaitNamedPipeW(pipe_w.as_ptr(), 3000) == 0 {
//             panic!(
//                 "Khong tim thay Server tai {} (ma loi = {}). Hay chay `cargo run -- server` truoc!",
//                 PIPE_NAME,
//                 GetLastError()
//             );
//         }

//         // Ở Windows, Client mở Named Pipe bằng chính hàm mở file CreateFileW!
//         //Mở kết nối tới Pipe đang tồn tại (OPEN_EXISTING) với quyền đọc/ghi. Tham số thứ 3 là 0 (không chia sẻ handle).
//         let h_pipe: HANDLE = CreateFileW(
//             pipe_w.as_ptr(),
//             GENERIC_READ | GENERIC_WRITE,
//             0,
//             null(),
//             OPEN_EXISTING,
//             FILE_ATTRIBUTE_NORMAL,
//             null_mut(),
//         );

//         //Kiểm tra lỗi nếu không mở được Pipe.
//         if h_pipe == INVALID_HANDLE_VALUE {
//             panic!("CreateFileW ket noi Pipe loi: {}", GetLastError());
//         }

//         println!("[Client] Da ket noi toi {}", PIPE_NAME);
//         println!("[Client] Go tin nhan roi bam Enter (go `quit` de thoat):\n");

//         //Lấy luồng nhập bàn phím và tạo bộ đệm 4 KB chờ nhận phản hồi từ Server.
//         let stdin = io::stdin();
//         let mut resp_buf = [0u8; 4096];

//         //Đọc từng dòng người dùng gõ và bấm Enter. Nếu dòng rỗng (text.is_empty()) thì bỏ qua.
//         for line in stdin.lock().lines() {
//             let text = match line {
//                 Ok(l) => l,
//                 Err(_) => break,
//             };
//             if text.is_empty() {
//                 continue;
//             }

//             // Ghi gói tin vào Pipe
//             let mut written: u32 = 0;
//             //Gửi chuỗi vừa gõ vào Pipe sang Server; nếu lỗi thì thoát vòng lặp.
//             let ok_w = WriteFile(
//                 h_pipe,
//                 text.as_ptr() as _,
//                 text.len() as u32,
//                 &mut written,
//                 null_mut(),
//             );
//             //Đứng chờ đọc gói tin phản hồi từ Server gửi về.
//             if ok_w == 0 {
//                 println!("[Client] Loi ghi du lieu: {}", GetLastError());
//                 break;
//             }

//             // Đọc gói phản hồi từ Server
//             let mut bytes_read: u32 = 0;
//             let ok_r = ReadFile(
//                 h_pipe,
//                 resp_buf.as_mut_ptr() as _,
//                 resp_buf.len() as u32,
//                 &mut bytes_read,
//                 null_mut(),
//             );
//             //Nếu người dùng vừa gửi "quit", thoát vòng lặp sau khi đã nhận câu xác nhận từ Server.
//             if ok_r == 0 || bytes_read == 0 {
//                 println!("[Client] Server da dong kenh.");
//                 break;
//             }

//             println!(
//                 "[Client nhan] {}\n",
//                 String::from_utf8_lossy(&resp_buf[..bytes_read as usize])
//             );

//             if text.trim().eq_ignore_ascii_case("quit") {
//                 break;
//             }
//         }
//         //Đóng kết nối phía Client.
//         CloseHandle(h_pipe);
//     }
// }

// // =========================================================================
// // KHỐI 3: ĐIỀU PHỐI CHẾ ĐỘ CHẠY
// // =========================================================================
// fn main() {
//     //Lấy tham số đầu tiên sau tên file .exe và so khớp:
//     match env::args().nth(1).as_deref() {
//         Some("server") => run_server(), //chạy run_server().
//         Some("client") => run_client(), //chạy run_client().
//         _ => {
//             //(không truyền hoặc truyền sai) $\rightarrow$ in hướng dẫn sử dụng ra màn hình.
//             println!("Cach dung win-ipc:");
//             println!("  Cua so 1 (Server): cargo run -- server");
//             println!("  Cua so 2 (Client): cargo run -- client");
//         }
//     }
// }

// // 3 đặc điểm kiến trúc của Windows Named Pipes ở Bước 1:
// // Không gian tên ảo \\.\pipe\: Named Pipes không tạo file thật trên ổ đĩa C:\ hay D:\ mà nằm hoàn toàn trong bộ nhớ của nhân Windows (Named Pipe File System — NPFS), nên tốc độ truyền dữ liệu giữa các tiến trình cao hơn nhiều lần so với TCP loopback (127.0.0.1) và không chiếm cổng mạng.

// // Chế độ gói tin (PIPE_TYPE_MESSAGE): Khác với luồng byte thô (Stream) dễ bị dính 2 gói tin vào làm một, chế độ Message bảo toàn ranh giới từng lần WriteFile — Client gửi 1 thông điệp thì Server gọi ReadFile nhận trọn vẹn đúng 1 thông điệp đó.

// // Thống nhất I/O trên Windows (CreateFileW): Mọi đối tượng I/O trong nhân NT (file ổ cứng, cổng COM, Named Pipe) đều dùng chung một bộ hàm CreateFileW / ReadFile / WriteFile / CloseHandle.

// // Chạy thử Bước 1 trên 2 cửa sổ PowerShell:
// // Cửa sổ 1 (khởi động Server trước):

// // PowerShell

// // cargo run -- server
// // Cửa sổ 2 (mở tại cùng thư mục win-ipc và chạy Client):

// // PowerShell

// // cargo run -- client
// // Gõ thử vài tin nhắn bên cửa sổ 2 rồi gõ quit để đóng phiên — chạy xong báo mình kết quả để sang Bước 2: Multi-Client Concurrent Pipe Server (phục vụ nhiều tiến trình cùng lúc & thực thi lệnh điều khiển)!

// ---Sang Bước 2: Multi-Client Concurrent Pipe Server (Phục vụ nhiều Client đồng thời & Xử lý lệnh điều khiển).
// Ở Bước 1, Server chỉ tạo đúng 1 instance Pipe, phục vụ 1 Client rồi tắt. Trong thực tế, một Windows Service / Daemon phải sống liên tục và tiếp nhận đồng thời nhiều kết nối (ví dụ: vừa có UI dashboard đọc trạng thái, vừa có CLI gửi lệnh).

// Cơ chế cốt lõi của Multi-Client Named Pipe trên Windows:
// Khác với TCP Socket (có 1 listen_socket riêng và accept() trả về socket mới), Named Pipe hoạt động theo mô hình nhân bản Instance:

// Luồng chính tạo một instance mới bằng CreateNamedPipeW với cùng tên \\.\pipe\rust_win_ipc.

// Đợi 1 Client nối vào bằng ConnectNamedPipe.

// Ngay khi Client kết nối, luồng chính đẩy h_pipe sang một std::thread riêng để xử lý, rồi lập tức quay lại Bước 1 tạo ngay một instance Pipe mới chờ Client tiếp theo.
// use std::env;
// use std::io::{self, BufRead};
// use std::process::Command;
// use std::ptr::{null, null_mut};
// use std::sync::atomic::{AtomicUsize, Ordering};
// use std::sync::Arc;
// use std::thread;
// use windows_sys::Win32::Foundation::{
//     CloseHandle, GetLastError, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE,
//     INVALID_HANDLE_VALUE,
// };
// use windows_sys::Win32::Storage::FileSystem::{
//     CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, OPEN_EXISTING,
//     PIPE_ACCESS_DUPLEX,
// };
// use windows_sys::Win32::System::Pipes::{
//     ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW, PIPE_READMODE_MESSAGE,
//     PIPE_TYPE_MESSAGE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
// };
// use windows_sys::Win32::System::Threading::GetCurrentProcessId;

// // Đường dẫn ảo của Named Pipe trong nhân Windows (NPFS - nằm trên RAM, không tạo file trên ổ đĩa).
// // Dấu `.` đại diện cho máy cục bộ (localhost).
// const PIPE_NAME: &str = r"\\.\pipe\rust_win_ipc";

// // =========================================================================
// // HÀM 1: to_wide
// // Mục đích: Chuyển chuỗi UTF-8 của Rust sang mảng UTF-16 có ký tự kết thúc `\0`
// //           vì toàn bộ Win32 API đuôi `W` (Wide) đều yêu cầu chuẩn UTF-16.
// // =========================================================================
// fn to_wide(s: &str) -> Vec<u16> {
//     format!("{}\0", s).encode_utf16().collect()
// }

// // =========================================================================
// // HÀM 2: handle_command (Bộ điều phối lệnh - Command Dispatcher)
// // Mục đích: Phân tích chuỗi lệnh mà Client gửi lên và trả về chuỗi kết quả.
// // Tham số:
// //   - cmd           : Nội dung tin nhắn Client gửi.
// //   - client_id     : Số thứ tự định danh của Client đang gửi lệnh.
// //   - active_clients: Biến đếm nguyên tử (thread-safe) lưu tổng số Client đang kết nối.
// // =========================================================================
// fn handle_command(cmd: &str, client_id: usize, active_clients: &Arc<AtomicUsize>) -> String {
//     let trimmed = cmd.trim();

//     // Khối 2.1: Lệnh `ping` -> kiểm tra Server còn sống và trả về PID của Server
//     if trimmed.eq_ignore_ascii_case("ping") {
//         return format!("PONG (tu Server PID = {})", unsafe {
//             GetCurrentProcessId()
//         });
//     }

//     // Khối 2.2: Lệnh `status` -> đọc biến đếm AtomicUsize xem có bao nhiêu Client đang nối vào
//     if trimmed.eq_ignore_ascii_case("status") {
//         let count = active_clients.load(Ordering::Relaxed);
//         return format!(
//             "Server PID = {} | Client ID cua ban = #{} | Dang ket noi = {} client(s)",
//             unsafe { GetCurrentProcessId() },
//             client_id,
//             count
//         );
//     }

//     // Khối 2.3: Lệnh `exec <cmd>` -> nhờ Server chạy lệnh hệ thống qua cmd.exe và gom stdout/stderr
//     if let Some(shell_cmd) = trimmed.strip_prefix("exec ") {
//         match Command::new("cmd.exe").args(["/C", shell_cmd]).output() {
//             Ok(out) => {
//                 let stdout = String::from_utf8_lossy(&out.stdout);
//                 let stderr = String::from_utf8_lossy(&out.stderr);
//                 let combined = format!("{}{}", stdout, stderr).trim().to_string();
//                 if combined.is_empty() {
//                     return "(Lenh chay xong, khong co output)".to_string();
//                 }
//                 return combined;
//             }
//             Err(e) => return format!("Loi thuc thi lenh: {}", e),
//         }
//     }

//     // Khối 2.4: Mặc định -> phản hồi lại nguyên văn (Echo) kèm danh sách lệnh hỗ trợ
//     format!(
//         "ECHO [Client #{}]: '{}' (Lenh ho tro: ping | status | exec <cmd> | quit)",
//         client_id, trimmed
//     )
// }

// // =========================================================================
// // HÀM 3: handle_client (Luồng worker riêng cho mỗi Client)
// // Mục đích: Xử lý trọn vòng đời giao tiếp (đọc lệnh -> chạy -> trả lời -> dọn dẹp)
// //           của MỘT Client trên một thread độc lập, không làm nghẽn Client khác.
// // Lưu ý: Phải nhận `h_pipe_raw: usize` rồi ép ngược về `HANDLE` (*mut c_void)
// //        vì Rust mặc định không cho gửi raw pointer trực tiếp qua `thread::spawn`.
// // =========================================================================
// fn handle_client(h_pipe_raw: usize, client_id: usize, active_clients: Arc<AtomicUsize>) {
//     let h_pipe = h_pipe_raw as HANDLE;

//     // Khối 3.1: Tăng biến đếm số Client đang hoạt động một cách an toàn giữa nhiều luồng
//     let current = active_clients.fetch_add(1, Ordering::Relaxed) + 1;
//     println!(
//         "[Server] (+) Client #{} da ket noi. Tong dang hoat dong: {}",
//         client_id, current
//     );

//     let mut buf = [0u8; 4096];

//     unsafe {
//         // Khối 3.2: Vòng lặp đọc gói tin từ Client -> xử lý -> gửi phản hồi
//         loop {
//             let mut bytes_read: u32 = 0;
//             let ok_read = ReadFile(
//                 h_pipe,
//                 buf.as_mut_ptr() as _,
//                 buf.len() as u32,
//                 &mut bytes_read,
//                 null_mut(),
//             );

//             // Nếu Client đóng đột ngột (ERROR_BROKEN_PIPE) hoặc không còn dữ liệu -> thoát vòng lặp
//             if ok_read == 0 || bytes_read == 0 {
//                 break;
//             }

//             let msg = String::from_utf8_lossy(&buf[..bytes_read as usize]).to_string();
//             println!("[Client #{} -> Server] {}", client_id, msg.trim());

//             // Nếu Client chủ động gửi `quit` -> gửi xác nhận, xả đệm rồi đóng phiên
//             if msg.trim().eq_ignore_ascii_case("quit") {
//                 let bye = b"Server xac nhan ngat ket noi.";
//                 let mut written: u32 = 0;
//                 WriteFile(
//                     h_pipe,
//                     bye.as_ptr() as _,
//                     bye.len() as u32,
//                     &mut written,
//                     null_mut(),
//                 );
//                 FlushFileBuffers(h_pipe);
//                 break;
//             }

//             // Gọi bộ điều phối lệnh và cắt ngắn nếu vượt quá kích thước đệm 4 KB của Pipe
//             let mut reply = handle_command(&msg, client_id, &active_clients);
//             if reply.len() > 4000 {
//                 reply.truncate(4000);
//                 reply.push_str("\n...(da cat bot)");
//             }

//             // Ghi gói phản hồi ngược về Client và ép nhân OS đẩy dữ liệu đi ngay
//             let mut written: u32 = 0;
//             WriteFile(
//                 h_pipe,
//                 reply.as_ptr() as _,
//                 reply.len() as u32,
//                 &mut written,
//                 null_mut(),
//             );
//             FlushFileBuffers(h_pipe);
//         }

//         // Khối 3.3: Ngắt kết nối phía Server và giải phóng Handle của instance Pipe này
//         DisconnectNamedPipe(h_pipe);
//         CloseHandle(h_pipe);
//     }

//     // Khối 3.4: Giảm biến đếm Client khi luồng kết thúc
//     let remaining = active_clients.fetch_sub(1, Ordering::Relaxed) - 1;
//     println!(
//         "[Server] (-) Client #{} da thoat. Con lai: {}",
//         client_id, remaining
//     );
// }

// // =========================================================================
// // HÀM 4: run_server (Vòng lặp chính của Multi-Client Server)
// // Mục đích: Liên tục nhân bản các instance Pipe mới có cùng tên `PIPE_NAME`.
// //           Hễ có 1 Client nối vào là đẩy ngay sang thread riêng (`handle_client`),
// //           rồi lập tức tạo instance tiếp theo để đón Client mới.
// // =========================================================================
// fn run_server() {
//     let pipe_w = to_wide(PIPE_NAME);
//     let active_clients = Arc::new(AtomicUsize::new(0));
//     let mut next_client_id: usize = 1;

//     println!(
//         "[Server] Multi-Client IPC Server dang lang nghe tai: {}",
//         PIPE_NAME
//     );
//     println!("[Server] Co the mo nhieu cua so Client cung luc (Bam Ctrl+C de tat Server).\n");

//     loop {
//         unsafe {
//             // Khối 4.1: Xin nhân Windows tạo 1 instance Pipe mới
//             //   - PIPE_ACCESS_DUPLEX       : 2 chiều (Server <-> Client)
//             //   - PIPE_TYPE_MESSAGE        : Truyền nhận trọn gói (giữ ranh giới từng thông điệp)
//             //   - PIPE_UNLIMITED_INSTANCES : Cho phép nhiều Client nối cùng lúc vào 1 tên Pipe
//             let h_pipe: HANDLE = CreateNamedPipeW(
//                 pipe_w.as_ptr(),
//                 PIPE_ACCESS_DUPLEX,
//                 PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT,
//                 PIPE_UNLIMITED_INSTANCES,
//                 4096,
//                 4096,
//                 0,
//                 null(),
//             );

//             if h_pipe == INVALID_HANDLE_VALUE {
//                 panic!("CreateNamedPipeW loi: {}", GetLastError());
//             }

//             // Khối 4.2: Ngủ chờ 1 Client nối vào instance vừa tạo.
//             // Nếu Client kịp nối vào trước khi dòng này chạy, Windows trả 0 + ERROR_PIPE_CONNECTED.
//             let connected =
//                 ConnectNamedPipe(h_pipe, null_mut()) != 0 || GetLastError() == ERROR_PIPE_CONNECTED;

//             // Khối 4.3: Giao quyền quản lý `h_pipe` cho luồng phụ và quay lại vòng lặp đón khách mới
//             if connected {
//                 let cid = next_client_id;
//                 next_client_id += 1;
//                 let counter = Arc::clone(&active_clients);
//                 let h_pipe_raw = h_pipe as usize;

//                 thread::spawn(move || {
//                     handle_client(h_pipe_raw, cid, counter);
//                 });
//             } else {
//                 CloseHandle(h_pipe);
//             }
//         }
//     }
// }

// // =========================================================================
// // HÀM 5: run_client (Tiến trình khách kết nối vào Named Pipe)
// // Mục đích: Mở đường ống của Server bằng `CreateFileW`, đọc lệnh từ bàn phím,
// //           gửi qua Pipe và in kết quả Server trả về.
// // =========================================================================
// fn run_client() {
//     let pipe_w = to_wide(PIPE_NAME);

//     unsafe {
//         // Khối 5.1: Chờ tối đa 3 giây xem có instance Pipe nào của Server đang sẵn sàng không
//         if WaitNamedPipeW(pipe_w.as_ptr(), 3000) == 0 {
//             panic!(
//                 "Khong tim thay Server tai {} (ma loi = {}). Hay chay `cargo run -- server` truoc!",
//                 PIPE_NAME,
//                 GetLastError()
//             );
//         }

//         // Khối 5.2: Mở kết nối tới Pipe như mở một file thông thường trên Windows
//         let h_pipe: HANDLE = CreateFileW(
//             pipe_w.as_ptr(),
//             GENERIC_READ | GENERIC_WRITE,
//             0,
//             null(),
//             OPEN_EXISTING,
//             FILE_ATTRIBUTE_NORMAL,
//             null_mut(),
//         );

//         if h_pipe == INVALID_HANDLE_VALUE {
//             panic!("CreateFileW ket noi Pipe loi: {}", GetLastError());
//         }

//         println!("[Client] Da ket noi toi {}", PIPE_NAME);
//         println!("[Client] Lenh thu: `ping` | `status` | `exec whoami` | `quit`\n");

//         // Khối 5.3: Vòng lặp đọc từng dòng từ bàn phím -> WriteFile -> ReadFile
//         let stdin = io::stdin();
//         let mut resp_buf = [0u8; 4096];

//         for line in stdin.lock().lines() {
//             let text = match line {
//                 Ok(l) => l,
//                 Err(_) => break,
//             };
//             if text.is_empty() {
//                 continue;
//             }

//             let mut written: u32 = 0;
//             if WriteFile(
//                 h_pipe,
//                 text.as_ptr() as _,
//                 text.len() as u32,
//                 &mut written,
//                 null_mut(),
//             ) == 0
//             {
//                 println!("[Client] Loi ghi du lieu: {}", GetLastError());
//                 break;
//             }

//             let mut bytes_read: u32 = 0;
//             if ReadFile(
//                 h_pipe,
//                 resp_buf.as_mut_ptr() as _,
//                 resp_buf.len() as u32,
//                 &mut bytes_read,
//                 null_mut(),
//             ) == 0
//                 || bytes_read == 0
//             {
//                 println!("[Client] Server da dong kenh.");
//                 break;
//             }

//             println!(
//                 "[Server tra loi]\n{}\n",
//                 String::from_utf8_lossy(&resp_buf[..bytes_read as usize])
//             );

//             if text.trim().eq_ignore_ascii_case("quit") {
//                 break;
//             }
//         }

//         // Khối 5.4: Đóng kết nối phía Client
//         CloseHandle(h_pipe);
//     }
// }

// // =========================================================================
// // HÀM 6: main (Điểm vào chương trình)
// // Mục đích: Đọc tham số CLI đầu tiên để quyết định chạy ở vai trò `server` hay `client`.
// // =========================================================================
// fn main() {
//     match env::args().nth(1).as_deref() {
//         Some("server") => run_server(),
//         Some("client") => run_client(),
//         _ => {
//             println!("Cach dung win-ipc:");
//             println!("  Server: cargo run -- server");
//             println!("  Client: cargo run -- client");
//         }
//     }
// }

// --- Sang Bước 3: Bảo mật kênh IPC — Xác thực danh tính tiến trình Client (GetNamedPipeClientProcessId + QueryFullProcessImageNameW), chặn kết nối từ xa (PIPE_REJECT_REMOTE_CLIENTS) và Mạo danh ngữ cảnh bảo mật (ImpersonateNamedPipeClient).

// Ở Bước 2, bất kỳ tiến trình nào trên máy (hoặc trong mạng LAN) đều có thể nối vào \\.\pipe\rust_win_ipc và gửi lệnh exec. Sang Bước 3, ta khóa chặt 3 lớp bảo mật ở tầng nhân Windows:

// Chặn kết nối qua mạng LAN (PIPE_REJECT_REMOTE_CLIENTS): Chỉ cho phép tiến trình cục bộ trên cùng máy kết nối vào Pipe.

// Xác thực danh tính Client (PID + Đường dẫn file .exe): Server hỏi thẳng nhân Windows xem PID nào đang nối vào (GetNamedPipeClientProcessId), rồi tra đường dẫn file thực thi gốc của nó (QueryFullProcessImageNameW). Nếu không phải đúng file win-ipc.exe thì đá ra ngay lập tức (chống tiến trình lạ lợi dụng kênh IPC).

// Mạo danh quyền của Client (ImpersonateNamedPipeClient / RevertToSelf): Khi Server chạy ở quyền cao (SYSTEM/Admin), trước khi thao tác file/tài nguyên thay cho Client, luồng Server sẽ tạm thời "khoác" Security Token của Client để nhân Windows kiểm tra quyền theo đúng cấp độ của Client, xong việc thì gọi RevertToSelf() trả lại quyền gốc.

// use std::env;
// use std::io::{self, BufRead};
// use std::process::Command;
// use std::ptr::{null, null_mut};
// use std::sync::atomic::{AtomicUsize, Ordering};
// use std::sync::Arc;
// use std::thread;
// use windows_sys::Win32::Foundation::{
//     CloseHandle, GetLastError, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE,
//     INVALID_HANDLE_VALUE,
// };
// use windows_sys::Win32::Security::RevertToSelf;
// use windows_sys::Win32::Storage::FileSystem::{
//     CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, OPEN_EXISTING,
//     PIPE_ACCESS_DUPLEX,
// };
// use windows_sys::Win32::System::Pipes::{
//     ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
//     ImpersonateNamedPipeClient, WaitNamedPipeW, PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS,
//     PIPE_TYPE_MESSAGE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
// };
// use windows_sys::Win32::System::Threading::{
//     GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
// };

// const PIPE_NAME: &str = r"\\.\pipe\rust_win_ipc";

// fn to_wide(s: &str) -> Vec<u16> {
//     format!("{}\0", s).encode_utf16().collect()
// }

// // =========================================================================
// // HÀM 1: inspect_client_identity (Xác thực danh tính tiến trình Client)
// // Mục đích: Hỏi nhân Windows PID thật của tiến trình vừa nối vào Pipe,
// //           sau đó tra đường dẫn đầy đủ của file .exe đang chạy PID đó.
// // Trả về : Ok((client_pid, exe_path)) nếu thành công.
// // =========================================================================
// fn inspect_client_identity(h_pipe: HANDLE) -> Result<(u32, String), u32> {
//     unsafe {
//         // Khối 1.1: Hỏi nhân OS PID của tiến trình ở đầu bên kia đường ống
//         let mut client_pid: u32 = 0;
//         if GetNamedPipeClientProcessId(h_pipe, &mut client_pid) == 0 {
//             return Err(GetLastError());
//         }

//         // Khối 1.2: Mở handle tối thiểu (PROCESS_QUERY_LIMITED_INFORMATION) để đọc đường dẫn .exe
//         let h_proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, client_pid);
//         if h_proc.is_null() {
//             return Ok((client_pid, "<Khong doc duoc duong dan>".to_string()));
//         }

//         let mut path_buf = [0u16; 1024];
//         let mut path_len: u32 = path_buf.len() as u32;
//         let ok = QueryFullProcessImageNameW(h_proc, 0, path_buf.as_mut_ptr(), &mut path_len);
//         CloseHandle(h_proc);

//         if ok != 0 {
//             let exe_path = String::from_utf16_lossy(&path_buf[..path_len as usize]);
//             Ok((client_pid, exe_path))
//         } else {
//             Ok((client_pid, "<Unknown EXE>".to_string()))
//         }
//     }
// }

// // =========================================================================
// // HÀM 2: handle_command (Bộ điều phối lệnh kèm cơ chế Impersonation)
// // =========================================================================
// fn handle_command(
//     h_pipe: HANDLE,
//     cmd: &str,
//     client_id: usize,
//     client_pid: u32,
//     active_clients: &Arc<AtomicUsize>,
// ) -> String {
//     let trimmed = cmd.trim();

//     if trimmed.eq_ignore_ascii_case("ping") {
//         return format!("PONG (Server PID = {})", unsafe { GetCurrentProcessId() });
//     }

//     if trimmed.eq_ignore_ascii_case("status") {
//         let count = active_clients.load(Ordering::Relaxed);
//         return format!(
//             "Server PID = {} | Client #{} (PID = {}) | Dang ket noi = {} client(s)",
//             unsafe { GetCurrentProcessId() },
//             client_id,
//             client_pid,
//             count
//         );
//     }

//     // Lệnh `whoami-imp`: Minh họa Server tạm khoác Token của Client bằng ImpersonateNamedPipeClient
//     if trimmed.eq_ignore_ascii_case("whoami-imp") {
//         unsafe {
//             if ImpersonateNamedPipeClient(h_pipe) == 0 {
//                 return format!(
//                     "ImpersonateNamedPipeClient that bai (loi: {})",
//                     GetLastError()
//                 );
//             }
//             // Trong khoảng thời gian này, luồng Server chạy dưới quyền bảo mật của Client
//             let result = format!(
//                 "[Impersonation OK] Luong Server da tam khoac Security Token cua Client PID = {}.",
//                 client_pid
//             );
//             // BẮT BUỘC gọi RevertToSelf() để trả luồng Server về quyền gốc ngay sau khi xong việc
//             RevertToSelf();
//             return result;
//         }
//     }

//     if let Some(shell_cmd) = trimmed.strip_prefix("exec ") {
//         match Command::new("cmd.exe").args(["/C", shell_cmd]).output() {
//             Ok(out) => {
//                 let stdout = String::from_utf8_lossy(&out.stdout);
//                 let stderr = String::from_utf8_lossy(&out.stderr);
//                 let combined = format!("{}{}", stdout, stderr).trim().to_string();
//                 if combined.is_empty() {
//                     return "(Lenh chay xong, khong co output)".to_string();
//                 }
//                 return combined;
//             }
//             Err(e) => return format!("Loi thuc thi lenh: {}", e),
//         }
//     }

//     format!(
//         "ECHO [Client #{}]: '{}' (Lenh: ping | status | whoami-imp | exec <cmd> | quit)",
//         client_id, trimmed
//     )
// }

// // =========================================================================
// // HÀM 3: handle_client (Kiểm duyệt danh tính -> Phục vụ -> Dọn dẹp)
// // =========================================================================
// fn handle_client(h_pipe_raw: usize, client_id: usize, active_clients: Arc<AtomicUsize>) {
//     let h_pipe = h_pipe_raw as HANDLE;

//     // Khối 3.1: Soi PID và file .exe của Client ngay khi vừa kết nối
//     let (client_pid, client_exe) = match inspect_client_identity(h_pipe) {
//         Ok(info) => info,
//         Err(e) => {
//             println!(
//                 "[Server] [CHAN] Khong xac minh duoc Client #{} (loi: {})",
//                 client_id, e
//             );
//             unsafe {
//                 DisconnectNamedPipe(h_pipe);
//                 CloseHandle(h_pipe);
//             }
//             return;
//         }
//     };

//     // Khối 3.2: Chính sách Whitelist — Chỉ cho phép file `win-ipc.exe` kết nối
//     // (Nếu PowerShell, Python hay tiến trình lạ tự mở `\\.\pipe\rust_win_ipc` sẽ bị từ chối!)
//     let allowed = client_exe.to_lowercase().ends_with("win-ipc.exe");
//     if !allowed {
//         println!(
//             "[Server] [TU CHOI] Tien trinh la co gang ket noi! PID = {} | EXE = {}",
//             client_pid, client_exe
//         );
//         unsafe {
//             let deny_msg = b"ACCESS DENIED: Tien trinh cua ban khong nam trong danh sach cho phep!";
//             let mut written: u32 = 0;
//             WriteFile(
//                 h_pipe,
//                 deny_msg.as_ptr() as _,
//                 deny_msg.len() as u32,
//                 &mut written,
//                 null_mut(),
//             );
//             FlushFileBuffers(h_pipe);
//             DisconnectNamedPipe(h_pipe);
//             CloseHandle(h_pipe);
//         }
//         return;
//     }

//     let current = active_clients.fetch_add(1, Ordering::Relaxed) + 1;
//     println!(
//         "[Server] (+) Chap nhan Client #{} | PID = {} | EXE = {} | Tong: {}",
//         client_id, client_pid, client_exe, current
//     );

//     let mut buf = [0u8; 4096];

//     unsafe {
//         loop {
//             let mut bytes_read: u32 = 0;
//             let ok_read = ReadFile(
//                 h_pipe,
//                 buf.as_mut_ptr() as _,
//                 buf.len() as u32,
//                 &mut bytes_read,
//                 null_mut(),
//             );

//             if ok_read == 0 || bytes_read == 0 {
//                 break;
//             }

//             let msg = String::from_utf8_lossy(&buf[..bytes_read as usize]).to_string();
//             println!(
//                 "[Client #{} (PID {}) -> Server] {}",
//                 client_id,
//                 client_pid,
//                 msg.trim()
//             );

//             if msg.trim().eq_ignore_ascii_case("quit") {
//                 let bye = b"Server xac nhan ngat ket noi.";
//                 let mut written: u32 = 0;
//                 WriteFile(
//                     h_pipe,
//                     bye.as_ptr() as _,
//                     bye.len() as u32,
//                     &mut written,
//                     null_mut(),
//                 );
//                 FlushFileBuffers(h_pipe);
//                 break;
//             }

//             let mut reply = handle_command(h_pipe, &msg, client_id, client_pid, &active_clients);
//             if reply.len() > 4000 {
//                 reply.truncate(4000);
//                 reply.push_str("\n...(da cat bot)");
//             }

//             let mut written: u32 = 0;
//             WriteFile(
//                 h_pipe,
//                 reply.as_ptr() as _,
//                 reply.len() as u32,
//                 &mut written,
//                 null_mut(),
//             );
//             FlushFileBuffers(h_pipe);
//         }

//         DisconnectNamedPipe(h_pipe);
//         CloseHandle(h_pipe);
//     }

//     let remaining = active_clients.fetch_sub(1, Ordering::Relaxed) - 1;
//     println!(
//         "[Server] (-) Client #{} (PID {}) da thoat. Con lai: {}",
//         client_id, client_pid, remaining
//     );
// }

// // =========================================================================
// // HÀM 4: run_server (Multi-Client Server + Chặn kết nối từ xa qua mạng)
// // =========================================================================
// fn run_server() {
//     let pipe_w = to_wide(PIPE_NAME);
//     let active_clients = Arc::new(AtomicUsize::new(0));
//     let mut next_client_id: usize = 1;

//     println!(
//         "[Server] Secure IPC Server dang lang nghe tai: {}",
//         PIPE_NAME
//     );
//     println!("[Server] Chinh sach: Chi chap nhan Local + Whitelist `win-ipc.exe`.\n");

//     loop {
//         unsafe {
//             // Thêm cờ PIPE_REJECT_REMOTE_CLIENTS để chặn hoàn toàn kết nối từ máy khác trong LAN
//             let h_pipe: HANDLE = CreateNamedPipeW(
//                 pipe_w.as_ptr(),
//                 PIPE_ACCESS_DUPLEX,
//                 PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
//                 PIPE_UNLIMITED_INSTANCES,
//                 4096,
//                 4096,
//                 0,
//                 null(),
//             );

//             if h_pipe == INVALID_HANDLE_VALUE {
//                 panic!("CreateNamedPipeW loi: {}", GetLastError());
//             }

//             let connected =
//                 ConnectNamedPipe(h_pipe, null_mut()) != 0 || GetLastError() == ERROR_PIPE_CONNECTED;

//             if connected {
//                 let cid = next_client_id;
//                 next_client_id += 1;
//                 let counter = Arc::clone(&active_clients);
//                 let h_pipe_raw = h_pipe as usize;

//                 thread::spawn(move || {
//                     handle_client(h_pipe_raw, cid, counter);
//                 });
//             } else {
//                 CloseHandle(h_pipe);
//             }
//         }
//     }
// }

// // =========================================================================
// // HÀM 5: run_client
// // =========================================================================
// fn run_client() {
//     let pipe_w = to_wide(PIPE_NAME);

//     unsafe {
//         if WaitNamedPipeW(pipe_w.as_ptr(), 3000) == 0 {
//             panic!(
//                 "Khong tim thay Server tai {} (loi = {}). Hay chay `cargo run -- server` truoc!",
//                 PIPE_NAME,
//                 GetLastError()
//             );
//         }

//         let h_pipe: HANDLE = CreateFileW(
//             pipe_w.as_ptr(),
//             GENERIC_READ | GENERIC_WRITE,
//             0,
//             null(),
//             OPEN_EXISTING,
//             FILE_ATTRIBUTE_NORMAL,
//             null_mut(),
//         );

//         if h_pipe == INVALID_HANDLE_VALUE {
//             panic!("CreateFileW ket noi Pipe loi: {}", GetLastError());
//         }

//         println!("[Client] Da ket noi toi {}", PIPE_NAME);
//         println!("[Client] Lenh thu: `ping` | `status` | `whoami-imp` | `exec whoami` | `quit`\n");

//         let stdin = io::stdin();
//         let mut resp_buf = [0u8; 4096];

//         for line in stdin.lock().lines() {
//             let text = match line {
//                 Ok(l) => l,
//                 Err(_) => break,
//             };
//             if text.is_empty() {
//                 continue;
//             }

//             let mut written: u32 = 0;
//             if WriteFile(
//                 h_pipe,
//                 text.as_ptr() as _,
//                 text.len() as u32,
//                 &mut written,
//                 null_mut(),
//             ) == 0
//             {
//                 println!("[Client] Loi ghi du lieu: {}", GetLastError());
//                 break;
//             }

//             let mut bytes_read: u32 = 0;
//             if ReadFile(
//                 h_pipe,
//                 resp_buf.as_mut_ptr() as _,
//                 resp_buf.len() as u32,
//                 &mut bytes_read,
//                 null_mut(),
//             ) == 0
//                 || bytes_read == 0
//             {
//                 println!("[Client] Server da dong kenh.");
//                 break;
//             }

//             println!(
//                 "[Server tra loi]\n{}\n",
//                 String::from_utf8_lossy(&resp_buf[..bytes_read as usize])
//             );

//             if text.trim().eq_ignore_ascii_case("quit") {
//                 break;
//             }
//         }

//         CloseHandle(h_pipe);
//     }
// }

// fn main() {
//     match env::args().nth(1).as_deref() {
//         Some("server") => run_server(),
//         Some("client") => run_client(),
//         _ => {
//             println!("Cach dung win-ipc:");
//             println!("  Server: cargo run -- server");
//             println!("  Client: cargo run -- client");
//         }
//     }
// }

// // 2 bài test kiểm chứng lớp bảo mật ở Bước 3:Test tiến trình hợp lệ (win-ipc.exe) + Impersonation:Cửa sổ 1: cargo run -- serverCửa sổ 2: cargo run -- client $\rightarrow$ gõ whoami-imp và status.Bên Server sẽ in rõ PID và đường dẫn ...\target\debug\win-ipc.exe được chấp nhận.Test tiến trình lạ bị đá ra ngay lập tức:Mở một cửa sổ PowerShell khác và thử dùng chính powershell.exe chọc vào Pipe của Server:PowerShell$pipe = New-Object System.IO.Pipes.NamedPipeClientStream(".", "rust_win_ipc", [System.IO.Pipes.PipeDirection]::InOut)
// // $pipe.Connect(2000)
// // $reader = New-Object System.IO.StreamReader($pipe)
// // $reader.ReadToEnd()
// // $pipe.Close()
// // Server lập tức phát hiện kẻ kết nối là C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe, in [TU CHOI] và trả về ACCESS DENIED rồi cắt kết nối!

// --- Sang Bước 4 (Bước cuối của win-ipc): Tích hợp Windows Service Control Manager (SCM) để biến win-ipc.exe thành một Windows Service chạy ngầm thật sự (tương đương systemd bên Linux).
// Cơ chế giao tiếp giữa win-ipc.exe và SCM:
// Khi bạn chạy sc start RustWinIpc, Windows không chạy main() theo kiểu console thông thường mà yêu cầu tiến trình phải thực hiện đúng 3 bước bắt tay với SCM:

// main() gọi StartServiceCtrlDispatcherW để đăng ký hàm điểm vào service_main.
// service_main() gọi RegisterServiceCtrlHandlerExW để đăng ký hàm lắng nghe tín hiệu điều khiển (STOP / SHUTDOWN), rồi báo trạng thái SERVICE_RUNNING qua SetServiceStatus.
// Khi bạn gõ sc stop, SCM gọi hàm handler $\rightarrow$ bật cờ STOP_FLAG và tự mở một kết nối mồi vào Pipe để đánh thức ConnectNamedPipe đang ngủ $\rightarrow$ luồng Server thoát vòng lặp gọn gàng và báo SERVICE_STOPPED.

use std::env;
use std::ffi::c_void;
use std::io::{self, BufRead};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE,
    INVALID_HANDLE_VALUE, NO_ERROR,
};
use windows_sys::Win32::Security::RevertToSelf;
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    ImpersonateNamedPipeClient, WaitNamedPipeW, PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_MESSAGE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows_sys::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW,
    SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_CONTROL_INTERROGATE,
    SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING,
    SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_STOP_PENDING,
    SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};

const PIPE_NAME: &str = r"\\.\pipe\rust_win_ipc";
const SERVICE_NAME: &str = "RustWinIpc";

// Cờ toàn cục báo hiệu dừng Server khi SCM gửi lệnh STOP
static STOP_FLAG: AtomicBool = AtomicBool::new(false);
// Lưu handle trạng thái Service để cập nhật ngược lên SCM
static SERVICE_STATUS_H: AtomicUsize = AtomicUsize::new(0);

fn to_wide(s: &str) -> Vec<u16> {
    format!("{}\0", s).encode_utf16().collect()
}

// =========================================================================
// KHỐI 1: XÁC THỰC CLIENT & XỬ LÝ LỆNH IPC (GIỮ NGUYÊN TỪ BƯỚC 3)
// =========================================================================
fn inspect_client_identity(h_pipe: HANDLE) -> Result<(u32, String), u32> {
    unsafe {
        let mut client_pid: u32 = 0;
        if GetNamedPipeClientProcessId(h_pipe, &mut client_pid) == 0 {
            return Err(GetLastError());
        }

        let h_proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, client_pid);
        if h_proc.is_null() {
            return Ok((client_pid, "<Khong doc duoc duong dan>".to_string()));
        }

        let mut path_buf = [0u16; 1024];
        let mut path_len: u32 = path_buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h_proc, 0, path_buf.as_mut_ptr(), &mut path_len);
        CloseHandle(h_proc);

        if ok != 0 {
            Ok((
                client_pid,
                String::from_utf16_lossy(&path_buf[..path_len as usize]),
            ))
        } else {
            Ok((client_pid, "<Unknown EXE>".to_string()))
        }
    }
}

fn handle_command(
    h_pipe: HANDLE,
    cmd: &str,
    client_id: usize,
    client_pid: u32,
    active_clients: &Arc<AtomicUsize>,
) -> String {
    let trimmed = cmd.trim();

    if trimmed.eq_ignore_ascii_case("ping") {
        return format!("PONG (Server/Service PID = {})", unsafe {
            GetCurrentProcessId()
        });
    }

    if trimmed.eq_ignore_ascii_case("status") {
        let count = active_clients.load(Ordering::Relaxed);
        return format!(
            "Server PID = {} | Client #{} (PID = {}) | Dang ket noi = {} client(s)",
            unsafe { GetCurrentProcessId() },
            client_id,
            client_pid,
            count
        );
    }

    if trimmed.eq_ignore_ascii_case("whoami-imp") {
        unsafe {
            if ImpersonateNamedPipeClient(h_pipe) == 0 {
                return format!(
                    "ImpersonateNamedPipeClient that bai (loi: {})",
                    GetLastError()
                );
            }
            let result = format!(
                "[Impersonation OK] Luong Service da tam khoac Token cua Client PID = {}.",
                client_pid
            );
            RevertToSelf();
            return result;
        }
    }

    if let Some(shell_cmd) = trimmed.strip_prefix("exec ") {
        match Command::new("cmd.exe").args(["/C", shell_cmd]).output() {
            Ok(out) => {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let stderr = String::from_utf8_lossy(&out.stderr);
                let combined = format!("{}{}", stdout, stderr).trim().to_string();
                if combined.is_empty() {
                    return "(Lenh chay xong, khong co output)".to_string();
                }
                return combined;
            }
            Err(e) => return format!("Loi thuc thi lenh: {}", e),
        }
    }

    format!(
        "ECHO [Client #{}]: '{}' (Lenh: ping | status | whoami-imp | exec <cmd> | quit)",
        client_id, trimmed
    )
}

fn handle_client(h_pipe_raw: usize, client_id: usize, active_clients: Arc<AtomicUsize>) {
    let h_pipe = h_pipe_raw as HANDLE;

    let (client_pid, client_exe) = match inspect_client_identity(h_pipe) {
        Ok(info) => info,
        Err(_) => {
            unsafe {
                DisconnectNamedPipe(h_pipe);
                CloseHandle(h_pipe);
            }
            return;
        }
    };

    if !client_exe.to_lowercase().ends_with("win-ipc.exe") {
        unsafe {
            let deny = b"ACCESS DENIED: Tien trinh khong nam trong Whitelist!";
            let mut written: u32 = 0;
            WriteFile(
                h_pipe,
                deny.as_ptr() as _,
                deny.len() as u32,
                &mut written,
                null_mut(),
            );
            FlushFileBuffers(h_pipe);
            DisconnectNamedPipe(h_pipe);
            CloseHandle(h_pipe);
        }
        return;
    }

    active_clients.fetch_add(1, Ordering::Relaxed);
    let mut buf = [0u8; 4096];

    unsafe {
        while !STOP_FLAG.load(Ordering::Relaxed) {
            let mut bytes_read: u32 = 0;
            let ok_read = ReadFile(
                h_pipe,
                buf.as_mut_ptr() as _,
                buf.len() as u32,
                &mut bytes_read,
                null_mut(),
            );
            if ok_read == 0 || bytes_read == 0 {
                break;
            }

            let msg = String::from_utf8_lossy(&buf[..bytes_read as usize]).to_string();
            if msg.trim().eq_ignore_ascii_case("quit") {
                let bye = b"Server xac nhan ngat ket noi.";
                let mut written: u32 = 0;
                WriteFile(
                    h_pipe,
                    bye.as_ptr() as _,
                    bye.len() as u32,
                    &mut written,
                    null_mut(),
                );
                FlushFileBuffers(h_pipe);
                break;
            }

            let mut reply = handle_command(h_pipe, &msg, client_id, client_pid, &active_clients);
            if reply.len() > 4000 {
                reply.truncate(4000);
                reply.push_str("\n...(da cat bot)");
            }

            let mut written: u32 = 0;
            WriteFile(
                h_pipe,
                reply.as_ptr() as _,
                reply.len() as u32,
                &mut written,
                null_mut(),
            );
            FlushFileBuffers(h_pipe);
        }

        DisconnectNamedPipe(h_pipe);
        CloseHandle(h_pipe);
    }

    active_clients.fetch_sub(1, Ordering::Relaxed);
}

// =========================================================================
// KHỐI 2: VÒNG LẶP PIPE SERVER (DÙNG CHUNG CHO CẢ CONSOLE & WINDOWS SERVICE)
// =========================================================================
fn run_pipe_server_loop() {
    let pipe_w = to_wide(PIPE_NAME);
    let active_clients = Arc::new(AtomicUsize::new(0));
    let mut next_client_id: usize = 1;

    while !STOP_FLAG.load(Ordering::Relaxed) {
        unsafe {
            let h_pipe: HANDLE = CreateNamedPipeW(
                pipe_w.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                4096,
                4096,
                0,
                null(),
            );
            if h_pipe == INVALID_HANDLE_VALUE {
                break;
            }

            let connected =
                ConnectNamedPipe(h_pipe, null_mut()) != 0 || GetLastError() == ERROR_PIPE_CONNECTED;

            // Nếu vừa được đánh thức bởi tín hiệu STOP từ SCM -> đóng handle và thoát ngay
            if STOP_FLAG.load(Ordering::Relaxed) {
                DisconnectNamedPipe(h_pipe);
                CloseHandle(h_pipe);
                break;
            }

            if connected {
                let cid = next_client_id;
                next_client_id += 1;
                let counter = Arc::clone(&active_clients);
                let h_pipe_raw = h_pipe as usize;

                thread::spawn(move || {
                    handle_client(h_pipe_raw, cid, counter);
                });
            } else {
                CloseHandle(h_pipe);
            }
        }
    }
}

// =========================================================================
// KHỐI 3: TÍCH HỢP WINDOWS SERVICE CONTROL MANAGER (SCM)
// =========================================================================

// Hàm phụ trợ báo cáo trạng thái hiện tại của Service lên SCM
fn report_service_status(current_state: u32, exit_code: u32, wait_hint: u32) {
    let raw_handle = SERVICE_STATUS_H.load(Ordering::SeqCst);
    if raw_handle == 0 {
        return;
    }

    let controls_accepted = if current_state == SERVICE_RUNNING {
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
    } else {
        0
    };

    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: current_state,
        dwControlsAccepted: controls_accepted,
        dwWin32ExitCode: exit_code,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: wait_hint,
    };

    unsafe {
        SetServiceStatus(raw_handle as SERVICE_STATUS_HANDLE, &status);
    }
}

// Đánh thức `ConnectNamedPipe` đang block bằng cách mở một kết nối mồi rồi đóng ngay
fn wake_up_pipe_server() {
    let pipe_w = to_wide(PIPE_NAME);
    unsafe {
        let h = CreateFileW(
            pipe_w.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        );
        if h != INVALID_HANDLE_VALUE {
            CloseHandle(h);
        }
    }
}

// Hàm callback nhận lệnh điều khiển từ SCM (`sc stop`, tắt máy Windows...)
unsafe extern "system" fn service_ctrl_handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            report_service_status(SERVICE_STOP_PENDING, NO_ERROR, 3000);
            STOP_FLAG.store(true, Ordering::SeqCst);
            wake_up_pipe_server();
            NO_ERROR
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR,
        _ => NO_ERROR,
    }
}

// Điểm vào chính của Service do SCM gọi sau `StartServiceCtrlDispatcherW`
unsafe extern "system" fn service_main(_argc: u32, _argv: *mut *mut u16) {
    let svc_name_w = to_wide(SERVICE_NAME);

    let status_handle = unsafe {
        RegisterServiceCtrlHandlerExW(svc_name_w.as_ptr(), Some(service_ctrl_handler), null_mut())
    };
    if status_handle.is_null() {
        return;
    }

    SERVICE_STATUS_H.store(status_handle as usize, Ordering::SeqCst);

    // 1. Báo SCM đang khởi động -> 2. Báo đã chạy -> 3. Chạy vòng lặp Pipe Server
    report_service_status(SERVICE_START_PENDING, NO_ERROR, 3000);
    report_service_status(SERVICE_RUNNING, NO_ERROR, 0);

    run_pipe_server_loop();

    // 4. Báo SCM đã dừng hoàn toàn
    report_service_status(SERVICE_STOPPED, NO_ERROR, 0);
}

fn run_as_windows_service() {
    let mut svc_name_w = to_wide(SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: svc_name_w.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        // Phần tử kết thúc bảng bắt buộc phải là NULL
        SERVICE_TABLE_ENTRYW {
            lpServiceName: null_mut(),
            lpServiceProc: None,
        },
    ];

    unsafe {
        if StartServiceCtrlDispatcherW(table.as_ptr()) == 0 {
            eprintln!(
                "Loi StartServiceCtrlDispatcherW ({}). Che do `service` chi duoc khoi chay boi Windows SCM (qua `sc start`).",
                GetLastError()
            );
        }
    }
}

// =========================================================================
// KHỐI 4: CLIENT & MAIN
// =========================================================================
fn run_client() {
    let pipe_w = to_wide(PIPE_NAME);

    unsafe {
        if WaitNamedPipeW(pipe_w.as_ptr(), 3000) == 0 {
            panic!(
                "Khong tim thay Server/Service tai {} (loi = {}).",
                PIPE_NAME,
                GetLastError()
            );
        }

        let h_pipe: HANDLE = CreateFileW(
            pipe_w.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        );
        if h_pipe == INVALID_HANDLE_VALUE {
            panic!("CreateFileW ket noi Pipe loi: {}", GetLastError());
        }

        println!("[Client] Da ket noi toi {}", PIPE_NAME);
        println!("[Client] Lenh thu: `ping` | `status` | `whoami-imp` | `exec whoami` | `quit`\n");

        let stdin = io::stdin();
        let mut resp_buf = [0u8; 4096];

        for line in stdin.lock().lines() {
            let text = match line {
                Ok(l) => l,
                Err(_) => break,
            };
            if text.is_empty() {
                continue;
            }

            let mut written: u32 = 0;
            if WriteFile(
                h_pipe,
                text.as_ptr() as _,
                text.len() as u32,
                &mut written,
                null_mut(),
            ) == 0
            {
                println!("[Client] Loi ghi du lieu: {}", GetLastError());
                break;
            }

            let mut bytes_read: u32 = 0;
            if ReadFile(
                h_pipe,
                resp_buf.as_mut_ptr() as _,
                resp_buf.len() as u32,
                &mut bytes_read,
                null_mut(),
            ) == 0
                || bytes_read == 0
            {
                println!("[Client] Server da dong kenh.");
                break;
            }

            println!(
                "[Server tra loi]\n{}\n",
                String::from_utf8_lossy(&resp_buf[..bytes_read as usize])
            );

            if text.trim().eq_ignore_ascii_case("quit") {
                break;
            }
        }

        CloseHandle(h_pipe);
    }
}

fn main() {
    match env::args().nth(1).as_deref() {
        Some("server") => {
            println!(
                "[Console Server] Dang lang nghe tai {} (Ctrl+C de tat)...",
                PIPE_NAME
            );
            run_pipe_server_loop();
        }
        Some("service") => run_as_windows_service(),
        Some("client") => run_client(),
        _ => {
            println!("Cach dung win-ipc:");
            println!("  Console Server : win-ipc.exe server");
            println!("  Windows Service: win-ipc.exe service (chay qua sc.exe)");
            println!("  Client         : win-ipc.exe client");
        }
    }
}

// Cài đặt & Chạy thử như một Windows Service thật (cần PowerShell Run as Administrator)
// Build bản Release:

// PowerShell

// cargo build --release
// Đăng ký Service với Windows SCM (lưu ý có dấu cách sau binPath=):

// PowerShell

// sc.exe create RustWinIpc binPath= "D:\A_Self_Proj\learn_os\proj_Rust\proj2\win-ipc\target\release\win-ipc.exe service" start= demand
// (Thay đường dẫn trên nếu thư mục win-ipc của bạn nằm chỗ khác).

// Khởi động Service chạy ngầm:

// PowerShell

// sc.exe start RustWinIpc
// sc.exe query RustWinIpc
// Thấy STATE : 4 RUNNING là Service đã chạy ngầm hoàn chỉnh dưới quyền NT AUTHORITY\SYSTEM.

// Dùng Client nói chuyện với Service đang chạy ngầm:

// PowerShell

// .\target\release\win-ipc.exe client
// Thử gõ exec whoami — bạn sẽ thấy kết quả trả về là nt authority\system (quyền cao nhất của Windows), dù không có bất kỳ cửa sổ Server nào đang mở!

// Dừng & Gỡ bỏ Service sạch sẽ sau khi test xong:

// PowerShell

// sc.exe stop RustWinIpc
// sc.exe delete RustWinIpc
// Hoàn thành bước này là bạn đã nắm trọn bộ 4 trụ cột lập trình hệ thống Windows bằng Rust (win-pty, win-sandbox, nt-spy, win-ipc). Bạn test thử sc.exe xem Service lên RUNNING chưa nhé!
