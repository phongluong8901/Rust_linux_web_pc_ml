// // Bước 1: Giám sát thư mục thời gian thực (ReadDirectoryChangesW)

// use std::env; //Đọc tham số dòng lệnh để lấy đường dẫn thư mục cần giám sát (ví dụ cargo run -- C:\Temp).
// use std::ffi::c_void; //Kiểu con trỏ vô hướng (void* của C) để truyền bộ đệm vào API Win32.
// use std::ptr::{null, null_mut}; //Tạo con trỏ NULL chỉ-đọc và có-thể-ghi cho các tham số tùy chọn.
// use std::slice; //Dùng slice::from_raw_parts để biến con trỏ thô UTF-16 từ nhân Windows thành lát cắt (&[u16]) an toàn trong Rust.
// use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
// //HANDLE, CloseHandle, GetLastError: Tay cầm đối tượng nhân OS, hàm đóng handle và hàm lấy mã lỗi gần nhất.
// //INVALID_HANDLE_VALUE: Giá trị -1 báo lỗi của CreateFileW.
// use windows_sys::Win32::Storage::FileSystem::{
//     CreateFileW, ReadDirectoryChangesW, FILE_ACTION_ADDED, FILE_ACTION_MODIFIED,
//     FILE_ACTION_REMOVED, FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME,
//     FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME,
//     FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
//     FILE_NOTIFY_INFORMATION, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
// };
// //CreateFileW: Mở Handle trỏ tới thư mục.
// //ReadDirectoryChangesW: Hàm nhân Windows lắng nghe mọi thay đổi trong thư mục.
// //FILE_ACTION_*: Các mã hành động trả về (Tạo mới, Xóa, Sửa, Đổi tên cũ/mới).
// //FILE_FLAG_BACKUP_SEMANTICS: Cờ bắt buộc để CreateFileW chịu mở thư mục (nếu thiếu, Windows báo lỗi vì mặc định nó chỉ mở file).
// //FILE_LIST_DIRECTORY: Quyền đọc danh sách và theo dõi sự kiện bên trong thư mục.
// //FILE_NOTIFY_CHANGE_*: Các bộ lọc sự kiện muốn bắt (tên file, tên thư mục, kích thước, thời gian ghi cuối).
// //FILE_NOTIFY_INFORMATION: Struct C nhân Windows dùng để đóng gói từng sự kiện thay đổi.
// //FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE: Cho phép các ứng dụng khác vẫn đọc, sửa, xóa file trong thư mục đó bình thường trong khi win-watch đang đứng rình.
// //OPEN_EXISTING: Chỉ mở thư mục đã tồn tại sẵn trên đĩa.

// //Đổi chuỗi UTF-8 sang UTF-16 có ký tự kết thúc \0 cho hàm Win32 đuôi W.
// fn to_wide(s: &str) -> Vec<u16> {
//     format!("{}\0", s).encode_utf16().collect()
// }

// // Dịch mã hành động từ nhân Windows sang nhãn dễ đọc
// //Dùng match dịch mã số nguyên u32 (như FILE_ACTION_ADDED = 1) sang chuỗi tiếng Việt dễ đọc khi in log.
// fn action_name(action: u32) -> &'static str {
//     match action {
//         FILE_ACTION_ADDED => "TAO MOI (ADDED)   ",
//         FILE_ACTION_REMOVED => "DA XOA  (REMOVED) ",
//         FILE_ACTION_MODIFIED => "DA SUA  (MODIFIED)",
//         FILE_ACTION_RENAMED_OLD_NAME => "DOI TEN (TEN CU)  ",
//         FILE_ACTION_RENAMED_NEW_NAME => "DOI TEN (TEN MOI) ",
//         _ => "KHAC              ",
//     }
// }

// // =========================================================================
// // KHỐI 1: MỞ HANDLE THƯ MỤC & VÒNG LẶP ĐỌC SỰ KIỆN TỪ NHÂN WINDOWS
// // =========================================================================
// fn watch_directory(dir_path: &str) {
//     let dir_w = to_wide(dir_path); //Chuyển đường dẫn thư mục sang UTF-16.

//     unsafe {
//         // 1. Mở thư mục bằng CreateFileW.
//         //    BẮT BUỘC phải có cờ FILE_FLAG_BACKUP_SEMANTICS, nếu không Windows
//         //    sẽ từ chối mở Handle cho một thư mục (chỉ cho mở file thường).
//         //Xin nhân Windows cấp tay cầm h_dir trỏ tới thư mục mục tiêu, bật đủ 3 cờ chia sẻ (READ | WRITE | DELETE) để không khóa thư mục của người dùng, và bật FILE_FLAG_BACKUP_SEMANTICS để mở được thư mục.
//         let h_dir: HANDLE = CreateFileW(
//             dir_w.as_ptr(),
//             FILE_LIST_DIRECTORY,
//             FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
//             null(),
//             OPEN_EXISTING,
//             FILE_FLAG_BACKUP_SEMANTICS,
//             null_mut(),
//         );

//         //Dừng chương trình kèm mã lỗi Win32 nếu đường dẫn không tồn tại hoặc không có quyền mở.
//         if h_dir == INVALID_HANDLE_VALUE {
//             panic!(
//                 "Khong mo duoc thu muc '{}' (ma loi Win32 = {}).",
//                 dir_path,
//                 GetLastError()
//             );
//         }

//         println!(
//             "[win-watch] Dang giam sat thu muc (bao gom thu muc con): {}",
//             dir_path
//         );
//         println!("[win-watch] Hay thu tao / sua / doi ten / xoa file trong thu muc nay (Ctrl+C de dung)...\n");

