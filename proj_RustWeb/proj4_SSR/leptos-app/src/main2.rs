// Sang Bước 2: Quản lý danh sách Node reactive với <For>, Form nhập liệu và bộ lọc trạng thái hoàn toàn bằng Rust.

use leptos::ev::SubmitEvent; // [M] Kiểu sự kiện khi bấm Submit form
use leptos::prelude::*;

#[derive(Clone, Debug, PartialEq)] // [M] Dữ liệu 1 Node trong danh sách
struct NodeItem {
    id: usize,    // [M] Mã định danh duy nhất
    name: String, // [M] Tên node / máy trạm
    online: bool, // [M] Trạng thái hoạt động
}

#[component]
fn App() -> impl IntoView {
    let (nodes, set_nodes) = signal(vec![
        // [M] Signal lưu danh sách Node reactive
        NodeItem {
            id: 1,
            name: "worker-win-01".into(),
            online: true,
        },
        NodeItem {
            id: 2,
            name: "worker-linux-02".into(),
            online: true,
        },
        NodeItem {
            id: 3,
            name: "edge-esp32-03".into(),
            online: false,
        },
    ]);
    let (next_id, set_next_id) = signal(4_usize); // [M] Bộ đếm tự tăng ID
    let (new_name, set_new_name) = signal(String::new()); // [M] Giá trị ô input
    let (filter, set_filter) = signal("all"); // [M] Bộ lọc: "all" | "online" | "offline"

    let add_node = move |ev: SubmitEvent| {
        // [M] Xử lý thêm Node mới từ Form
        ev.prevent_default(); // [M] Chặn trình duyệt reload trang khi submit
        let name = new_name.get().trim().to_string();
        if name.is_empty() {
            return;
        }
        let id = next_id.get();
        set_next_id.set(id + 1);
        set_nodes.update(|list| {
            list.push(NodeItem {
                id,
                name,
                online: true,
            }); // [M] Đẩy Node mới vào Signal -> UI tự cập nhật
        });
        set_new_name.set(String::new()); // [M] Xóa trắng ô input sau khi thêm
    };

    let toggle_node = move |id: usize| {
        // [M] Đổi trạng thái Online <-> Offline
        set_nodes.update(|list| {
            if let Some(n) = list.iter_mut().find(|n| n.id == id) {
                n.online = !n.online;
            }
        });
    };

    let delete_node = move |id: usize| {
        // [M] Xóa Node theo ID
        set_nodes.update(|list| list.retain(|n| n.id != id));
    };

    let filtered_nodes = move || {
        // [M] Danh sách tự tính lại mỗi khi nodes hoặc filter đổi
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

    let online_count = move || nodes.get().iter().filter(|n| n.online).count(); // [M] Đếm số Node đang Online

    view! {
        <h2>"Leptos Node Manager - Buoc 2"</h2>
        <p>
            "Tong so: " <strong>{move || nodes.get().len()}</strong>
            " | Online: " <strong class="online">{online_count}</strong>
        </p>

        <form on:submit=add_node> // [M] Gắn handler submit vào Form
            <input
                type="text"
                placeholder="Nhap ten node moi (vd: worker-pi-04)"
                prop:value=move || new_name.get() // [M] Ràng buộc 2 chiều với signal new_name
                on:input=move |ev| set_new_name.set(event_target_value(&ev)) // [M] Cập nhật signal khi gõ phím
            />
            <button type="submit">"Them Node"</button>
        </form>

        <div class="filters"> // [M] Thanh nút lọc trạng thái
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
                <For // [M] Component lặp hiệu năng cao của Leptos (chỉ cập nhật đúng dòng thay đổi)
                    each=filtered_nodes
                    key=|node| (node.id, node.online) // [M] Dùng (id, online) làm key để tự vẽ lại dòng khi đổi trạng thái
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

// 3. Kiểm tra
// Nếu terminal vẫn đang chạy trunk serve --port 8091, chỉ cần lưu file là trunk tự biên dịch lại và tự reload trình duyệt tại [http://127.0.0.1:8091](http://127.0.0.1:8091). Thử thêm node, bấm Doi trang thai, bấm lọc Chi Online / Chi Offline và Xoa.
