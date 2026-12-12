use serde::{Deserialize, Serialize}; // [M] Chuyển đổi qua lại giữa struct Rust và JSON

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)] // [M] Struct dùng chung 2 đầu
pub struct NodeItem {
    pub id: usize,
    pub name: String,
    pub online: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)] // [M] Payload gửi lên khi tạo Node mới
pub struct CreateNodeReq {
    pub name: String,
}