//         // Bộ đệm 64 KB căn chỉnh theo 4 byte (u32) để Windows đổ chuỗi struct FILE_NOTIFY_INFORMATION vào
//         //Cấp phát bộ đệm 64 KB (16,384 * 4 byte). Dùng Vec<u32> thay vì Vec<u8> để ép địa chỉ bộ nhớ luôn chia hết cho 4 (DWORD-aligned) — yêu cầu bắt buộc của ReadDirectoryChangesW.
//         let mut buffer = vec![0u32; 16 * 1024];
//         // Gộp 4 cờ lọc bằng phép | để bắt mọi thao tác đổi tên/tạo/xóa file, tạo/xóa thư mục con, thay đổi dung lượng và ghi nội dung mới.
//         let notify_filter = FILE_NOTIFY_CHANGE_FILE_NAME
//             | FILE_NOTIFY_CHANGE_DIR_NAME
//             | FILE_NOTIFY_CHANGE_SIZE
//             | FILE_NOTIFY_CHANGE_LAST_WRITE;

//         //Vòng lặp vô tận đứng nghe sự kiện cho tới khi người dùng bấm Ctrl+C.
//         loop {
//             let mut bytes_returned: u32 = 0; //Biến nhận tổng số byte dữ liệu mà nhân Windows thực sự ghi vào buffer.

//             // 2. Ngủ chờ cho tới khi có bất kỳ thay đổi nào trong cây thư mục
//             //Tham số 2 & 3: Con trỏ và tổng kích thước bộ đệm tính bằng byte (len * 4).
//             //Tham số 4 (1 = TRUE): Theo dõi đệ quy cả toàn bộ thư mục con bên trong.
//             //Tham số 7 & 8 (null_mut(), None): Chế độ đồng bộ (chưa dùng OVERLAPPED / IOCP — sẽ nâng cấp ở Bước 2).
//             let ok = ReadDirectoryChangesW(
//                 h_dir,
//                 buffer.as_mut_ptr() as *mut c_void,
//                 (buffer.len() * 4) as u32,
//                 1, // TRUE: theo dõi cả toàn bộ thư mục con (recursive)
//                 notify_filter,
//                 &mut bytes_returned,
//                 null_mut(),
//                 None,
//             );

//             //Nếu hàm thất bại (ví dụ thư mục đang theo dõi bị xóa mất) thì in lỗi và thoát vòng lặp.
//             if ok == 0 {
//                 eprintln!("[win-watch] ReadDirectoryChangesW loi: {}", GetLastError());
//                 break;
//             }
//             //Nếu không có byte nào trả về (tràn buffer hoặc sự kiện rỗng) thì quay lại chờ đợt mới.
//             if bytes_returned == 0 {
//                 continue;
//             }

//             // 3. Duyệt danh sách liên kết (Linked List) các struct FILE_NOTIFY_INFORMATION trong buffer
//             let mut offset: usize = 0;
//             //Ép con trỏ đầu mảng u32 sang con trỏ byte (*const u8) để cộng dịch chuyển offset chính xác theo từng byte.
//             let raw_bytes = buffer.as_ptr() as *const u8;

//             //Vòng lặp trong dùng để bóc tách từng struct FILE_NOTIFY_INFORMATION nối đuôi nhau trong cùng 1 lần trả về:
//             loop {
//                 //Dịch con trỏ tới vị trí offset và đọc vùng nhớ đó dưới dạng tham chiếu tới struct FILE_NOTIFY_INFORMATION.
//                 let info = &*(raw_bytes.add(offset) as *const FILE_NOTIFY_INFORMATION);

//                 // FileNameLength tính bằng BYTE, mỗi ký tự UTF-16 chiếm 2 byte -> chia 2 để ra số phần tử u16
//                 let name_len_u16 = (info.FileNameLength as usize) / 2;
//                 let name_slice = slice::from_raw_parts(info.FileName.as_ptr(), name_len_u16); //Tạo lát cắt &[u16] từ mảng tên file linh hoạt nằm ở cuối struct.
//                 let rel_path = String::from_utf16_lossy(name_slice); //Chuyển tên file tương đối (so với thư mục đang theo dõi) sang String UTF-8.

//                 println!("[{}] {}", action_name(info.Action), rel_path);

//                 // NextEntryOffset == 0 nghĩa là đã hết bản ghi trong đợt sự kiện này
//                 if info.NextEntryOffset == 0 {
//                     break;
//                 }
//                 //Cộng khoảng cách byte để nhảy sang đầu struct FILE_NOTIFY_INFORMATION kế tiếp.
//                 offset += info.NextEntryOffset as usize;
//             }
//         }

//         //Đóng tay cầm thư mục khi thoát vòng lặp ngoài.
//         CloseHandle(h_dir);
//     }
// }

// fn main() {
//     // Mặc định theo dõi thư mục hiện tại nếu không truyền đường dẫn
//     let target_dir = env::args().nth(1).unwrap_or_else(|| ".".to_string());
//     watch_directory(&target_dir); //Kích hoạt vòng lặp giám sát.
// }

// // 3 chi tiết hệ thống cần nắm ở Bước 1:
// // FILE_FLAG_BACKUP_SEMANTICS: Trên Windows, CreateFileW mặc định chỉ mở file. Khi truyền cờ này, nhân NT cho phép mở Handle trỏ tới một thư mục để đăng ký nhận sự kiện thay đổi.

// // Cấu trúc mảng động FILE_NOTIFY_INFORMATION: Một lần ReadDirectoryChangesW trả về có thể gom nhiều sự kiện xảy ra cùng lúc (ví dụ đổi tên 1 file luôn đi theo cặp RENAMED_OLD_NAME + RENAMED_NEW_NAME). Các struct này có độ dài thay đổi tùy theo độ dài tên file, nên ta phải nhảy con trỏ theo offset += info.NextEntryOffset cho tới khi gặp 0.

// // Căn chỉnh bộ đệm (vec![0u32; ...]): Windows yêu cầu bộ đệm truyền vào ReadDirectoryChangesW phải căn chỉnh theo bội số 4 byte (DWORD-aligned). Dùng Vec<u32> thay vì Vec<u8> đảm bảo trình biên dịch Rust luôn cấp phát đúng chuẩn căn chỉnh này.

// // Chạy thử Bước 1:
// // Khởi chạy win-watch theo dõi thư mục hiện tại (hoặc bất kỳ thư mục nào như D:\A_Self_Proj\learn_os):

// // PowerShell

