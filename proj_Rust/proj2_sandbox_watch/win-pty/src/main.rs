// // Bước 1: Tạo 2 cặp Win32 Pipe & Khởi tạo nhân ConPTYĐể một tiến trình shell (cmd.exe / powershell.exe) tin rằng nó đang chạy trên một màn hình terminal thật, nhân Windows cấp một thiết bị giả lập (Pseudo Console — HPCON) nối với code của bạn qua 2 ống một chiều:Ống Input: Code Rust ghi phím vào host_in_write $\rightarrow$ ConPTY đọc từ pty_in_read.Ống Output: ConPTY ghi màn hình ANSI vào pty_out_write $\rightarrow$ Code Rust đọc từ host_out_read.

// use std::mem::zeroed; //Nạp hàm tạo một biến có toàn bộ các byte trong bộ nhớ đều bằng 0. Dùng để khởi tạo tạm các biến kiểu C/Win32 (như HANDLE, HPCON) trước khi đưa cho Windows điền giá trị thật vào.
// use std::ptr::null; //Nạp hàm tạo con trỏ rỗng (NULL bên C). Dùng khi một hàm Win32 có tham số tùy chọn mà ta không cần cấu hình.
// use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, S_OK}; //Nạp các thành phần nền tảng của Win32:
//                                                                                //HANDLE: Kiểu đại diện cho một đối tượng trong nhân Windows (ống pipe, file, tiến trình...).
//                                                                                //CloseHandle: Hàm đóng HANDLE và trả tài nguyên về cho OS.
//                                                                                //GetLastError: Lấy mã lỗi gần nhất của luồng hiện tại khi một hàm Win32 trả về thất bại.
//                                                                                //S_OK: Hằng số giá trị 0, đại diện cho mã kết quả thành công chuẩn HRESULT.
// use windows_sys::Win32::System::Console::{
//     //Nạp bộ API điều khiển ConPTY:
//     ClosePseudoConsole,
//     CreatePseudoConsole,
//     ResizePseudoConsole,
//     COORD,
//     HPCON,
// };
// //CreatePseudoConsole / ResizePseudoConsole / ClosePseudoConsole: 3 hàm vòng đời (tạo, đổi kích thước, đóng) của terminal giả lập.
// //COORD: Struct lưu tọa độ 2 chiều (X, Y) kiểu i16 (số cột và số dòng).
// //HPCON: Handle riêng đại diện cho đối tượng ConPTY trong nhân Windows.
// use windows_sys::Win32::System::Pipes::CreatePipe; //Nạp hàm Win32 tạo đường ống truyền dữ liệu một chiều trong RAM (Anonymous Pipe).

// // Tạo 1 cặp ống một chiều của nhân Windows: trả về (đầu đọc, đầu ghi)
// //Định nghĩa hàm bọc gọn lời gọi C của CreatePipe về kiểu Result an toàn của Rust: thành công trả về cặp (đầu_đọc, đầu_ghi), thất bại trả về mã lỗi Win32 kiểu u32.
// fn create_win_pipe() -> Result<(HANDLE, HANDLE), u32> {
//     unsafe {
//         //Mọi hàm gọi trực tiếp sang thư viện hệ điều hành C (kernel32.dll) và zeroed() đều bắt buộc nằm trong khối unsafe vì trình biên dịch Rust không kiểm tra được code bên trong nhân Windows.
//         //Khai báo 2 biến rỗng (0) để làm "biến đầu ra" (out-parameter). Cần mut vì ngay dòng dưới nhân Windows sẽ ghi trực tiếp địa chỉ handle thật vào 2 biến này.
//         let mut read_h: HANDLE = zeroed();
//         let mut write_h: HANDLE = zeroed();

//         // null() = không cấu hình security đặc biệt, 0 = dùng kích thước buffer mặc định của OS
//         // Gọi Win32 API tạo ống với 4 tham số:
//         //&mut read_h: Con trỏ trỏ tới biến sẽ nhận đầu đọc (Rust tự ép &mut HANDLE thành con trỏ thô *mut HANDLE).
//         //&mut write_h: Con trỏ trỏ tới biến sẽ nhận đầu ghi.
//         //null(): Tham số lpPipeAttributes (quyền bảo mật & kế thừa handle) — truyền NULL để dùng cấu hình mặc định của Windows.
//         // 0: Tham số nSize (dung lượng bộ đệm ống) — truyền 0 để Windows tự chọn kích thước mặc định.
//         let ok = CreatePipe(&mut read_h, &mut write_h, null(), 0);
//         if ok == 0 {
//             return Err(GetLastError());
//         }
//         Ok((read_h, write_h))
//     }
// }

// fn main() {
//     // 1. Tạo 2 cặp ống nối giữa Host (chương trình của ta) và ConPTY (nhân Windows)
//     //Tạo cặp ống thứ nhất (chiều Host $\rightarrow$ Shell): chương trình Rust ghi phím vào
//     let (pty_in_read, host_in_write) = create_win_pipe().expect("Lỗi tạo ống Input");
//     //Tạo cặp ống thứ hai (chiều Shell $\rightarrow$ Host): nhân ConPTY đẩy chữ/màu ANSI vào
//     let (host_out_read, pty_out_write) = create_win_pipe().expect("Lỗi tạo ống Output");

//     //In địa chỉ/giá trị của cả 4 handle bằng định dạng {:?} (Debug) để xác nhận nhân OS đã cấp phát thực sự (không phải 0x0).
//     println!(
//         "[OK] Đã tạo 2 cặp Win32 Pipe:\n  Input : pty_read={:?}, host_write={:?}\n  Output: host_read={:?}, pty_write={:?}",
//         pty_in_read, host_in_write, host_out_read, pty_out_write
//     );

//     //Khởi tạo & Resize ConPTY trong khối
//     unsafe {
//         // 2. Xin nhân Windows cấp phát Pseudo Console (ConPTY) kích thước 80 cột x 25 dòng
//         let mut hpc: HPCON = zeroed(); //Khởi tạo biến rỗng để hứng handle của ConPTY sắp được tạo.
//         let size = COORD { X: 80, Y: 25 }; //Thiết lập kích thước khung màn hình ảo ban đầu là 80 cột ngang và 25 dòng dọc.

