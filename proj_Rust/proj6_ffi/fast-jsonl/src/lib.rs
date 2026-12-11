use pyo3::exceptions::PyIOError;
use pyo3::prelude::*;
use rayon::prelude::*;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufWriter, Write};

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

#[pyfunction]
#[pyo3(signature = (input_path, output_path, level=None, min_latency=0.0))]
fn filter_jsonl(
    py: Python<'_>,
    input_path: String,
    output_path: String,
    level: Option<String>,
    min_latency: f64,
) -> PyResult<usize> {
    let result = py.allow_threads(|| -> Result<usize, std::io::Error> {
        let data = fs::read(&input_path)?;
        let target_level = level.as_deref();

        let matched: Vec<&[u8]> = data
            .par_split(|&b| b == b'\n')
            .filter_map(|line| {
                let trimmed = line.strip_suffix(b"\r").unwrap_or(line);
                if trimmed.is_empty() {
                    return None;
                }
                let entry = serde_json::from_slice::<LogEntry>(trimmed).ok()?;
                let level_ok = target_level.map_or(true, |lvl| entry.level == lvl);
                if level_ok && entry.latency_ms >= min_latency {
                    Some(trimmed)
                } else {
                    None
                }
            })
            .collect();

        let count = matched.len();
        let file = File::create(&output_path)?;
        let mut writer = BufWriter::with_capacity(1024 * 1024, file);
        for line in matched {
            writer.write_all(line)?;
            writer.write_all(b"\n")?;
        }
        writer.flush()?;
        Ok(count)
    });

    result.map_err(|e| PyIOError::new_err(format!("Loi loc file: {}", e)))
}

#[pymodule]
fn fast_jsonl(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(analyze_jsonl, m)?)?;
    m.add_function(wrap_pyfunction!(filter_jsonl, m)?)?;
    Ok(())
}
