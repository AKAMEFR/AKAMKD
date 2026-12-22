fn main() {
    println!("cargo:rustc-link-arg-cdylib=/DELAYLOAD:akamkd-probe-delayed.dll");
    println!("cargo:rustc-link-lib=delayimp");
}