// // cargo run -- .
// // Mở File Explorer hoặc cửa sổ PowerShell thứ hai, thử tạo 1 file test.txt, sửa nội dung, đổi tên sang test2.txt rồi xóa đi — bạn sẽ thấy mọi thao tác hiện lên tức thì theo thời gian thực.

// --- Sang Bước 2: Overlapped Async I/O + I/O Completion Ports (IOCP) — nâng cấp win-watch để 1 luồng duy nhất giám sát đồng thời nhiều thư mục mà không bị block.
// Ở Bước 1, mỗi lần gọi ReadDirectoryChangesW sẽ đóng băng luồng hiện tại, nên muốn theo dõi 10 thư mục phải tạo 10 thread. Với IOCP (kiến trúc I/O bất đồng bộ lõi của Windows, tương đương epoll/io_uring bên Linux):

// Tạo 1 hàng đợi trung tâm (Completion Port) bằng CreateIoCompletionPort.

// Mở từng thư mục với cờ FILE_FLAG_OVERLAPPED, gắn Handle của nó vào hàng đợi kèm một mã định danh (CompletionKey = chỉ số thư mục), rồi bắn yêu cầu ReadDirectoryChangesW không đồng bộ (trả về ngay lập tức).

// Luồng chính chỉ đứng chờ ở 1 điểm duy nhất: GetQueuedCompletionStatus. Hễ bất kỳ thư mục nào có biến động, nhân Windows tự đẩy thông báo vào hàng đợi, đánh thức luồng chính xử lý rồi bắn lại yêu cầu theo dõi tiếp.

// use std::env;
// use std::ffi::c_void;
// use std::mem::zeroed;
// use std::ptr::{null, null_mut};
// use std::slice;
// use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
// use windows_sys::Win32::Storage::FileSystem::{
//     CreateFileW, ReadDirectoryChangesW, FILE_ACTION_ADDED, FILE_ACTION_MODIFIED,
//     FILE_ACTION_REMOVED, FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME,
//     FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
//     FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
//     FILE_NOTIFY_CHANGE_SIZE, FILE_NOTIFY_INFORMATION, FILE_SHARE_DELETE, FILE_SHARE_READ,
//     FILE_SHARE_WRITE, OPEN_EXISTING,
// };
// use windows_sys::Win32::System::Threading::INFINITE;
// use windows_sys::Win32::System::IO::{
//     CreateIoCompletionPort, GetQueuedCompletionStatus, OVERLAPPED,
// };

// const NOTIFY_FILTER: u32 = FILE_NOTIFY_CHANGE_FILE_NAME
//     | FILE_NOTIFY_CHANGE_DIR_NAME
//     | FILE_NOTIFY_CHANGE_SIZE
//     | FILE_NOTIFY_CHANGE_LAST_WRITE;

// fn to_wide(s: &str) -> Vec<u16> {
//     format!("{}\0", s).encode_utf16().collect()
// }

// fn action_name(action: u32) -> &'static str {
//     match action {
//         FILE_ACTION_ADDED => "TAO MOI ",
//         FILE_ACTION_REMOVED => "DA XOA  ",
//         FILE_ACTION_MODIFIED => "DA SUA  ",
//         FILE_ACTION_RENAMED_OLD_NAME => "TEN CU  ",
//         FILE_ACTION_RENAMED_NEW_NAME => "TEN MOI ",
//         _ => "KHAC    ",
//     }
// }

// // =========================================================================
// // KHỐI 1: NGỮ CẢNH THEO DÕI CHO TỪNG THƯ MỤC (PHẢI NẰM CỐ ĐỊNH TRÊN HEAP)
// // Lưu ý quan trọng: `OVERLAPPED` và `buffer` được nhân Windows ghi trực tiếp
// // bất đồng bộ, nên struct này bắt buộc phải bọc trong `Box<WatchContext>`
// // để địa chỉ bộ nhớ không bao giờ bị dịch chuyển khi I/O đang chờ.
// // =========================================================================
// struct WatchContext {
//     overlapped: OVERLAPPED,
//     h_dir: HANDLE,
//     path: String,
//     buffer: Vec<u32>,
// }

// impl WatchContext {
//     // Gửi một yêu cầu đọc bất đồng bộ xuống nhân Windows (trả về ngay lập tức)
//     fn arm_async_read(&mut self) -> Result<(), u32> {
//         unsafe {
//             self.overlapped = zeroed();
//             let ok = ReadDirectoryChangesW(
//                 self.h_dir,
//                 self.buffer.as_mut_ptr() as *mut c_void,
//                 (self.buffer.len() * 4) as u32,
//                 1, // Theo dõi cả thư mục con
//                 NOTIFY_FILTER,
//                 null_mut(), // Chế độ Overlapped không dùng bytes_returned ở đây
//                 &mut self.overlapped,
//                 None,
//             );
//             if ok == 0 {
//                 return Err(GetLastError());
//             }
//             Ok(())
//         }
//     }

//     // Bóc tách danh sách sự kiện từ buffer sau khi IOCP báo đã có dữ liệu
//     fn print_events(&self, bytes_transferred: u32) {
//         if bytes_transferred == 0 {
//             return;
//         }
//         let mut offset: usize = 0;
//         let raw_bytes = self.buffer.as_ptr() as *const u8;

//         unsafe {
//             loop {
//                 let info = &*(raw_bytes.add(offset) as *const FILE_NOTIFY_INFORMATION);
//                 let name_len_u16 = (info.FileNameLength as usize) / 2;
//                 let name_slice = slice::from_raw_parts(info.FileName.as_ptr(), name_len_u16);
//                 let rel_path = String::from_utf16_lossy(name_slice);

//                 println!(
//                     "[{}] [{}] {}",
//                     self.path,
//                     action_name(info.Action),
//                     rel_path
//                 );

//                 if info.NextEntryOffset == 0 {
//                     break;
//                 }
//                 offset += info.NextEntryOffset as usize;
//             }
//         }
//     }
// }

// impl Drop for WatchContext {
//     fn drop(&mut self) {
//         unsafe {
//             if !self.h_dir.is_null() && self.h_dir != INVALID_HANDLE_VALUE {
//                 CloseHandle(self.h_dir);
//             }
//         }
//     }
// }