//         // Yêu cầu nhân Windows tạo một Pseudo Console với 5 tham số:
//         //size: Kích thước màn hình ảo (80x25).
//         //pty_in_read: Đầu ống để ConPTY đọc dữ liệu bàn phím gửi vào.
//         //pty_out_write: Đầu ống để ConPTY xuất dữ liệu màn hình ra.
//         //0: Cờ tùy chọn (dwFlags), để 0 cho chế độ tiêu chuẩn.
//         //&mut hpc: Con trỏ để Windows ghi handle HPCON mới tạo vào.
//         let hr = CreatePseudoConsole(size, pty_in_read, pty_out_write, 0, &mut hpc);
//         if hr != S_OK {
//             panic!("CreatePseudoConsole thất bại! HRESULT = 0x{:08X}", hr);
//         }
//         println!("[OK] Nhân Windows đã cấp ConPTY handle: {:?}", hpc);

//         // 3. Thử gọi Win32 API đổi kích thước terminal động lên 120x40
//         let new_size = COORD { X: 120, Y: 40 }; //Tạo kích thước màn hình mới (120 cột x 40 dòng).
//         let hr_resize = ResizePseudoConsole(hpc, new_size); //Báo cho nhân ConPTY giãn khung hiển thị động sang kích thước mới (bên trong nó sẽ tự gửi tín hiệu resize xuống cho các tiến trình shell gắn vào nó).
//         if hr_resize != S_OK {
//             //Kiểm tra kết quả resize và xác nhận thành công.
//             panic!(
//                 "ResizePseudoConsole thất bại! HRESULT = 0x{:08X}",
//                 hr_resize
//             );
//         }
//         println!("[OK] Đã resize ConPTY thành công lên 120x40.");

//         // 4. Giải phóng đúng chuẩn Win32: đóng ConPTY trước, rồi đóng toàn bộ 4 đầu ống
//         ClosePseudoConsole(hpc); //Đóng phiên ConPTY trước để nó ngắt liên kết khỏi các ống pipe và gửi tín hiệu dọn dẹp nội bộ.
//                                  //Đóng tuần tự cả 4 đầu ống pipe. Trong Windows, các handle gọi qua FFI không tự giải phóng khi ra khỏi hàm như biến Rust bình thường; đóng đủ giúp tránh rò rỉ đối tượng nhân (handle leak).
//         CloseHandle(pty_in_read);
//         CloseHandle(host_in_write);
//         CloseHandle(host_out_read);
//         CloseHandle(pty_out_write);
//         println!("[OK] Đã đóng sạch toàn bộ Kernel Handle.");
//     }
// }

// // HANDLE & HPCON là gì? Đây là các Kernel Object Handle (chỉ mục trỏ vào bảng đối tượng trong nhân Windows — tương đương File Descriptor bên Linux). Rust không tự Drop chúng như std::fs::File, nên quên gọi CloseHandle / ClosePseudoConsole sẽ gây rò rỉ handle (handle leak) trong nhân OS.
// // API đời cổ (CreatePipe, CreateProcessW) trả về BOOL (0 = lỗi), phải gọi GetLastError() để lấy mã lỗi.

// // API đời mới (CreatePseudoConsole, ResizePseudoConsole) trả về HRESULT (S_OK = 0 mới là thành công, số âm là mã lỗi COM/Win32).
// // Tại sao phải dùng 2 ống riêng thay vì 1? CreatePipe tạo Anonymous Pipe một chiều (chỉ ghi ở đầu này, đọc ở đầu kia). Nhờ tách 2 ống riêng, ở Bước 3–4 ta sẽ có 1 luồng chuyên đọc màn hình shell trả về, và 1 luồng chuyên đẩy phím bạn gõ vào mà không bao giờ bị đụng độ.

// --- Sang Bước 2: Nhồi ConPTY vào STARTUPINFOEXW và khởi chạy cmd.exe bằng CreateProcessW.
// Ở Windows, CreateProcessW không có tham số nào tên là hpcon. Để ép tiến trình mới chui vào trong terminal ảo của bạn, nhân NT bắt buộc đi qua cơ chế Attribute List:

// Gọi InitializeProcThreadAttributeList lần 1 với null để hỏi Windows xem cần cấp bao nhiêu byte bộ nhớ.

// Cấp phát bộ đệm căn chỉnh 8-byte (Vec<usize>) rồi gọi InitializeProcThreadAttributeList lần 2 để khởi tạo danh sách.

// Gọi UpdateProcThreadAttribute gắn HPCON vào thuộc tính PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE.

// Gọi CreateProcessW với cờ EXTENDED_STARTUPINFO_PRESENT.

// use std::ffi::c_void;
// use std::mem::{size_of, zeroed};
// use std::ptr::{null, null_mut};
// use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, S_OK};
// use windows_sys::Win32::System::Console::{ClosePseudoConsole, CreatePseudoConsole, COORD, HPCON};
// use windows_sys::Win32::System::Pipes::CreatePipe;
// use windows_sys::Win32::System::Threading::{
//     CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
//     InitializeProcThreadAttributeList, UpdateProcThreadAttribute, WaitForSingleObject,
//     EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
//     PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTUPINFOEXW,
// };

// fn create_win_pipe() -> Result<(HANDLE, HANDLE), u32> {
//     unsafe {
//         let mut read_h: HANDLE = zeroed();
//         let mut write_h: HANDLE = zeroed();
//         if CreatePipe(&mut read_h, &mut write_h, null(), 0) == 0 {
//             return Err(GetLastError());
//         }
//         Ok((read_h, write_h))
//     }
// }

// fn main() {
//     // 1. Tạo 2 cặp ống và khởi tạo ConPTY như Bước 1
//     let (pty_in_read, host_in_write) = create_win_pipe().expect("Lỗi tạo ống Input");
//     let (host_out_read, pty_out_write) = create_win_pipe().expect("Lỗi tạo ống Output");

//     unsafe {
//         let mut hpc: HPCON = zeroed();
//         let size = COORD { X: 80, Y: 25 };
//         let hr = CreatePseudoConsole(size, pty_in_read, pty_out_write, 0, &mut hpc);
//         if hr != S_OK {
//             panic!("CreatePseudoConsole thất bại! HRESULT = 0x{:08X}", hr);
//         }

