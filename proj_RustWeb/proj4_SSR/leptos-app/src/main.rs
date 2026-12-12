// Sang Bước 3 (bước cuối của Nhóm 4): Full-stack Rust — Dùng chung struct giữa Frontend Leptos (WASM) và Backend Axum.

// Ở bước 2, dữ liệu chỉ nằm trên RAM trình duyệt (bấm F5 là mất). Bây giờ ta tách kiến trúc chuẩn Full-stack Rust ngay trong cùng 1 project:

// src/lib.rs: Chứa các struct dùng chung (NodeItem, CreateNodeReq) cho cả Frontend và Backend (đổi tên trường là cả 2 đầu báo lỗi ngay lúc compile).

// src/bin/server.rs: Backend axum chạy native ở cổng 8092, giữ dữ liệu thật trên server.

// src/main.rs: Frontend Leptos (WASM) gọi API qua gloo-net.

// Trunk.toml: Tự động chuyển tiếp (proxy) mọi request /api/* từ cổng 8091

use gloo_net::http::Request; // [M] Gửi HTTP GET/POST/DELETE từ WASM
use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local; // [M] Chạy hàm async bên trong trình duyệt (WASM)
use leptos_app::{CreateNodeReq, NodeItem}; // [M] Dùng chung struct với Backend

#[component]
fn App() -> impl IntoView {
    let (nodes, set_nodes) = signal(Vec::<NodeItem>::new()); // [M] Khởi tạo rỗng, chờ tải từ Backend
    let (status, set_status) = signal("Dang tai du lieu tu Backend Rust...".to_string()); // [M] Hiện trạng thái gọi API
    let (new_name, set_new_name) = signal(String::new());
    let (filter, set_filter) = signal("all");

    // [M] Tự động gọi GET /api/nodes ngay khi mở trang
    Effect::new(move |_| {
        spawn_local(async move {
            match Request::get("/api/nodes").send().await {
                Ok(resp) => {
                    if let Ok(list) = resp.json::<Vec<NodeItem>>().await {
                        set_nodes.set(list);
                        set_status.set("Da dong bo voi Backend Axum (F5 khong mat du lieu).".into());
                    }
                }
                Err(_) => set_status.set("Loi: chua bat Backend server (port 8092)!".into()),
            }
        });
    });

    let add_node = move |ev: SubmitEvent| {
        ev.prevent_default();
        let name = new_name.get().trim().to_string();
        if name.is_empty() {
            return;
        }
        set_new_name.set(String::new());
        spawn_local(async move { // [M] Gửi POST /api/nodes lên Backend
            if let Ok(req) = Request::post("/api/nodes").json(&CreateNodeReq { name }) {
                if let Ok(resp) = req.send().await {
                    if let Ok(list) = resp.json::<Vec<NodeItem>>().await {
                        set_nodes.set(list); // [M] Cập nhật lại Signal từ dữ liệu Backend trả về
                    }
                }
            }
        });
    };

    let toggle_node = move |id: usize| {
        spawn_local(async move { // [M] Gửi POST /api/nodes/{id}/toggle
            if let Ok(resp) = Request::post(&format!("/api/nodes/{id}/toggle")).send().await {
                if let Ok(list) = resp.json::<Vec<NodeItem>>().await {
                    set_nodes.set(list);
                }
            }
        });
    };

    let delete_node = move |id: usize| {
        spawn_local(async move { // [M] Gửi DELETE /api/nodes/{id}
            if let Ok(resp) = Request::delete(&format!("/api/nodes/{id}")).send().await {
                if let Ok(list) = resp.json::<Vec<NodeItem>>().await {
                    set_nodes.set(list);
                }
            }
        });
    };

    let filtered_nodes = move || {
        let current = filter.get();
        nodes
            .get()
            .into_iter()
            .filter(|n| match current {
                "online" => n.online,
                "offline" => !n.online,
                _ => true,
            })
            .collect::<Vec<_>>()
    };

    let online_count = move || nodes.get().iter().filter(|n| n.online).count();

    view! {
        <h2>"Leptos + Axum Full-stack Rust - Buoc 3"</h2>
        <p><em>{move || status.get()}</em></p> // [M] Hiển thị trạng thái kết nối Backend
        <p>
            "Tong so: " <strong>{move || nodes.get().len()}</strong>
            " | Online: " <strong class="online">{online_count}</strong>
        </p>

        <form on:submit=add_node>
            <input
                type="text"
                placeholder="Nhap ten node moi (luu tren Backend Rust)"
                prop:value=move || new_name.get()
                on:input=move |ev| set_new_name.set(event_target_value(&ev))
            />
            <button type="submit">"Them Node"</button>
        </form>

        <div class="filters">
            <button on:click=move |_| set_filter.set("all")>"Tat ca"</button>
            <button on:click=move |_| set_filter.set("online")>"Chi Online"</button>
            <button on:click=move |_| set_filter.set("offline")>"Chi Offline"</button>
        </div>

        <table>
            <thead>
                <tr>
                    <th>"ID"</th>
                    <th>"Node"</th>
                    <th>"Trang thai"</th>
                    <th>"Thao tac"</th>
                </tr>
            </thead>
            <tbody>
                <For
                    each=filtered_nodes
                    key=|node| (node.id, node.online)
                    children=move |node| {
                        let id = node.id;
                        view! {
                            <tr>
                                <td>"#" {id}</td>
                                <td>{node.name}</td>
                                <td class=if node.online { "online" } else { "offline" }>
                                    {if node.online { "ONLINE" } else { "OFFLINE" }}
                                </td>
                                <td>
                                    <button on:click=move |_| toggle_node(id)>"Doi trang thai"</button>
                                    " "
                                    <button on:click=move |_| delete_node(id)>"Xoa"</button>
                                </td>
                            </tr>
                        }
                    }
                />
            </tbody>
        </table>
    }
}

fn main() {
    mount_to_body(App);
}

// 6. Chạy 2 đầu và kiểm tra
// Mở 2 cửa sổ PowerShell tại thư mục leptos-app:

// Cửa sổ 1 (chạy Backend Axum):

// PowerShell


// cargo run --bin server
// Cửa sổ 2 (chạy Frontend Leptos — tắt bản cũ đi rồi bật lại để trunk nạp Trunk.toml):

// PowerShell


// trunk serve --port 8091
// Mở [http://127.0.0.1:8091](http://127.0.0.1:8091), thêm vài node mới, đổi trạng thái rồi bấm F5 tải lại trang — dữ liệu vẫn giữ nguyên vì đã lưu thẳng trên Backend Rust.