// // =========================================================================
// // KHỐI 2: KHỞI TẠO IOCP & VÒNG LẶP ĐA THƯ MỤC TRÊN 1 LUỒNG DUY NHẤT
// // =========================================================================
// fn run_iocp_watcher(dirs: &[String]) {
//     unsafe {
//         // 1. Tạo hàng đợi I/O Completion Port trung tâm (chưa gắn Handle nào)
//         let iocp = CreateIoCompletionPort(INVALID_HANDLE_VALUE, null_mut(), 0, 0);
//         if iocp.is_null() {
//             panic!(
//                 "CreateIoCompletionPort tao hang doi loi: {}",
//                 GetLastError()
//             );
//         }

//         let mut watchers: Vec<Box<WatchContext>> = Vec::with_capacity(dirs.len());

//         // 2. Mở từng thư mục ở chế độ OVERLAPPED và đăng ký vào IOCP
//         for (idx, dir_path) in dirs.iter().enumerate() {
//             let dir_w = to_wide(dir_path);

//             // Thêm cờ FILE_FLAG_OVERLAPPED để bật I/O bất đồng bộ
//             let h_dir = CreateFileW(
//                 dir_w.as_ptr(),
//                 FILE_LIST_DIRECTORY,
//                 FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
//                 null(),
//                 OPEN_EXISTING,
//                 FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
//                 null_mut(),
//             );

//             if h_dir == INVALID_HANDLE_VALUE {
//                 eprintln!(
//                     "[BO QUA] Khong mo duoc '{}' (loi: {})",
//                     dir_path,
//                     GetLastError()
//                 );
//                 continue;
//             }

//             // Gắn h_dir vào IOCP với CompletionKey = chỉ số `idx` trong mảng `watchers`
//             let key = watchers.len();
//             if CreateIoCompletionPort(h_dir, iocp, key, 0).is_null() {
//                 eprintln!(
//                     "[BO QUA] Khong gan duoc '{}' vao IOCP (loi: {})",
//                     dir_path,
//                     GetLastError()
//                 );
//                 CloseHandle(h_dir);
//                 continue;
//             }

//             let mut ctx = Box::new(WatchContext {
//                 overlapped: zeroed(),
//                 h_dir,
//                 path: dir_path.clone(),
//                 buffer: vec![0u32; 16 * 1024], // 64 KB
//             });

//             // Kích hoạt lắng nghe lần đầu (trả về ngay lập tức, không block)
//             if let Err(e) = ctx.arm_async_read() {
//                 eprintln!(
//                     "[BO QUA] ReadDirectoryChangesW loi cho '{}' (loi: {})",
//                     dir_path, e
//                 );
//                 continue;
//             }

//             println!("[IOCP] (+) Dang giam sat thu muc #{}: {}", idx, dir_path);
//             watchers.push(ctx);
//         }

//         if watchers.is_empty() {
//             CloseHandle(iocp);
//             eprintln!("Khong co thu muc hop le nao de giam sat.");
//             return;
//         }

//         println!(
//             "\n[IOCP] 1 luong duy nhat dang theo doi {} thu muc (Ctrl+C de dung)...\n",
//             watchers.len()
//         );

//         // 3. Vòng lặp trung tâm: Ngủ chờ sự kiện từ BẤT KỲ thư mục nào đổ về IOCP
//         loop {
//             let mut bytes_transferred: u32 = 0;
//             let mut completion_key: usize = 0;
//             let mut overlapped_ptr: *mut OVERLAPPED = null_mut();

//             let ok = GetQueuedCompletionStatus(
//                 iocp,
//                 &mut bytes_transferred,
//                 &mut completion_key,
//                 &mut overlapped_ptr,
//                 INFINITE,
//             );

//             if ok == 0 {
//                 eprintln!("[IOCP] GetQueuedCompletionStatus loi: {}", GetLastError());
//                 break;
//             }

//             // Dùng completion_key xác định chính xác thư mục nào vừa có thay đổi
//             if let Some(ctx) = watchers.get_mut(completion_key) {
//                 ctx.print_events(bytes_transferred);

//                 // Quan trọng: Bắn lại yêu cầu đọc bất đồng bộ ngay để tiếp tục nhận đợt sự kiện sau
//                 if let Err(e) = ctx.arm_async_read() {
//                     eprintln!("[IOCP] Loi nap lai theo doi cho '{}': {}", ctx.path, e);
//                 }
//             }
//         }

//         CloseHandle(iocp);
//     }
// }

// fn main() {
//     let dirs: Vec<String> = env::args().skip(1).collect();
//     if dirs.is_empty() {
//         println!("Cach dung: cargo run -- <THU_MUC_1> [THU_MUC_2] ...");
//         println!("Vi du    : cargo run -- . C:\\Windows\\Temp");
//         return;
//     }
//     run_iocp_watcher(&dirs);
// }

// // 3 điểm cốt lõi của IOCP cần nắm ở Bước 2:
// // Tại sao WatchContext bắt buộc phải bọc trong Box<WatchContext>? Khi gọi ReadDirectoryChangesW ở chế độ Overlapped, hàm trả về ngay nhưng nhân Windows vẫn giữ con trỏ tới self.overlapped và self.buffer để ghi dữ liệu sau. Nếu WatchContext nằm trực tiếp trong Vec và bị realloc dịch chuyển địa chỉ, nhân Windows sẽ ghi đè vào vùng nhớ rác gây crash ngay lập tức.
// // Vai trò của CompletionKey: Thay vì phải dò ngược con trỏ OVERLAPPED, ta truyền chỉ số mảng (0, 1, 2...) làm CompletionKey lúc gọi CreateIoCompletionPort. Khi GetQueuedCompletionStatus tỉnh dậy, chỉ cần tra watchers[completion_key] là lấy ra đúng thư mục có sự kiện trong $O(1)$.
// // Luôn phải arm_async_read() lại sau mỗi lần nhận: Mỗi lệnh ReadDirectoryChangesW bất đồng bộ chỉ bắn 1 lần (one-shot). Sau khi in xong log, phải gọi lại arm_async_read() ngay để không bỏ sót các sự kiện tiếp theo.

