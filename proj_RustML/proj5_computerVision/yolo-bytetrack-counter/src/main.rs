// Sang Bước 2 (bước cuối của yolo-bytetrack-counter): tự cài đặt thuật toán ByteTrack (Kalman Filter + Ghép cặp IoU 2 tầng High/Low score) và Line Crossing Counter (đếm người/xe cắt qua vạch theo 2 chiều IN / OUT).

// Trước khi đọc code, bạn chỉ cần nắm 3 bí quyết cốt lõi của ByteTrack:

// Bộ lọc Kalman vận tốc đều (Constant Velocity Kalman Filter):
// Mỗi đối tượng đang theo dõi (Track) lưu trạng thái vị trí (cx, cy), kích thước (w, h) và vận tốc (vx, vy).
// Đầu mỗi frame mới, Kalman dự đoán trước vị trí mới cx += vx, cy += vy. Khi có khung YOLO khớp, nó trộn giữa dự đoán và đo đạc thực tế để làm mượt quỹ đạo và ước lượng lại vận tốc.
// Ghép cặp 2 tầng (điểm ăn tiền nhất của ByteTrack so với SORT/DeepSORT):
// Chia khung YOLO thành 2 nhóm: high_dets (score >= 0.5) và low_dets (0.1 <= score < 0.5).
// Tầng 1: Ghép các Track đang hoạt động với high_dets theo độ chồng lấn IoU.
// Tầng 2 (Giải cứu khi bị che khuất): Những Track chưa ghép được ở Tầng 1 sẽ được đem ghép tiếp với low_dets. Nhờ vậy, khi người/xe bị che khuất một phần khiến độ tự tin YOLO tụt xuống 0.22, ByteTrack vẫn giữ nguyên track_id cũ chứ không bị đứt dấu hay cấp ID mới!
// Đếm qua vạch 2 chiều (Line Crossing Counter):
// Đặt vạch đếm nằm ngang tại y = line_y (vd: y = 360.0).
// Theo dõi tâm cy của từng track_id qua 2 frame liên tiếp (prev_cy $\rightarrow$ curr_cy):
// prev_cy < line_y và curr_cy >= line_y $\rightarrow$ IN (+1) (đi từ trên xuống).
// prev_cy > line_y và curr_cy <= line_y $\rightarrow$ OUT (+1) (đi từ dưới lên).
// Mỗi track_id được đánh dấu counted = true ngay khi qua vạch để đảm bảo không bao giờ đếm trùng 2 lần.

use std::collections::HashSet;

// =========================================================================
// PHẦN 1: CẤU TRÚC KHUNG HÌNH (DETECTION) & TÍNH IOU
// =========================================================================
#[derive(Debug, Clone)]
pub struct Detection {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
    pub score: f32,
    pub class_id: usize,
}

impl Detection {
    pub fn from_center(cx: f32, cy: f32, w: f32, h: f32, score: f32, class_id: usize) -> Self {
        Self {
            x1: cx - w * 0.5,
            y1: cy - h * 0.5,
            x2: cx + w * 0.5,
            y2: cy + h * 0.5,
            score,
            class_id,
        }
    }

    pub fn center(&self) -> (f32, f32) {
        ((self.x1 + self.x2) * 0.5, (self.y1 + self.y2) * 0.5)
    }

    pub fn size(&self) -> (f32, f32) {
        ((self.x2 - self.x1).max(0.0), (self.y2 - self.y1).max(0.0))
    }

    pub fn area(&self) -> f32 {
        let (w, h) = self.size();
        w * h
    }

    pub fn iou(&self, other: &Detection) -> f32 {
        let inter_x1 = self.x1.max(other.x1);
        let inter_y1 = self.y1.max(other.y1);
        let inter_x2 = self.x2.min(other.x2);
        let inter_y2 = self.y2.min(other.y2);

        let inter_area = (inter_x2 - inter_x1).max(0.0) * (inter_y2 - inter_y1).max(0.0);
        let union_area = self.area() + other.area() - inter_area;
        if union_area <= 1e-6 {
            0.0
        } else {
            inter_area / union_area
        }
    }
}

// =========================================================================
// PHẦN 2: BỘ LỌC KALMAN VẬN TỐC ĐỀU (CONSTANT VELOCITY) CHO TỪNG TRACK
// Trạng thái: vị trí tâm (cx, cy), kích thước (w, h), vận tốc (vx, vy)
// Dùng hệ số lọc alpha-beta (dạng rút gọn cực nhanh của Kalman Filter)
// =========================================================================
#[derive(Debug, Clone)]
pub struct KalmanBox {
    pub cx: f32,
    pub cy: f32,
    pub w: f32,
    pub h: f32,
    pub vx: f32,
    pub vy: f32,
}