//         // [QUAN TRỌNG] Đóng ngay 2 đầu ống phía PTY sau khi CreatePseudoConsole đã sao chép xong
//         CloseHandle(pty_in_read);
//         CloseHandle(pty_out_write);

//         // 2. Hỏi Windows kích thước bộ nhớ cần cho danh sách gồm 1 thuộc tính
//         let mut attr_size: usize = 0;
//         InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut attr_size);

//         // Cấp bộ đệm bằng Vec<usize> để đảm bảo căn chỉnh địa chỉ 8-byte trên Windows 64-bit
//         let mut attr_buf = vec![0usize; attr_size.div_ceil(size_of::<usize>())];
//         let attr_list = attr_buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;

//         if InitializeProcThreadAttributeList(attr_list, 1, 0, &mut attr_size) == 0 {
//             panic!("InitializeProcThreadAttributeList lỗi: {}", GetLastError());
//         }

//         // 3. Gắn ConPTY (hpc) vào danh sách thuộc tính tiến trình
//         let ok_attr = UpdateProcThreadAttribute(
//             attr_list,
//             0,
//             PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
//             hpc as *const c_void, // Truyền thẳng giá trị HPCON, KHÔNG truyền &hpc
//             size_of::<HPCON>(),
//             null_mut(),
//             null_mut::<usize>() as _,
//         );
//         if ok_attr == 0 {
//             panic!("UpdateProcThreadAttribute lỗi: {}", GetLastError());
//         }

//         // 4. Đóng gói cấu trúc STARTUPINFOEXW (bắt buộc khai báo đúng kích thước struct `cb`)
//         let mut si_ex: STARTUPINFOEXW = zeroed();
//         si_ex.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
//         si_ex.lpAttributeList = attr_list;

//         // Chuỗi lệnh UTF-16 kết thúc bằng ký tự rỗng '\0' (Win32 API bản W dùng wide-string)
//         let mut cmd_line: Vec<u16> = "cmd.exe /C whoami\0".encode_utf16().collect();
//         let mut pi: PROCESS_INFORMATION = zeroed();

//         // 5. Khởi chạy cmd.exe gắn chặt vào ConPTY bằng CreateProcessW
//         let ok_proc = CreateProcessW(
//             null(),
//             cmd_line.as_mut_ptr(),
//             null(),
//             null(),
//             0, // FALSE: không cần kế thừa handle thô vì ConPTY tự quản lý I/O
//             EXTENDED_STARTUPINFO_PRESENT,
//             null(),
//             null(),
//             &si_ex.StartupInfo,
//             &mut pi,
//         );
//         if ok_proc == 0 {
//             panic!("CreateProcessW lỗi: {}", GetLastError());
//         }

//         println!(
//             "[OK] Đã phóng tiến trình cmd.exe vào ConPTY! PID = {}",
//             pi.dwProcessId
//         );

//         // 6. Chờ cmd.exe chạy xong (tối đa 5 giây) rồi đọc mã thoát thật từ nhân Windows
//         WaitForSingleObject(pi.hProcess, 5000);
//         let mut exit_code: u32 = 0;
//         GetExitCodeProcess(pi.hProcess, &mut exit_code);
//         println!("[OK] Tiến trình con kết thúc với Exit Code = {}", exit_code);

//         // 7. Dọn dẹp sạch sẽ toàn bộ cấu trúc & Kernel Handle theo đúng thứ tự
//         DeleteProcThreadAttributeList(attr_list);
//         CloseHandle(pi.hThread);
//         CloseHandle(pi.hProcess);
//         ClosePseudoConsole(hpc);
//         CloseHandle(host_in_write);
//         CloseHandle(host_out_read);
//         println!("[OK] Đã dọn sạch toàn bộ Handle.");
//     }
// }

// // 3 bẫy kinh điển của Win32 ConPTY đã được xử lý trong đoạn code trên:
// // Truyền hpc as *const c_void thay vì &hpc: Hầu hết thuộc tính khác của UpdateProcThreadAttribute nhận con trỏ trỏ tới biến, nhưng riêng PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE là ngoại lệ nổi tiếng của Microsoft — nó nhận trực tiếp giá trị handle hpc. Nếu truyền &hpc, CreateProcessW sẽ lỗi ngay.

// // Đóng pty_in_read và pty_out_write ngay sau CreatePseudoConsole: Nhân Windows đã tự nhân bản 2 đầu ống này bên trong tiến trình conhost.exe. Nếu bạn giữ mở pty_out_write trong chương trình chính, sang Bước 3 khi cmd.exe tắt, hàm ReadFile sẽ treo vĩnh viễn vì tưởng vẫn còn người đang ghi vào ống.

// // cmd_line phải là mut Vec<u16> có \0 ở cuối: Toàn bộ nhân NT dùng chuỗi UTF-16 (W = Wide), và đặc thù của CreateProcessW là nó có thể sửa đổi trực tiếp mảng ký tự lệnh trong lúc phân tách tham số nên không được truyền chuỗi tĩnh chỉ-đọc.

// --- Sang Bước 3: Giao tiếp 2 chiều qua Win32 Pipe (ReadFile / WriteFile) — Bơm lệnh vào cmd.exe tương tác và hứng luồng output kèm mã ANSI thật.
// Ở bước này ta không dùng /C nữa mà mở một phiên cmd.exe sống hẳn bên trong ConPTY:

// Luồng phụ (Reader thread): Liên tục gọi Win32 ReadFile từ host_out_read để hứng màn hình mà ConPTY xuất ra và đẩy thẳng ra stdout của bạn, đồng thời đếm số mã điều khiển ANSI (ESC = 0x1B).

// Luồng chính (Main thread): Gọi Win32 WriteFile bơm lần lượt 3 lệnh (echo, whoami, exit) vào host_in_write, chờ cmd.exe thoát rồi đóng ConPTY theo đúng thứ tự chống treo pipe.

