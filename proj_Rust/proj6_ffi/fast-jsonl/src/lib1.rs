use pyo3::exceptions::PyIOError;
use pyo3::prelude::*;
use rayon::prelude::*;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;

/// Struct mượn thẳng chuỗi `&'a str` từ buffer byte (zero-copy, không cấp phát String cho từng dòng)
#[derive(Deserialize)]
struct LogEntry<'a> {
    level: &'a str,
    service: &'a str,
    latency_ms: f64,
}

#[derive(Default)]
struct ThreadStats {
    valid_lines: usize,
    level_counts: HashMap<String, u64>,
    // service -> (số request, tổng latency_ms)
    service_latency: HashMap<String, (u64, f64)>,
}

impl ThreadStats {
    fn merge(mut self, other: Self) -> Self {
        self.valid_lines += other.valid_lines;
        for (k, v) in other.level_counts {
            *self.level_counts.entry(k).or_insert(0) += v;
        }
        for (k, (cnt, sum)) in other.service_latency {
            let entry = self.service_latency.entry(k).or_insert((0, 0.0));
            entry.0 += cnt;
            entry.1 += sum;
        }
        self
    }
}

/// Đọc và thống kê file JSONL song song đa nhân (giải phóng GIL).
/// Trả về tuple: `(valid_lines, level_counts_dict, avg_latency_by_service_dict)`
#[pyfunction]
fn analyze_jsonl(
    py: Python<'_>,
    path: String,
) -> PyResult<(usize, HashMap<String, u64>, HashMap<String, f64>)> {
    let result = py.allow_threads(|| -> Result<ThreadStats, std::io::Error> {
        let data = fs::read(&path)?;

        let stats = data
            .par_split(|&b| b == b'\n')
            .fold(ThreadStats::default, |mut acc, line| {
                // Bỏ qua dòng trống hoặc ký tự `\r` cuối dòng trên Windows
                let trimmed = line.strip_suffix(b"\r").unwrap_or(line);
                if trimmed.is_empty() {
                    return acc;
                }
                if let Ok(entry) = serde_json::from_slice::<LogEntry>(trimmed) {
                    acc.valid_lines += 1;
                    *acc.level_counts.entry(entry.level.to_owned()).or_insert(0) += 1;
                    let srv = acc
                        .service_latency
                        .entry(entry.service.to_owned())
                        .or_insert((0, 0.0));
                    srv.0 += 1;
                    srv.1 += entry.latency_ms;
                }
                acc
            })
            .reduce(ThreadStats::default, ThreadStats::merge);

        Ok(stats)
    });

    match result {
        Ok(stats) => {
            let avg_latency: HashMap<String, f64> = stats
                .service_latency
                .into_iter()
                .map(|(k, (cnt, sum))| (k, sum / cnt as f64))
                .collect();
            Ok((stats.valid_lines, stats.level_counts, avg_latency))
        }
        Err(e) => Err(PyIOError::new_err(format!("Khong doc duoc file: {}", e))),
    }
}

#[pymodule]
fn fast_jsonl(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(analyze_jsonl, m)?)?;
    Ok(())
}

// 6. Build .pyd và chạy thử
// PowerShell

// maturin develop --release
// python bench_jsonl.py
