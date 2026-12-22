// NVIDIA's frame generation library opens NVML by its soname on Linux: AKAMKD loads this library by path first,
// and the library's dlopen("libnvidia-ml.so.1") then finds it among the loaded ones.
// On Windows/MSVC, the linker rejects GNU `-Wl,-soname,...` flags and native `nvml.dll` is used instead.
fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_OS");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-cdylib-link-arg=-Wl,-soname,libnvidia-ml.so.1");
    }
}
