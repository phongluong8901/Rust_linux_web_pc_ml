use pyo3::prelude::*;

/// Hàm test đơn giản để kiểm chứng Rust -> .pyd -> Python
#[pyfunction]
fn hello_rust(name: &str) -> String {
    format!("Chao {}, day la native extension viet bang Rust!", name)
}

/// Khai báo module Python tên `fast_astar` (khớp với `[lib] name` trong Cargo.toml)
#[pymodule]
fn fast_astar(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(hello_rust, m)?)?;
    Ok(())
}
