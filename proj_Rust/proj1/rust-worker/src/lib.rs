pub mod protocol;

//Trong dự án Rust có cả src/main.rs lẫn src/bin/master.rs, hai file này chạy độc lập và không tự nhìn thấy code của nhau. File src/lib.rs đóng vai trò thư viện nội bộ của dự án (rust_worker), dòng pub mod protocol; mở công khai file src/protocol.rs để cả Master và Worker cùng use rust_worker::protocol::Packet; được.