impl KalmanBox {
    pub fn from_det(d: &Detection) -> Self {
        let (cx, cy) = d.center();
        let (w, h) = d.size();
        Self {
            cx,
            cy,
            w,
            h,
            vx: 0.0,
            vy: 0.0,
        }
    }

    // Bước Dự đoán (Predict): cộng vận tốc vào vị trí tâm để ước lượng vị trí ở frame mới
    pub fn predict(&mut self) {
        self.cx += self.vx;
        self.cy += self.vy;
    }

    // Bước Cập nhật (Update): trộn giữa vị trí dự đoán và khung đo được từ YOLO
    pub fn update(&mut self, det: &Detection) {
        let (meas_cx, meas_cy) = det.center();
        let (meas_w, meas_h) = det.size();

        // Sai số giữa đo đạc thực tế và dự đoán (Innovation / Residual)
        let dx = meas_cx - self.cx;
        let dy = meas_cy - self.cy;

        // Hệ số Kalman gain: alpha cho vị trí (tin đo đạc 70%), beta cho vận tốc (40%)
        let alpha = 0.7;
        let beta = 0.4;

        self.cx += alpha * dx;
        self.cy += alpha * dy;
        self.vx += beta * dx;
        self.vy += beta * dy;

        // Làm mượt kích thước khung hình
        self.w = 0.7 * meas_w + 0.3 * self.w;
        self.h = 0.7 * meas_h + 0.3 * self.h;
    }

    pub fn to_detection(&self, score: f32, class_id: usize) -> Detection {
        Detection::from_center(self.cx, self.cy, self.w, self.h, score, class_id)
    }
}

// =========================================================================
// PHẦN 3: CẤU TRÚC ĐỐI TƯỢNG ĐANG THEO DÕI (TRACK) & THUẬT TOÁN BYTETRACK
// =========================================================================
#[derive(Debug, Clone)]
pub struct Track {
    pub id: usize,
    pub class_id: usize,
    pub score: f32,
    pub kf: KalmanBox,
    pub prev_cy: f32, // Vị trí Y ở frame trước -> dùng để kiểm tra cắt qua vạch!
    pub missed_frames: usize, // Số frame liên tiếp không tìm thấy -> quá max_age sẽ xóa
}

impl Track {
    pub fn predicted_box(&self) -> Detection {
        self.kf.to_detection(self.score, self.class_id)
    }
}

pub struct ByteTracker {
    pub tracks: Vec<Track>,
    next_id: usize,
    high_thresh: f32, // Ngưỡng chia High-score (vd: 0.5)
    low_thresh: f32,  // Ngưỡng tối thiểu cho Low-score (vd: 0.1)
    iou_thresh: f32,  // Ngưỡng IoU tối thiểu để coi là cùng 1 vật thể
    max_age: usize,   // Số frame tối đa giữ Track khi bị mất dấu hoàn toàn
}

impl ByteTracker {
    pub fn new(high_thresh: f32, low_thresh: f32, iou_thresh: f32, max_age: usize) -> Self {
        Self {
            tracks: Vec::new(),
            next_id: 1,
            high_thresh,
            low_thresh,
            iou_thresh,
            max_age,
        }
    }