// // Chạy thử Bước 2 (giám sát cùng lúc 2 thư mục trên 1 luồng):
// // PowerShell

// // cargo run -- . D:\A_Self_Proj\learn_os
// // Thử tạo/sửa file ở cả thư mục win-watch lẫn thư mục D:\A_Self_Proj\learn_os — cả hai sẽ đổ log về cùng một màn hình theo đúng nhãn [đường dẫn].

// --- Sang Bước 3: Giám sát Windows Registry thời gian thực (RegNotifyChangeKeyValue) + So sánh Snapshot phát hiện khóa tự khởi động (Persistence).

// Khác với ReadDirectoryChangesW (trả về tên file vừa đổi), hàm RegNotifyChangeKeyValue của nhân Windows chỉ báo "khóa Registry này vừa có biến động", chứ không nói rõ giá trị nào bị sửa. Vì vậy, kỹ thuật chuẩn trong các phần mềm EDR/Antivirus là:

// Chụp Snapshot toàn bộ danh sách (Tên -> Giá trị) trong khóa bằng RegEnumValueW trước khi ngủ chờ.

// Gọi RegNotifyChangeKeyValue để nhân Windows đánh thức ngay lập tức khi có tiến trình tác động vào khóa.

// Chụp Snapshot mới và so sánh (Diff) để chỉ đích danh giá trị nào vừa bị THÊM, SỬA, hoặc XÓA.

// use std::collections::HashMap;
// use std::env;
// use std::ptr::{null, null_mut};
// use windows_sys::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
// use windows_sys::Win32::System::Registry::{
//     RegCloseKey, RegEnumValueW, RegNotifyChangeKeyValue, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER,
//     KEY_NOTIFY, KEY_QUERY_VALUE, REG_DWORD, REG_EXPAND_SZ, REG_NOTIFY_CHANGE_LAST_SET,
//     REG_NOTIFY_CHANGE_NAME, REG_SZ,
// };

// const DEFAULT_RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

// fn to_wide(s: &str) -> Vec<u16> {
//     format!("{}\0", s).encode_utf16().collect()
// }

// // =========================================================================
// // KHỐI 1: CHỤP SNAPSHOT TOÀN BỘ GIÁ TRỊ TRONG MỘT KHÓA REGISTRY
// // =========================================================================
// fn snapshot_registry_values(hkey: HKEY) -> HashMap<String, String> {
//     let mut map = HashMap::new();
//     let mut index: u32 = 0;

//     loop {
//         let mut name_buf = [0u16; 256];
//         let mut name_len: u32 = name_buf.len() as u32;
//         let mut val_type: u32 = 0;
//         let mut data_buf = [0u8; 2048];
//         let mut data_len: u32 = data_buf.len() as u32;

//         let status = unsafe {
//             RegEnumValueW(
//                 hkey,
//                 index,
//                 name_buf.as_mut_ptr(),
//                 &mut name_len,
//                 null(),
//                 &mut val_type,
//                 data_buf.as_mut_ptr(),
//                 &mut data_len,
//             )
//         };

//         if status == ERROR_NO_MORE_ITEMS {
//             break;
//         }
//         if status != ERROR_SUCCESS {
//             index += 1;
//             continue;
//         }

//         let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);

//         // Giải mã dữ liệu tùy theo kiểu Registry (chuỗi UTF-16, số DWORD hoặc nhị phân)
//         let value_str = match val_type {
//             REG_SZ | REG_EXPAND_SZ => {
//                 let u16_slice: Vec<u16> = data_buf[..data_len as usize]
//                     .chunks_exact(2)
//                     .map(|c| u16::from_le_bytes([c[0], c[1]]))
//                     .collect();
//                 String::from_utf16_lossy(&u16_slice)
//                     .trim_end_matches('\0')
//                     .to_string()
//             }
//             REG_DWORD if data_len >= 4 => {
//                 let v = u32::from_le_bytes([data_buf[0], data_buf[1], data_buf[2], data_buf[3]]);
//                 format!("0x{:08X} ({})", v, v)
//             }
//             _ => format!("<Binary/Type {} - {} bytes>", val_type, data_len),
//         };

//         map.insert(name, value_str);
//         index += 1;
//     }

//     map
// }

// // =========================================================================
// // KHỐI 2: SO SÁNH SNAPSHOT CŨ & MỚI ĐỂ PHÁT HIỆN THAY ĐỔI CHÍNH XÁC
// // =========================================================================
// fn print_diff(old: &HashMap<String, String>, new: &HashMap<String, String>) {
//     let mut changed = false;

//     for (k, new_v) in new {
//         match old.get(k) {
//             None => {
//                 println!("[CANH BAO - THEM MOI] {} = \"{}\"", k, new_v);
//                 changed = true;
//             }
//             Some(old_v) if old_v != new_v => {
//                 println!("[CANH BAO - BI SUA  ] {}", k);
//                 println!("    Cu : \"{}\"", old_v);
//                 println!("    Moi: \"{}\"", new_v);
//                 changed = true;
//             }
//             _ => {}
//         }
//     }

//     for (k, old_v) in old {
//         if !new.contains_key(k) {
//             println!("[THONG BAO - DA XOA ] {} (gia tri cu: \"{}\")", k, old_v);
//             changed = true;
//         }
//     }

//     if !changed {
//         println!("[THONG BAO] Khoa co su kien ghi nhung gia tri khong doi.");
//     }
// }

// // =========================================================================
// // KHỐI 3: MỞ KHÓA REGISTRY & NGỦ CHỜ SỰ KIỆN TỪ NHÂN WINDOWS
// // =========================================================================
// fn watch_registry_key(subkey_path: &str) {
//     let subkey_w = to_wide(subkey_path);
//     let mut hkey: HKEY = null_mut();