// use std::ffi::c_void;
// use std::io::{self, Write};
// use std::mem::{size_of, zeroed};
// use std::ptr::{null, null_mut};
// use std::thread;
// use std::time::Duration;
// use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, S_OK};
// use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};
// use windows_sys::Win32::System::Console::{ClosePseudoConsole, CreatePseudoConsole, COORD, HPCON};
// use windows_sys::Win32::System::Pipes::CreatePipe;
// use windows_sys::Win32::System::Threading::{
//     CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
//     InitializeProcThreadAttributeList, UpdateProcThreadAttribute, WaitForSingleObject,
//     EXTENDED_STARTUPINFO_PRESENT, INFINITE, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
//     PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTUPINFOEXW,
// };

// fn create_win_pipe() -> Result<(HANDLE, HANDLE), u32> {
//     unsafe {
//         let mut read_h: HANDLE = zeroed();
//         let mut write_h: HANDLE = zeroed();
//         if CreatePipe(&mut read_h, &mut write_h, null(), 0) == 0 {
//             return Err(GetLastError());
//         }
//         Ok((read_h, write_h))
//     }
// }

// // Ghi trực tiếp mảng byte vào đầu ống Win32 Pipe
// fn write_pipe(h: HANDLE, data: &[u8]) -> Result<(), u32> {
//     let mut written: u32 = 0;
//     unsafe {
//         let ok = WriteFile(
//             h,
//             data.as_ptr() as _,
//             data.len() as u32,
//             &mut written,
//             null_mut(),
//         );
//         if ok == 0 {
//             return Err(GetLastError());
//         }
//     }
//     Ok(())
// }

// fn main() {
//     let (pty_in_read, host_in_write) = create_win_pipe().expect("Lỗi tạo ống Input");
//     let (host_out_read, pty_out_write) = create_win_pipe().expect("Lỗi tạo ống Output");

//     unsafe {
//         let mut hpc: HPCON = zeroed();
//         let size = COORD { X: 80, Y: 25 };
//         if CreatePseudoConsole(size, pty_in_read, pty_out_write, 0, &mut hpc) != S_OK {
//             panic!("CreatePseudoConsole thất bại!");
//         }
//         CloseHandle(pty_in_read);
//         CloseHandle(pty_out_write);

//         // Khởi tạo danh sách thuộc tính và gắn ConPTY
//         let mut attr_size: usize = 0;
//         InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut attr_size);
//         let mut attr_buf = vec![0usize; attr_size.div_ceil(size_of::<usize>())];
//         let attr_list = attr_buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
//         if InitializeProcThreadAttributeList(attr_list, 1, 0, &mut attr_size) == 0 {
//             panic!("InitializeProcThreadAttributeList lỗi: {}", GetLastError());
//         }
//         if UpdateProcThreadAttribute(
//             attr_list,
//             0,
//             PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
//             hpc as *const c_void,
//             size_of::<HPCON>(),
//             null_mut(),
//             null_mut::<usize>() as _,
//         ) == 0
//         {
//             panic!("UpdateProcThreadAttribute lỗi: {}", GetLastError());
//         }

//         let mut si_ex: STARTUPINFOEXW = zeroed();
//         si_ex.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
//         si_ex.lpAttributeList = attr_list;

//         // 1. Mở phiên cmd.exe tương tác thật (không còn cờ /C)
//         let mut cmd_line: Vec<u16> = "cmd.exe\0".encode_utf16().collect();
//         let mut pi: PROCESS_INFORMATION = zeroed();
//         if CreateProcessW(
//             null(),
//             cmd_line.as_mut_ptr(),
//             null(),
//             null(),
//             0,
//             EXTENDED_STARTUPINFO_PRESENT,
//             null(),
//             null(),
//             &si_ex.StartupInfo,
//             &mut pi,
//         ) == 0
//         {
//             panic!("CreateProcessW lỗi: {}", GetLastError());
//         }

//         // 2. Tạo thread riêng liên tục gọi ReadFile đọc dữ liệu từ ConPTY
//         // Ép HANDLE (*mut c_void) sang usize để truyền hợp lệ qua ranh giới thread của Rust
//         let out_read_raw = host_out_read as usize;
//         let reader_thread = thread::spawn(move || {
//             let mut buf = [0u8; 4096];
//             let mut total_bytes = 0usize;
//             let mut esc_count = 0usize;
//             let mut stdout = io::stdout();

//             loop {
//                 let mut bytes_read: u32 = 0;
//                 let ok = ReadFile(
//                     out_read_raw as HANDLE,
//                     buf.as_mut_ptr() as _,
//                     buf.len() as u32,
//                     &mut bytes_read,
//                     null_mut(),
//                 );
//                 if ok == 0 || bytes_read == 0 {
//                     break; // Ống đóng (EOF / Broken Pipe) -> thoát vòng đọc
//                 }

//                 let chunk = &buf[..bytes_read as usize];
//                 total_bytes += chunk.len();
//                 esc_count += chunk.iter().filter(|&&b| b == 0x1b).count();

//                 let _ = stdout.write_all(chunk);
//                 let _ = stdout.flush();
//             }
//             (total_bytes, esc_count)
//         });

//         // 3. Bơm lần lượt các lệnh vào phiên cmd.exe đang chạy (dùng \r\n làm phím Enter)
//         thread::sleep(Duration::from_millis(300));
//         write_pipe(host_in_write, b"echo Xin chao tu ConPTY!\r\n").unwrap();
//         thread::sleep(Duration::from_millis(300));
//         write_pipe(host_in_write, b"whoami\r\n").unwrap();
//         thread::sleep(Duration::from_millis(300));
//         write_pipe(host_in_write, b"exit\r\n").unwrap();

//         // 4. Đợi cmd.exe thoát hẳn
//         WaitForSingleObject(pi.hProcess, INFINITE);
//         let mut exit_code: u32 = 0;
//         GetExitCodeProcess(pi.hProcess, &mut exit_code);

//         // 5. [QUAN TRỌNG] Phải đóng ConPTY TRƯỚC khi join reader_thread!
//         // ClosePseudoConsole xả nốt buffer và đóng đầu ghi phía conhost -> ReadFile mới tự thoát
//         ClosePseudoConsole(hpc);
//         let (total_bytes, esc_count) = reader_thread.join().unwrap();

//         // 6. Dọn dẹp phần còn lại
//         DeleteProcThreadAttributeList(attr_list);
//         CloseHandle(pi.hThread);
//         CloseHandle(pi.hProcess);
//         CloseHandle(host_in_write);
//         CloseHandle(host_out_read);

