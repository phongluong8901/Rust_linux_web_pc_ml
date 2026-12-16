fn main() -> Result<(), Box<dyn std::error::Error>> {
    let protoc_path = protoc_bin_vendored::protoc_bin_path()?;
    // An toàn vì build.rs chạy đơn luồng trong quá trình biên dịch
    unsafe {
        std::env::set_var("PROTOC", protoc_path);
    }

    tonic_build::compile_protos("proto/telemetry.proto")?;
    Ok(())
}