//     unsafe {
//         // Mở khóa với đúng 2 quyền tối thiểu: đọc giá trị (KEY_QUERY_VALUE) + nhận thông báo (KEY_NOTIFY)
//         let status = RegOpenKeyExW(
//             HKEY_CURRENT_USER,
//             subkey_w.as_ptr(),
//             0,
//             KEY_NOTIFY | KEY_QUERY_VALUE,
//             &mut hkey,
//         );

//         if status != ERROR_SUCCESS {
//             panic!(
//                 "Khong mo duoc HKCU\\{} (ma loi Win32 = {})",
//                 subkey_path, status
//             );
//         }

//         // Chụp trạng thái ban đầu trước khi theo dõi
//         let mut prev_snapshot = snapshot_registry_values(hkey);
//         println!("[win-watch] Dang giam sat Registry: HKCU\\{}", subkey_path);
//         println!(
//             "[win-watch] Hien co {} muc tu khoi dong:",
//             prev_snapshot.len()
//         );
//         for (k, v) in &prev_snapshot {
//             println!("    - {} => {}", k, v);
//         }
//         println!("\n[win-watch] Dang cho thay doi thoi gian thuc (Ctrl+C de dung)...\n");

//         let filter = REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET;

//         loop {
//             // Ngủ chờ đồng bộ (fAsynchronous = 0) cho tới khi có bất kỳ thay đổi nào trên khóa
//             let wait_res = RegNotifyChangeKeyValue(
//                 hkey,
//                 1, // TRUE: theo dõi cả subkey con
//                 filter,
//                 null_mut(),
//                 0,
//             );

//             if wait_res != ERROR_SUCCESS {
//                 eprintln!("[win-watch] RegNotifyChangeKeyValue loi: {}", wait_res);
//                 break;
//             }

//             // Vừa có biến động -> chụp lại Snapshot mới và so sánh
//             let curr_snapshot = snapshot_registry_values(hkey);
//             print_diff(&prev_snapshot, &curr_snapshot);
//             prev_snapshot = curr_snapshot;
//         }

//         RegCloseKey(hkey);
//     }
// }

// fn main() {
//     let subkey = env::args()
//         .nth(1)
//         .unwrap_or_else(|| DEFAULT_RUN_KEY.to_string());
//     watch_registry_key(&subkey);
// }

// // Bài test thực chiến phát hiện Persistence ngay trên máy:
// // Cửa sổ PowerShell 1: Khởi chạy win-watch giám sát khóa Run mặc định:

// // PowerShell

// // cargo run
// // Cửa sổ PowerShell 2: Giả lập một chương trình tự cài vào danh sách khởi động cùng Windows, sửa giá trị rồi xóa sạch:

// // PowerShell

// // # 1. Thêm khóa tự khởi động giả
// // Set-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "TestRustWatch" -Value "C:\Windows\System32\calc.exe"

// // # 2. Sửa đường dẫn sang notepad.exe
// // Set-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "TestRustWatch" -Value "C:\Windows\System32\notepad.exe"

// // # 3. Xóa sạch sau khi test
// // Remove-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "TestRustWatch"
// // Bên cửa sổ 1 sẽ lập tức báo động cả 3 mốc [CANH BAO - THEM MOI], [CANH BAO - BI SUA], và [THONG BAO - DA XOA] theo thời gian thực.

// ---Sang Bước 4 (Bước cuối của win-watch): Mini-HIDS Monitor — Hợp nhất IOCP File Watcher + Registry Watcher chạy song song, bộ lọc cảnh báo rủi ro và ghi log JSONL.
// Kiến trúc luồng dữ liệu (Producer $\rightarrow$ Channel $\rightarrow$ Alert & Logger):Luồng Producer 1 (IOCP File Watcher): Theo dõi đồng thời nhiều thư mục, tự động gắn mức độ HIGH nếu phát hiện file thực thi/script nhạy cảm (.exe, .dll, .ps1, .bat, .cmd, .vbs) vừa được tạo, sửa hoặc đổi tên.

// Luồng Producer 2 (Registry Watcher): Theo dõi khóa tự khởi động HKCU\...\Run, gắn mức độ HIGH ngay khi có giá trị mới được thêm hoặc sửa.
// Luồng trung tâm (Alert & JSONL Logger): Nhận toàn bộ sự kiện qua std::sync::mpsc::channel(), in cảnh báo ra màn hình và ghi nối đuôi vào file hids_events.jsonl (mỗi dòng 1 object JSON chuẩn, sẵn sàng đẩy vào SIEM/SQLite).

use std::collections::HashMap;
use std::env;
use std::ffi::c_void;
use std::fs::OpenOptions;
use std::io::Write;
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use std::slice;
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_ACTION_ADDED, FILE_ACTION_MODIFIED,
    FILE_ACTION_REMOVED, FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
    FILE_NOTIFY_CHANGE_SIZE, FILE_NOTIFY_INFORMATION, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumValueW, RegNotifyChangeKeyValue, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER,
    KEY_NOTIFY, KEY_QUERY_VALUE, REG_DWORD, REG_EXPAND_SZ, REG_NOTIFY_CHANGE_LAST_SET,
    REG_NOTIFY_CHANGE_NAME, REG_SZ,
};
use windows_sys::Win32::System::Threading::INFINITE;
use windows_sys::Win32::System::IO::{
    CreateIoCompletionPort, GetQueuedCompletionStatus, OVERLAPPED,
};

const DEFAULT_RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const LOG_FILE: &str = "hids_events.jsonl";
const SUSPICIOUS_EXTS: &[&str] = &[".exe", ".dll", ".ps1", ".bat", ".cmd", ".vbs", ".scr"];

const NOTIFY_FILTER: u32 = FILE_NOTIFY_CHANGE_FILE_NAME
    | FILE_NOTIFY_CHANGE_DIR_NAME
    | FILE_NOTIFY_CHANGE_SIZE
    | FILE_NOTIFY_CHANGE_LAST_WRITE;

fn to_wide(s: &str) -> Vec<u16> {
    format!("{}\0", s).encode_utf16().collect()
}

fn unix_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