//         println!("\n==========================================");
//         println!("[OK] cmd.exe thoát với Exit Code = {}", exit_code);
//         println!(
//             "[OK] Đã đọc {} bytes | Bắt được {} chuỗi điều khiển ANSI (0x1B)",
//             total_bytes, esc_count
//         );
//     }
// }

// // 3 chi tiết hệ thống đắt giá ở Bước 3:Tại sao phải ép host_out_read as usize khi đưa vào thread::spawn: Trong windows-sys 0.59, HANDLE được định nghĩa là con trỏ thô *mut c_void. Rust chặn gửi con trỏ thô qua luồng khác vì không đảm bảo tính Send; ép sang usize rồi ép ngược về HANDLE bên trong luồng là cách chuẩn khi làm việc với Win32 Handle đa luồng.Thứ tự đóng sống còn (WaitForSingleObject $\rightarrow$ ClosePseudoConsole $\rightarrow$ reader_thread.join()): Kể cả khi cmd.exe đã thoát sau lệnh exit, tiến trình nền conhost.exe của Windows vẫn giữ mở ống output cho đến khi bạn gọi ClosePseudoConsole(hpc). Nếu gọi .join() trước ClosePseudoConsole, luồng đọc sẽ treo vĩnh viễn ở ReadFile.Số lượng byte 0x1B (ESC): Dù cmd.exe vốn là chương trình Console API cổ, ConPTY tự động dịch toàn bộ thao tác di chuyển con trỏ/xóa màn hình của nó thành chuỗi VT100/ANSI (\x1b[...). Đó chính là lý do bạn có thể truyền thẳng luồng byte này qua WebSocket/SSH lên trình duyệt hoặc terminal khác mà vẫn hiện đúng giao diện.

// --- Sang Bước 4: Bật Raw Mode + VT100 (SetConsoleMode) để biến win-pty thành terminal tương tác thật.
// Đọc kích thước cửa sổ PowerShell hiện tại (GetConsoleScreenBufferInfo) để cấp cho ConPTY đúng số cột/dòng thật thay vì fix cứng 80x25.

// Bật Raw Mode cho bàn phím & VT100 cho màn hình (SetConsoleMode) — tắt chế độ chờ Enter (ENABLE_LINE_INPUT), tắt tự in chữ (ENABLE_ECHO_INPUT), và bật ENABLE_VIRTUAL_TERMINAL_INPUT để các phím mũi tên, Tab, Ctrl+C biến thành mã byte chuẩn đẩy thẳng vào ConPTY.

// Dùng ConsoleGuard (RAII Drop) để tự động khôi phục lại chế độ cũ cho PowerShell ngay khi win-pty thoát (tránh làm hỏng terminal của bạn).

// use std::env;
// use std::ffi::c_void;
// use std::io::{self, Write};
// use std::mem::{size_of, zeroed};
// use std::ptr::{null, null_mut};
// use std::thread;
// use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, S_OK};
// use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};
// use windows_sys::Win32::System::Console::{
//     ClosePseudoConsole, CreatePseudoConsole, GetConsoleMode, GetConsoleScreenBufferInfo,
//     GetStdHandle, SetConsoleMode, CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, COORD,
//     ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT, ENABLE_VIRTUAL_TERMINAL_INPUT,
//     ENABLE_VIRTUAL_TERMINAL_PROCESSING, HPCON, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
// };
// use windows_sys::Win32::System::Pipes::CreatePipe;
// use windows_sys::Win32::System::Threading::{
//     CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
//     InitializeProcThreadAttributeList, UpdateProcThreadAttribute, WaitForSingleObject,
//     EXTENDED_STARTUPINFO_PRESENT, INFINITE, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
//     PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTUPINFOEXW,
// };

// // =========================================================================
// // KHỐI 1: BỘ BẢO VỆ CONSOLE (RAII)
// // Lưu lại cấu hình gốc của PowerShell trước khi đổi sang Raw Mode,
// // và tự động khôi phục lại khi chương trình kết thúc.
// // =========================================================================
// struct ConsoleGuard {
//     h_in: HANDLE,                // Handle bàn phím (stdin)
//     h_out: HANDLE,               // Handle màn hình (stdout)
//     orig_in_mode: CONSOLE_MODE,  // Bản sao lưu chế độ bàn phím cũ
//     orig_out_mode: CONSOLE_MODE, // Bản sao lưu chế độ màn hình cũ
// }

// impl ConsoleGuard {
//     fn enter_raw_mode() -> Self {
//         unsafe {
//             // 1. Lấy handle bàn phím & màn hình của cửa sổ hiện tại
//             let h_in = GetStdHandle(STD_INPUT_HANDLE);
//             let h_out = GetStdHandle(STD_OUTPUT_HANDLE);

//             // 2. Đọc và sao lưu chế độ hiện tại trước khi sửa
//             let mut orig_in_mode: CONSOLE_MODE = 0;
//             let mut orig_out_mode: CONSOLE_MODE = 0;
//             GetConsoleMode(h_in, &mut orig_in_mode);
//             GetConsoleMode(h_out, &mut orig_out_mode);

//             // 3. Chỉnh bàn phím sang Raw Mode bằng phép toán bit:
//             //    - Dùng `& !` để TẮT 3 cờ:
//             //      * ENABLE_LINE_INPUT     : Không đợi bấm Enter mới gửi
//             //      * ENABLE_ECHO_INPUT     : Không tự in chữ (để shell bên trong tự in)
//             //      * ENABLE_PROCESSED_INPUT: Không để Windows chặn Ctrl+C (gửi thành byte 0x03)
//             //    - Dùng `|` để BẬT cờ:
//             //      * ENABLE_VIRTUAL_TERMINAL_INPUT: Đổi phím mũi tên, Home, End thành mã ANSI
//             let raw_in = (orig_in_mode
//                 & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT))
//                 | ENABLE_VIRTUAL_TERMINAL_INPUT;
//             SetConsoleMode(h_in, raw_in);

//             // 4. Chỉnh màn hình: BẬT VT100 để hiểu được mã màu & di chuyển con trỏ từ ConPTY
//             let vt_out = orig_out_mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
//             SetConsoleMode(h_out, vt_out);

