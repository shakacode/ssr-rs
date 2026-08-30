fn main() {
    #[cfg(all(feature = "v8", target_os = "windows"))]
    {
        println!("cargo:rustc-link-lib=advapi32");
    }
}
