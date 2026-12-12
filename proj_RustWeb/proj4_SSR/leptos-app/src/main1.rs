use leptos::prelude::*; // Nhập các macro và kiểu cốt lõi: component, view!, signal, mount_to_body

#[component] // Đánh dấu hàm này là một UI Component của Leptos
fn App() -> impl IntoView {
    // Tạo Reactive Signal (giống useState trong React):
    // count để đọc giá trị, set_count để cập nhật -> giao diện tự đổi đúng chỗ dùng count
    let (count, set_count) = signal(0);

    // Derived signal: tự động tính lại mỗi khi count thay đổi
    let double_count = move || count.get() * 2;

    view! { // Viết thẳng HTML bên trong Rust (được kiểm tra lỗi cú pháp ngay lúc compile)
        <h2>"Leptos Reactive - Buoc 1"</h2>
        <div class="box">
            <p>"Gia tri hien tai: " <strong>{move || count.get()}</strong></p>
            <p>"Nhan doi (tu dong tinh): " <strong>{double_count}</strong></p>

            <button on:click=move |_| set_count.update(|n| *n += 1)>
                "+1 Tang"
            </button>
            <button on:click=move |_| set_count.update(|n| *n -= 1)>
                "-1 Giam"
            </button>
            <button on:click=move |_| set_count.set(0)>
                "Reset"
            </button>
        </div>
    }
}

fn main() {
    mount_to_body(App); // Gắn component App vào thẻ <body> của index.html
}

// 6. Chạy và kiểm tra
// PowerShell

// trunk serve --port 8091
// Mở trình duyệt tại [http://127.0.0.1:8091](http://127.0.0.1:8091), bấm thử các nút +1, -1, Reset. Điểm tiện của trunk là từ giờ mỗi lần bạn lưu file src/main.rs, trình duyệt sẽ tự build lại và tự reload.
