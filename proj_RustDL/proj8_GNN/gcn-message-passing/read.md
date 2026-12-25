Bước 2: Code hoàn chỉnh (src/main.rs)
Dự án này hiện thực cả hai kiến trúc cốt lõi của GNN theo cơ chế Message Passing trên cùng một bài toán kinh điển: Phân loại nút bán giám sát (Semi-Supervised Node Classification) trên đồ thị 2 cộng đồng (kiểu Zachary's Karate Club 12 nút).

Điểm hay của bài test này: chỉ có đúng 2 nút được gắn nhãn (nút 0 thuộc cộng đồng 0, nút 11 thuộc cộng đồng 1). Nhờ truyền tin dọc theo các cạnh thưa (edge list), cả GCN và GAT đều lan truyền thông tin ra toàn đồ thị để phân loại chính xác 100% các nút còn lại chưa từng có nhãn.