//             // 5. Trả về struct giữ các bản sao lưu
//             Self {
//                 h_in,
//                 h_out,
//                 orig_in_mode,
//                 orig_out_mode,
//             }
//         }
//     }
// }

// // Tự động chạy khi biến `_guard` bị hủy (cuối hàm main hoặc khi chương trình panic)
// impl Drop for ConsoleGuard {
//     fn drop(&mut self) {
//         unsafe {
//             SetConsoleMode(self.h_in, self.orig_in_mode);
//             SetConsoleMode(self.h_out, self.orig_out_mode);
//         }
//     }
// }

// // =========================================================================
// // KHỐI 2: CÁC HÀM PHỤ TRỢ WIN32
// // =========================================================================

// // Đọc kích thước (số cột x số dòng) thật của cửa sổ PowerShell đang mở
// fn get_terminal_size() -> COORD {
//     unsafe {
//         let h_out = GetStdHandle(STD_OUTPUT_HANDLE);
//         let mut csbi: CONSOLE_SCREEN_BUFFER_INFO = zeroed();
//         if GetConsoleScreenBufferInfo(h_out, &mut csbi) != 0 {
//             let cols = csbi.srWindow.Right - csbi.srWindow.Left + 1;
//             let rows = csbi.srWindow.Bottom - csbi.srWindow.Top + 1;
//             return COORD { X: cols, Y: rows };
//         }
//         COORD { X: 80, Y: 25 } // Dự phòng nếu không đọc được
//     }
// }

// // Tạo 1 cặp ống truyền dữ liệu 1 chiều: (đầu_đọc, đầu_ghi)
// fn create_win_pipe() -> Result<(HANDLE, HANDLE), u32> {
//     unsafe {
//         let mut read_h: HANDLE = zeroed();
//         let mut write_h: HANDLE = zeroed();
//         if CreatePipe(&mut read_h, &mut write_h, null(), 0) == 0 {
//             return Err(GetLastError());
//         }
//         Ok((read_h, write_h))
//     }
// }

// // =========================================================================
// // KHỐI 3: HÀM CHÍNH — KHỞI TẠO CONPTY, PHÓNG SHELL VÀ CHẠY 2 LUỒNG I/O
// // =========================================================================
// fn main() {
//     // Lấy tên shell từ tham số dòng lệnh (vd: `cargo run -- powershell.exe`), mặc định là `cmd.exe`
//     let shell_cmd = env::args().nth(1).unwrap_or_else(|| "cmd.exe".to_string());

//     // Tạo 2 cặp ống nối Host <-> ConPTY
//     let (pty_in_read, host_in_write) = create_win_pipe().expect("Lỗi tạo ống Input");
//     let (host_out_read, pty_out_write) = create_win_pipe().expect("Lỗi tạo ống Output");

//     // Bật Raw Mode (giữ biến `_guard` sống đến hết main để cuối hàm mới tự khôi phục)
//     let _guard = ConsoleGuard::enter_raw_mode();
//     let term_size = get_terminal_size();

//     unsafe {
//         // --- 3.1. Khởi tạo ConPTY với kích thước cửa sổ thật ---
//         let mut hpc: HPCON = zeroed();
//         if CreatePseudoConsole(term_size, pty_in_read, pty_out_write, 0, &mut hpc) != S_OK {
//             panic!("CreatePseudoConsole thất bại!");
//         }
//         // Đóng 2 đầu ống phía PTY vì ConPTY đã tự giữ bản sao bên trong
//         CloseHandle(pty_in_read);
//         CloseHandle(pty_out_write);

//         // --- 3.2. Gắn ConPTY vào Attribute List để chuẩn bị phóng tiến trình ---
//         let mut attr_size: usize = 0;
//         InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut attr_size);
//         let mut attr_buf = vec![0usize; attr_size.div_ceil(size_of::<usize>())];
//         let attr_list = attr_buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;

//         if InitializeProcThreadAttributeList(attr_list, 1, 0, &mut attr_size) == 0 {
//             panic!("InitializeProcThreadAttributeList lỗi: {}", GetLastError());
//         }
//         if UpdateProcThreadAttribute(
//             attr_list,
//             0,
//             PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
//             hpc as *const c_void,
//             size_of::<HPCON>(),
//             null_mut(),
//             null_mut::<usize>() as _,
//         ) == 0
//         {
//             panic!("UpdateProcThreadAttribute lỗi: {}", GetLastError());
//         }

//         // --- 3.3. Phóng tiến trình shell (cmd.exe / powershell.exe) vào trong ConPTY ---
//         let mut si_ex: STARTUPINFOEXW = zeroed();
//         si_ex.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
//         si_ex.lpAttributeList = attr_list;

//         let mut cmd_line: Vec<u16> = format!("{}\0", shell_cmd).encode_utf16().collect();
//         let mut pi: PROCESS_INFORMATION = zeroed();
//         if CreateProcessW(
//             null(),
//             cmd_line.as_mut_ptr(),
//             null(),
//             null(),
//             0,
//             EXTENDED_STARTUPINFO_PRESENT,
//             null(),
//             null(),
//             &si_ex.StartupInfo,
//             &mut pi,
//         ) == 0
//         {
//             panic!("CreateProcessW lỗi: {}", GetLastError());
//         }

//         // --- 3.4. Luồng phụ 1 (Reader): Đọc màn hình từ ConPTY -> In ra PowerShell ---
//         let out_read_raw = host_out_read as usize;
//         let reader_thread = thread::spawn(move || {
//             let mut buf = [0u8; 4096];
//             let mut stdout = io::stdout();
//             loop {
//                 let mut bytes_read: u32 = 0;
//                 let ok = ReadFile(
//                     out_read_raw as HANDLE,
//                     buf.as_mut_ptr() as _,
//                     buf.len() as u32,
//                     &mut bytes_read,
//                     null_mut(),
//                 );
//                 if ok == 0 || bytes_read == 0 {
//                     break; // Ống đóng -> thoát luồng đọc
//                 }
//                 let _ = stdout.write_all(&buf[..bytes_read as usize]);
//                 let _ = stdout.flush();
//             }
//         });