    // Ghép cặp tối ưu giữa danh sách `track_indices` và `dets` dựa trên ma trận IoU
    // Trả về: (các cặp đã ghép `(track_idx, det_idx)`, các `track_idx` còn thừa, các `det_idx` còn thừa)
    fn associate_iou(
        &self,
        track_indices: &[usize],
        dets: &[Detection],
        iou_min: f32,
    ) -> (Vec<(usize, usize)>, Vec<usize>, Vec<usize>) {
        // Tạo tất cả cặp ứng viên có cùng class_id và IoU >= iou_min
        let mut candidates: Vec<(f32, usize, usize)> = Vec::new();
        for &t_idx in track_indices {
            let t_box = self.tracks[t_idx].predicted_box();
            for (d_idx, det) in dets.iter().enumerate() {
                if det.class_id == self.tracks[t_idx].class_id {
                    let iou = t_box.iou(det);
                    if iou >= iou_min {
                        candidates.push((iou, t_idx, d_idx));
                    }
                }
            }
        }

        // Sắp xếp giảm dần theo IoU -> ưu tiên ghép các cặp khớp chặt nhất trước
        candidates.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));

        let mut matched_tracks = HashSet::new();
        let mut matched_dets = HashSet::new();
        let mut matches = Vec::new();

        for (_iou, t_idx, d_idx) in candidates {
            if !matched_tracks.contains(&t_idx) && !matched_dets.contains(&d_idx) {
                matched_tracks.insert(t_idx);
                matched_dets.insert(d_idx);
                matches.push((t_idx, d_idx));
            }
        }

        let unmatched_tracks: Vec<usize> = track_indices
            .iter()
            .copied()
            .filter(|t| !matched_tracks.contains(t))
            .collect();
        let unmatched_dets: Vec<usize> = (0..dets.len())
            .filter(|d| !matched_dets.contains(d))
            .collect();

        (matches, unmatched_tracks, unmatched_dets)
    }

    // Cập nhật ByteTracker với toàn bộ các khung YOLO phát hiện ở frame hiện tại
    pub fn update(&mut self, detections: &[Detection]) {
        // 1. BƯỚC DỰ ĐOÁN: Lưu `prev_cy` và cho Kalman dự đoán vị trí mới của mọi Track
        for track in &mut self.tracks {
            track.prev_cy = track.kf.cy;
            track.kf.predict();
        }

        // 2. PHÂN LOẠI KHUNG YOLO THÀNH 2 NHÓM: HIGH-SCORE & LOW-SCORE
        let mut high_dets = Vec::new();
        let mut low_dets = Vec::new();
        for d in detections {
            if d.score >= self.high_thresh {
                high_dets.push(d.clone());
            } else if d.score >= self.low_thresh {
                low_dets.push(d.clone());
            }
        }

        // 3. TẦNG 1: GHÉP TOÀN BỘ TRACK VỚI NHÓM HIGH-SCORE
        let all_track_indices: Vec<usize> = (0..self.tracks.len()).collect();
        let (matches_1, unmatched_tracks_1, unmatched_high_dets) =
            self.associate_iou(&all_track_indices, &high_dets, self.iou_thresh);

        for (t_idx, d_idx) in matches_1 {
            self.tracks[t_idx].kf.update(&high_dets[d_idx]);
            self.tracks[t_idx].score = high_dets[d_idx].score;
            self.tracks[t_idx].missed_frames = 0;
        }

        // 4. TẦNG 2 (ĐẶC SẢN BYTETRACK): GHÉP CÁC TRACK CHƯA KHỚP VỚI NHÓM LOW-SCORE!
        //    -> Giải cứu các vật thể bị che khuất tạm thời (score tụt xuống 0.1..0.5)
        let (matches_2, unmatched_tracks_2, _unmatched_low_dets) =
            self.associate_iou(&unmatched_tracks_1, &low_dets, 0.25);

        for (t_idx, d_idx) in matches_2 {
            self.tracks[t_idx].kf.update(&low_dets[d_idx]);
            self.tracks[t_idx].score = low_dets[d_idx].score;
            self.tracks[t_idx].missed_frames = 0;
        }

        // 5. TĂNG BỘ ĐẾM `missed_frames` CHO CÁC TRACK THỰC SỰ MẤT DẤU & XÓA TRACK QUÁ HẠN
        for t_idx in unmatched_tracks_2 {
            self.tracks[t_idx].missed_frames += 1;
        }
        self.tracks.retain(|t| t.missed_frames <= self.max_age);

        // 6. KHỞI TẠO TRACK MỚI TỪ CÁC KHUNG HIGH-SCORE CHƯA ĐƯỢC GHÉP
        for d_idx in unmatched_high_dets {
            let det = &high_dets[d_idx];
            let kf = KalmanBox::from_det(det);
            let cy = kf.cy;
            self.tracks.push(Track {
                id: self.next_id,
                class_id: det.class_id,
                score: det.score,
                kf,
                prev_cy: cy,
                missed_frames: 0,
            });
            self.next_id += 1;
        }
    }
}

// =========================================================================
// PHẦN 4: BỘ ĐẾM NGƯỜI / XE CẮT QUA VẠCH 2 CHIỀU (LINE CROSSING COUNTER)
// =========================================================================
pub struct LineCounter {
    pub line_y: f32,
    pub count_in: usize,  // Đi từ trên xuống dưới (y tăng qua line_y)
    pub count_out: usize, // Đi từ dưới lên trên (y giảm qua line_y)
    counted_ids: HashSet<usize>,
}

impl LineCounter {
    pub fn new(line_y: f32) -> Self {
        Self {
            line_y,
            count_in: 0,
            count_out: 0,
            counted_ids: HashSet::new(),
        }
    }

