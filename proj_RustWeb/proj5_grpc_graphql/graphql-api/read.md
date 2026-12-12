Sang Project 9 (Nhóm 5): graphql-api (async-graphql + axum).

Khác với REST (mỗi endpoint trả một cục JSON cố định) hay gRPC (nhị phân cho giao tiếp nội bộ), GraphQL chỉ dùng 1 endpoint duy nhất (/graphql) và cho phép Client chọn chính xác những trường cần lấy. async-graphql còn tích hợp sẵn giao diện GraphiQL để bạn gõ thử truy vấn ngay trên trình duyệt.

Lộ trình 3 bước:

Bước 1: Dựng server axum + async-graphql với Query (nodes, node(id)) và mở giao diện GraphiQL.

Bước 2: Thêm Mutation (addNode, toggleNode, deleteNode) lưu dữ liệu trong Arc<Mutex<AppState>>.

Bước 3: Thêm Nested Resolver (truy vấn lồng nhau: mỗi Node tự kéo danh sách tasks con) để thấy điểm mạnh thật sự của GraphQL.