//         // --- 3.5. Luồng phụ 2 (Writer): Đọc phím Raw từ bàn phím -> Bơm vào ConPTY ---
//         let stdin_raw = GetStdHandle(STD_INPUT_HANDLE) as usize;
//         let in_write_raw = host_in_write as usize;
//         thread::spawn(move || {
//             let mut buf = [0u8; 1024];
//             loop {
//                 let mut bytes_read: u32 = 0;
//                 let ok = ReadFile(
//                     stdin_raw as HANDLE,
//                     buf.as_mut_ptr() as _,
//                     buf.len() as u32,
//                     &mut bytes_read,
//                     null_mut(),
//                 );
//                 if ok == 0 || bytes_read == 0 {
//                     break;
//                 }
//                 let mut written: u32 = 0;
//                 let ok_w = WriteFile(
//                     in_write_raw as HANDLE,
//                     buf.as_ptr() as _,
//                     bytes_read,
//                     &mut written,
//                     null_mut(),
//                 );
//                 if ok_w == 0 {
//                     break;
//                 }
//             }
//         });

//         // --- 3.6. Luồng chính đứng đợi cho tới khi bạn gõ `exit` trong shell ---
//         WaitForSingleObject(pi.hProcess, INFINITE);
//         let mut exit_code: u32 = 0;
//         GetExitCodeProcess(pi.hProcess, &mut exit_code);

//         // --- 3.7. Đóng ConPTY trước để giải phóng luồng đọc, rồi dọn sạch Handle ---
//         ClosePseudoConsole(hpc);
//         let _ = reader_thread.join();

//         DeleteProcThreadAttributeList(attr_list);
//         CloseHandle(pi.hThread);
//         CloseHandle(pi.hProcess);
//         CloseHandle(host_in_write);
//         CloseHandle(host_out_read);

//         // Chủ động gọi Drop sớm để trả lại PowerShell về bình thường trước khi in dòng cuối
//         drop(_guard);
//         println!(
//             "\n[win-pty] Phiên '{}' đã thoát (Exit Code = {}).",
//             shell_cmd, exit_code
//         );
//     }
// }

// --- Sang Bước 5 (Bước cuối của win-pty): Tự động Resize cửa sổ theo thời gian thực (ResizePseudoConsole) & Đóng gói win-pty.exe.

// Cơ chế ở Bước 5:Khi bạn kéo giãn hoặc thu nhỏ cửa sổ terminal, nếu không báo lại cho ConPTY thì chữ sẽ bị vỡ dòng. Ta thêm một luồng theo dõi kích thước (Resize Monitor Thread) chạy cực nhẹ (mỗi 100ms kiểm tra GetConsoleScreenBufferInfo 1 lần):Nếu số cột/dòng thay đổi $\rightarrow$ gọi ngay ResizePseudoConsole(hpc, new_size).Dùng cờ Arc<AtomicBool> để tắt luồng này gọn gàng ngay khi shell con kết thúc.(Cách này giữ nguyên luồng ReadFile + ENABLE_VIRTUAL_TERMINAL_INPUT nên không làm hỏng phím mũi tên hay tiếng Việt UTF-8).

use std::env;
use std::ffi::c_void;
use std::io::{self, Write};
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, S_OK};
use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows_sys::Win32::System::Console::{
    ClosePseudoConsole, CreatePseudoConsole, GetConsoleMode, GetConsoleScreenBufferInfo,
    GetStdHandle, ResizePseudoConsole, SetConsoleMode, CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO,
    COORD, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
    ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, HPCON, STD_INPUT_HANDLE,
    STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
    InitializeProcThreadAttributeList, UpdateProcThreadAttribute, WaitForSingleObject,
    EXTENDED_STARTUPINFO_PRESENT, INFINITE, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTUPINFOEXW,
};

// =========================================================================
// KHỐI 1: BỘ BẢO VỆ CONSOLE (RAII)
// =========================================================================
struct ConsoleGuard {
    h_in: HANDLE,
    h_out: HANDLE,
    orig_in_mode: CONSOLE_MODE,
    orig_out_mode: CONSOLE_MODE,
}

impl ConsoleGuard {
    fn enter_raw_mode() -> Self {
        unsafe {
            let h_in = GetStdHandle(STD_INPUT_HANDLE);
            let h_out = GetStdHandle(STD_OUTPUT_HANDLE);

            let mut orig_in_mode: CONSOLE_MODE = 0;
            let mut orig_out_mode: CONSOLE_MODE = 0;
            GetConsoleMode(h_in, &mut orig_in_mode);
            GetConsoleMode(h_out, &mut orig_out_mode);

            let raw_in = (orig_in_mode
                & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT))
                | ENABLE_VIRTUAL_TERMINAL_INPUT;
            SetConsoleMode(h_in, raw_in);

            let vt_out = orig_out_mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
            SetConsoleMode(h_out, vt_out);

            Self {
                h_in,
                h_out,
                orig_in_mode,
                orig_out_mode,
            }
        }
    }
}

impl Drop for ConsoleGuard {
    fn drop(&mut self) {
        unsafe {
            SetConsoleMode(self.h_in, self.orig_in_mode);
            SetConsoleMode(self.h_out, self.orig_out_mode);
        }
    }
}

// =========================================================================
// KHỐI 2: CÁC HÀM PHỤ TRỢ WIN32
// =========================================================================
fn get_terminal_size() -> COORD {
    unsafe {
        let h_out = GetStdHandle(STD_OUTPUT_HANDLE);
        let mut csbi: CONSOLE_SCREEN_BUFFER_INFO = zeroed();
        if GetConsoleScreenBufferInfo(h_out, &mut csbi) != 0 {
            let cols = csbi.srWindow.Right - csbi.srWindow.Left + 1;
            let rows = csbi.srWindow.Bottom - csbi.srWindow.Top + 1;
            return COORD { X: cols, Y: rows };
        }
        COORD { X: 80, Y: 25 }
    }
}

fn create_win_pipe() -> Result<(HANDLE, HANDLE), u32> {
    unsafe {
        let mut read_h: HANDLE = zeroed();
        let mut write_h: HANDLE = zeroed();
        if CreatePipe(&mut read_h, &mut write_h, null(), 0) == 0 {
            return Err(GetLastError());
        }
        Ok((read_h, write_h))
    }
}