    pub fn update(&mut self, tracks: &[Track], frame_idx: usize) {
        for t in tracks {
            // Chỉ đếm những track đang khớp (missed == 0) và chưa từng được đếm trước đó
            if t.missed_frames > 0 || self.counted_ids.contains(&t.id) {
                continue;
            }

            let curr_cy = t.kf.cy;
            if t.prev_cy < self.line_y && curr_cy >= self.line_y {
                self.count_in += 1;
                self.counted_ids.insert(t.id);
                println!(
                    "  >>> [FRAME {:>2}] Track ID={} ({}) CAT QUA VACH -> IN  (Tong IN={}, OUT={})",
                    frame_idx,
                    t.id,
                    class_name(t.class_id),
                    self.count_in,
                    self.count_out
                );
            } else if t.prev_cy > self.line_y && curr_cy <= self.line_y {
                self.count_out += 1;
                self.counted_ids.insert(t.id);
                println!(
                    "  <<< [FRAME {:>2}] Track ID={} ({}) CAT QUA VACH -> OUT (Tong IN={}, OUT={})",
                    frame_idx,
                    t.id,
                    class_name(t.class_id),
                    self.count_in,
                    self.count_out
                );
            }
        }
    }
}

fn class_name(id: usize) -> &'static str {
    match id {
        0 => "person",
        2 => "car",
        3 => "motorcycle",
        _ => "object",
    }
}

// =========================================================================
// PHẦN 5: MÔ PHỎNG VIDEO 25 FRAME (CÓ TÌNH HUỐNG CHE KHUẤT ĐỂ TEST BYTETRACK)
// Kịch bản trên khung hình 1280x720, vạch đếm nằm ngang tại y = 360:
//   - Vật thể A (person): đi từ trên xuống (y: 180 -> 540).
//     ĐẶC BIỆT: Tại frame 10..12 bị che khuất một phần -> score YOLO tụt xuống 0.22!
//     (ByteTrack Tầng 2 phải giải cứu thành công, giữ nguyên ID=1!)
//   - Vật thể B (car)   : đi từ dưới lên (y: 560 -> 180).
//   - Vật thể C (car)   : xuất hiện muộn từ frame 8, đi từ trên xuống (y: 220 -> 520).
// =========================================================================
fn main() {
    let line_y = 360.0;
    let mut tracker = ByteTracker::new(0.5, 0.1, 0.3, 5);
    let mut counter = LineCounter::new(line_y);

    println!("================ YOLO-BYTETRACK-COUNTER (STEP 2) ================");
    println!("Vach dem nam ngang tai y = {line_y:.0} | Mo phong 25 frame video");
    println!("Kich ban: 2 vat the di XUONG (IN), 1 vat the di LEN (OUT)");
    println!("          Vat the #1 bi che khuat o frame 10-12 (score tut -> 0.22)");
    println!("-----------------------------------------------------------------");

    for frame in 1..=25 {
        let mut frame_dets = Vec::new();

        // 1. Person A: đi từ trên xuống (mỗi frame tăng y thêm 15px)
        let ay = 180.0 + (frame as f32) * 15.0;
        let a_score = if (10..=12).contains(&frame) {
            0.22 // Bị che khuất -> rơi vào nhóm Low-score!
        } else {
            0.89
        };
        frame_dets.push(Detection::from_center(300.0, ay, 70.0, 140.0, a_score, 0));

        // 2. Car B: đi từ dưới lên (mỗi frame giảm y đi 16px)
        let by = 560.0 - (frame as f32) * 16.0;
        frame_dets.push(Detection::from_center(750.0, by, 160.0, 100.0, 0.92, 2));

        // 3. Car C: xuất hiện từ frame 8, đi từ trên xuống (mỗi frame tăng y thêm 18px)
        if frame >= 8 {
            let cy = 220.0 + ((frame - 8) as f32) * 18.0;
            frame_dets.push(Detection::from_center(980.0, cy, 150.0, 95.0, 0.85, 2));
        }

        // Cập nhật ByteTrack và Bộ đếm qua vạch
        tracker.update(&frame_dets);
        counter.update(&tracker.tracks, frame);

        // In riêng trạng thái tại các frame bị che khuất (10..12) để kiểm chứng Tầng 2
        if (10..=12).contains(&frame) {
            if let Some(t1) = tracker.tracks.iter().find(|t| t.id == 1) {
                println!(
                    "  [BYTETRACK RESCUE - Frame {:>2}] Track ID={} van song sot! (score={:.2}, cy={:.1}, vy={:+.1})",
                    frame, t1.id, t1.score, t1.kf.cy, t1.kf.vy
                );
            }
        }
    }

    println!("-----------------------------------------------------------------");
    println!(
        "KET QUA CUOI CUNG: IN = {} | OUT = {} | Tong so luot qua vach = {}",
        counter.count_in,
        counter.count_out,
        counter.count_in + counter.count_out
    );
    println!("=================================================================");
}

// 3. Chạy và kiểm chứng trên PowerShell
// cargo run --release

// Bạn sẽ thấy ở các frame 10–12 khi person tụt độ tự tin xuống 0.22, [BYTETRACK RESCUE] vẫn giữ nguyên Track ID=1 không bị nhảy ID, và cuối video bộ đếm chốt chính xác IN = 2 | OUT = 1.