// =========================================================================
// KHỐI 1: MÔ HÌNH SỰ KIỆN BẢO MẬT & XUẤT JSONL
// =========================================================================
struct SecurityEvent {
    ts: u64,
    severity: &'static str, // "HIGH" hoặc "INFO"
    source: &'static str,   // "FILE_IOCP" hoặc "REGISTRY"
    action: &'static str,
    target: String,
    detail: String,
}

impl SecurityEvent {
    fn to_json_line(&self) -> String {
        format!(
            "{{\"ts\":{},\"severity\":\"{}\",\"source\":\"{}\",\"action\":\"{}\",\"target\":\"{}\",\"detail\":\"{}\"}}",
            self.ts,
            self.severity,
            self.source,
            self.action,
            json_escape(&self.target),
            json_escape(&self.detail)
        )
    }
}

fn is_suspicious_file(rel_path: &str) -> bool {
    let lower = rel_path.to_lowercase();
    SUSPICIOUS_EXTS.iter().any(|ext| lower.ends_with(ext))
}

// =========================================================================
// KHỐI 2: PRODUCER 1 — IOCP MULTI-DIRECTORY FILE WATCHER
// =========================================================================
struct WatchContext {
    overlapped: OVERLAPPED,
    h_dir: HANDLE,
    path: String,
    buffer: Vec<u32>,
}

impl WatchContext {
    fn arm_async_read(&mut self) -> Result<(), u32> {
        unsafe {
            self.overlapped = zeroed();
            let ok = ReadDirectoryChangesW(
                self.h_dir,
                self.buffer.as_mut_ptr() as *mut c_void,
                (self.buffer.len() * 4) as u32,
                1,
                NOTIFY_FILTER,
                null_mut(),
                &mut self.overlapped,
                None,
            );
            if ok == 0 {
                return Err(GetLastError());
            }
            Ok(())
        }
    }

    fn emit_events(&self, bytes_transferred: u32, tx: &Sender<SecurityEvent>) {
        if bytes_transferred == 0 {
            return;
        }
        let mut offset: usize = 0;
        let raw_bytes = self.buffer.as_ptr() as *const u8;

        unsafe {
            loop {
                let info = &*(raw_bytes.add(offset) as *const FILE_NOTIFY_INFORMATION);
                let name_len_u16 = (info.FileNameLength as usize) / 2;
                let name_slice = slice::from_raw_parts(info.FileName.as_ptr(), name_len_u16);
                let rel_path = String::from_utf16_lossy(name_slice);

                // Bỏ qua chính file log của HIDS để tránh vòng lặp vô tận
                if !rel_path.ends_with(LOG_FILE) {
                    let action = match info.Action {
                        FILE_ACTION_ADDED => "FILE_ADDED",
                        FILE_ACTION_REMOVED => "FILE_REMOVED",
                        FILE_ACTION_MODIFIED => "FILE_MODIFIED",
                        FILE_ACTION_RENAMED_OLD_NAME => "FILE_RENAMED_OLD",
                        FILE_ACTION_RENAMED_NEW_NAME => "FILE_RENAMED_NEW",
                        _ => "FILE_OTHER",
                    };

                    let suspicious = is_suspicious_file(&rel_path)
                        && matches!(
                            info.Action,
                            FILE_ACTION_ADDED | FILE_ACTION_MODIFIED | FILE_ACTION_RENAMED_NEW_NAME
                        );

                    let _ = tx.send(SecurityEvent {
                        ts: unix_timestamp(),
                        severity: if suspicious { "HIGH" } else { "INFO" },
                        source: "FILE_IOCP",
                        action,
                        target: format!("{}\\{}", self.path, rel_path),
                        detail: if suspicious {
                            "Phat hien file thuc thi/script nhay cam".to_string()
                        } else {
                            "Thay doi tep tin thong thuong".to_string()
                        },
                    });
                }

                if info.NextEntryOffset == 0 {
                    break;
                }
                offset += info.NextEntryOffset as usize;
            }
        }
    }
}

impl Drop for WatchContext {
    fn drop(&mut self) {
        unsafe {
            if !self.h_dir.is_null() && self.h_dir != INVALID_HANDLE_VALUE {
                CloseHandle(self.h_dir);
            }
        }
    }
}

fn run_file_watcher_thread(dirs: Vec<String>, tx: Sender<SecurityEvent>) {
    unsafe {
        let iocp = CreateIoCompletionPort(INVALID_HANDLE_VALUE, null_mut(), 0, 0);
        if iocp.is_null() {
            return;
        }

        let mut watchers: Vec<Box<WatchContext>> = Vec::new();
        for dir_path in &dirs {
            let dir_w = to_wide(dir_path);
            let h_dir = CreateFileW(
                dir_w.as_ptr(),
                FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                null_mut(),
            );
            if h_dir == INVALID_HANDLE_VALUE {
                eprintln!(
                    "[FILE_IOCP] Bo qua '{}' (loi: {})",
                    dir_path,
                    GetLastError()
                );
                continue;
            }

            let key = watchers.len();
            if CreateIoCompletionPort(h_dir, iocp, key, 0).is_null() {
                CloseHandle(h_dir);
                continue;
            }

            let mut ctx = Box::new(WatchContext {
                overlapped: zeroed(),
                h_dir,
                path: dir_path.clone(),
                buffer: vec![0u32; 16 * 1024],
            });
            if ctx.arm_async_read().is_ok() {
                watchers.push(ctx);
            }
        }

        loop {
            let mut bytes_transferred: u32 = 0;
            let mut completion_key: usize = 0;
            let mut overlapped_ptr: *mut OVERLAPPED = null_mut();

            let ok = GetQueuedCompletionStatus(
                iocp,
                &mut bytes_transferred,
                &mut completion_key,
                &mut overlapped_ptr,
                INFINITE,
            );
            if ok == 0 {
                break;
            }

            if let Some(ctx) = watchers.get_mut(completion_key) {
                ctx.emit_events(bytes_transferred, &tx);
                let _ = ctx.arm_async_read();
            }
        }

        CloseHandle(iocp);
    }
}