// =========================================================================
// KHỐI 3: HÀM CHÍNH — CONPTY + 3 LUỒNG (READER, WRITER, RESIZE MONITOR)
// =========================================================================
fn main() {
    // Cho phép chạy: `win-pty.exe` hoặc `win-pty.exe powershell.exe`
    let shell_cmd = env::args().nth(1).unwrap_or_else(|| "cmd.exe".to_string());

    let (pty_in_read, host_in_write) = create_win_pipe().expect("Lỗi tạo ống Input");
    let (host_out_read, pty_out_write) = create_win_pipe().expect("Lỗi tạo ống Output");

    let _guard = ConsoleGuard::enter_raw_mode();
    let initial_size = get_terminal_size();

    unsafe {
        // --- 3.1. Tạo ConPTY ---
        let mut hpc: HPCON = zeroed();
        if CreatePseudoConsole(initial_size, pty_in_read, pty_out_write, 0, &mut hpc) != S_OK {
            panic!("CreatePseudoConsole thất bại!");
        }
        CloseHandle(pty_in_read);
        CloseHandle(pty_out_write);

        // --- 3.2. Gắn ConPTY vào Attribute List ---
        let mut attr_size: usize = 0;
        InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut attr_size);
        let mut attr_buf = vec![0usize; attr_size.div_ceil(size_of::<usize>())];
        let attr_list = attr_buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;

        if InitializeProcThreadAttributeList(attr_list, 1, 0, &mut attr_size) == 0 {
            panic!("InitializeProcThreadAttributeList lỗi: {}", GetLastError());
        }
        if UpdateProcThreadAttribute(
            attr_list,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            hpc as *const c_void,
            size_of::<HPCON>(),
            null_mut(),
            null_mut::<usize>() as _,
        ) == 0
        {
            panic!("UpdateProcThreadAttribute lỗi: {}", GetLastError());
        }

        // --- 3.3. Phóng tiến trình shell ---
        let mut si_ex: STARTUPINFOEXW = zeroed();
        si_ex.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        si_ex.lpAttributeList = attr_list;

        let mut cmd_line: Vec<u16> = format!("{}\0", shell_cmd).encode_utf16().collect();
        let mut pi: PROCESS_INFORMATION = zeroed();
        if CreateProcessW(
            null(),
            cmd_line.as_mut_ptr(),
            null(),
            null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT,
            null(),
            null(),
            &si_ex.StartupInfo,
            &mut pi,
        ) == 0
        {
            panic!("CreateProcessW lỗi: {}", GetLastError());
        }

        // --- 3.4. [MỚI] Luồng phụ 0: Theo dõi kéo giãn cửa sổ -> gọi ResizePseudoConsole ---
        let running = Arc::new(AtomicBool::new(true));
        let running_resize = Arc::clone(&running);
        let resize_thread = thread::spawn(move || {
            let mut last_size = initial_size;
            while running_resize.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(100));
                let cur_size = get_terminal_size();
                if cur_size.X != last_size.X || cur_size.Y != last_size.Y {
                    ResizePseudoConsole(hpc, cur_size);
                    last_size = cur_size;
                }
            }
        });

        // --- 3.5. Luồng phụ 1 (Reader): ConPTY -> Màn hình ---
        let out_read_raw = host_out_read as usize;
        let reader_thread = thread::spawn(move || {
            let mut buf = [0u8; 4096];
            let mut stdout = io::stdout();
            loop {
                let mut bytes_read: u32 = 0;
                let ok = ReadFile(
                    out_read_raw as HANDLE,
                    buf.as_mut_ptr() as _,
                    buf.len() as u32,
                    &mut bytes_read,
                    null_mut(),
                );
                if ok == 0 || bytes_read == 0 {
                    break;
                }
                let _ = stdout.write_all(&buf[..bytes_read as usize]);
                let _ = stdout.flush();
            }
        });

        // --- 3.6. Luồng phụ 2 (Writer): Bàn phím Raw -> ConPTY ---
        let stdin_raw = GetStdHandle(STD_INPUT_HANDLE) as usize;
        let in_write_raw = host_in_write as usize;
        thread::spawn(move || {
            let mut buf = [0u8; 1024];
            loop {
                let mut bytes_read: u32 = 0;
                let ok = ReadFile(
                    stdin_raw as HANDLE,
                    buf.as_mut_ptr() as _,
                    buf.len() as u32,
                    &mut bytes_read,
                    null_mut(),
                );
                if ok == 0 || bytes_read == 0 {
                    break;
                }
                let mut written: u32 = 0;
                let ok_w = WriteFile(
                    in_write_raw as HANDLE,
                    buf.as_ptr() as _,
                    bytes_read,
                    &mut written,
                    null_mut(),
                );
                if ok_w == 0 {
                    break;
                }
            }
        });

        // --- 3.7. Đợi shell con kết thúc ---
        WaitForSingleObject(pi.hProcess, INFINITE);
        let mut exit_code: u32 = 0;
        GetExitCodeProcess(pi.hProcess, &mut exit_code);

        // --- 3.8. Tắt luồng Resize TRƯỚC khi đóng ConPTY để tránh gọi Resize vào handle đã đóng ---
        running.store(false, Ordering::Relaxed);
        let _ = resize_thread.join();

        ClosePseudoConsole(hpc);
        let _ = reader_thread.join();

        DeleteProcThreadAttributeList(attr_list);
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
        CloseHandle(host_in_write);
        CloseHandle(host_out_read);

        drop(_guard);
        println!(
            "\n[win-pty] Phiên '{}' đã thoát (Exit Code = {}).",
            shell_cmd, exit_code
        );
    }
}

//
// Chạy thử:

// PowerShell

// cargo run -- powershell.exe
// Thử gõ dir rồi kéo co/giãn cạnh cửa sổ PowerShell — bạn sẽ thấy văn bản và con trỏ bên trong tự động dàn lại theo chiều rộng mới.

// Đóng gói file chạy độc lập siêu nhẹ:

// PowerShell

// cargo build --release
// Thành phẩm nằm tại target\release\win-pty.exe (chỉ vài trăm KB, không phụ thuộc bất kỳ thư viện ngoài nào).