// =========================================================================
// KHỐI 3: PRODUCER 2 — REGISTRY PERSISTENCE WATCHER
// =========================================================================
fn snapshot_registry_values(hkey: HKEY) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut index: u32 = 0;

    loop {
        let mut name_buf = [0u16; 256];
        let mut name_len: u32 = name_buf.len() as u32;
        let mut val_type: u32 = 0;
        let mut data_buf = [0u8; 2048];
        let mut data_len: u32 = data_buf.len() as u32;

        let status = unsafe {
            RegEnumValueW(
                hkey,
                index,
                name_buf.as_mut_ptr(),
                &mut name_len,
                null(),
                &mut val_type,
                data_buf.as_mut_ptr(),
                &mut data_len,
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status != ERROR_SUCCESS {
            index += 1;
            continue;
        }

        let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        let value_str = match val_type {
            REG_SZ | REG_EXPAND_SZ => {
                let u16s: Vec<u16> = data_buf[..data_len as usize]
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                String::from_utf16_lossy(&u16s)
                    .trim_end_matches('\0')
                    .to_string()
            }
            REG_DWORD if data_len >= 4 => {
                let v = u32::from_le_bytes([data_buf[0], data_buf[1], data_buf[2], data_buf[3]]);
                format!("0x{:08X}", v)
            }
            _ => format!("<Type {}>", val_type),
        };
        map.insert(name, value_str);
        index += 1;
    }
    map
}

fn run_registry_watcher_thread(subkey_path: String, tx: Sender<SecurityEvent>) {
    let subkey_w = to_wide(&subkey_path);
    let mut hkey: HKEY = null_mut();

    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            0,
            KEY_NOTIFY | KEY_QUERY_VALUE,
            &mut hkey,
        ) != ERROR_SUCCESS
        {
            return;
        }

        let mut prev = snapshot_registry_values(hkey);
        let filter = REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET;

        loop {
            if RegNotifyChangeKeyValue(hkey, 1, filter, null_mut(), 0) != ERROR_SUCCESS {
                break;
            }
            let curr = snapshot_registry_values(hkey);

            for (k, new_v) in &curr {
                match prev.get(k) {
                    None => {
                        let _ = tx.send(SecurityEvent {
                            ts: unix_timestamp(),
                            severity: "HIGH",
                            source: "REGISTRY",
                            action: "REG_VALUE_ADDED",
                            target: format!("HKCU\\{}\\{}", subkey_path, k),
                            detail: format!("Gia tri moi: {}", new_v),
                        });
                    }
                    Some(old_v) if old_v != new_v => {
                        let _ = tx.send(SecurityEvent {
                            ts: unix_timestamp(),
                            severity: "HIGH",
                            source: "REGISTRY",
                            action: "REG_VALUE_MODIFIED",
                            target: format!("HKCU\\{}\\{}", subkey_path, k),
                            detail: format!("{} -> {}", old_v, new_v),
                        });
                    }
                    _ => {}
                }
            }

            for (k, old_v) in &prev {
                if !curr.contains_key(k) {
                    let _ = tx.send(SecurityEvent {
                        ts: unix_timestamp(),
                        severity: "INFO",
                        source: "REGISTRY",
                        action: "REG_VALUE_DELETED",
                        target: format!("HKCU\\{}\\{}", subkey_path, k),
                        detail: format!("Da xoa gia tri cu: {}", old_v),
                    });
                }
            }

            prev = curr;
        }

        RegCloseKey(hkey);
    }
}

// =========================================================================
// KHỐI 4: HÀM CHÍNH — KHỞI CHẠY SONG SONG 2 WATCHER & GHI LOG JSONL
// =========================================================================
fn main() {
    let mut dirs: Vec<String> = env::args().skip(1).collect();
    if dirs.is_empty() {
        dirs.push(".".to_string());
    }

    let (tx, rx) = mpsc::channel::<SecurityEvent>();

    // Khởi chạy luồng IOCP File Watcher
    let tx_file = tx.clone();
    let dirs_clone = dirs.clone();
    thread::spawn(move || run_file_watcher_thread(dirs_clone, tx_file));

    // Khởi chạy luồng Registry Persistence Watcher
    let tx_reg = tx;
    thread::spawn(move || run_registry_watcher_thread(DEFAULT_RUN_KEY.to_string(), tx_reg));

    let mut log_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(LOG_FILE)
        .expect("Khong mo duoc file log JSONL");

    println!("=========================================================================");
    println!("[win-watch HIDS] Dang chay song song:");
    println!("  - Thu muc (IOCP) : {:?}", dirs);
    println!("  - Registry (Run) : HKCU\\{}", DEFAULT_RUN_KEY);
    println!("  - File log JSONL : {}", LOG_FILE);
    println!("=========================================================================\n");

    // Luồng chính nhận sự kiện từ cả 2 bộ cảm biến, in cảnh báo và ghi xuống đĩa
    for ev in rx {
        let tag = if ev.severity == "HIGH" {
            "!!! [HIGH ALERT]"
        } else {
            "    [INFO]      "
        };
        println!(
            "{} [{}] {} -> {} ({})",
            tag, ev.source, ev.action, ev.target, ev.detail
        );

        let _ = writeln!(log_file, "{}", ev.to_json_line());
        let _ = log_file.flush();
    }
}

// Bài test tổng hợp Mini-HIDS Monitor:
// Cửa sổ 1: Chạy win-watch giám sát thư mục hiện tại + Registry Run:

// PowerShell

// cargo run -- .
// Cửa sổ 2: Kích hoạt đồng thời cả 2 loại cảnh báo HIGH:

// PowerShell

// # 1. Tạo file .txt thường (mức INFO) và file .ps1 nhạy cảm (mức HIGH ALERT)
// "hello" > note.txt
// "echo test" > suspicious.ps1

// # 2. Thêm rồi xóa khóa Registry Run (mức HIGH ALERT)
// Set-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "TestHIDS" -Value "calc.exe"
// Remove-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "TestHIDS"

// # 3. Dọn file test & xem log JSONL vừa ghi
// Remove-Item note.txt, suspicious.ps1
// Get-Content .\hids_events.jsonl
// Đóng gói bản Release:

// PowerShell

// cargo build --release
