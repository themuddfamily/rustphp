fn main() {
    println!("cargo:rerun-if-env-changed=RUSTPHP_BUILD_REVISION");
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    for (source, destination) in [
        ("TARGET", "RUSTPHP_BUILD_TARGET"),
        ("PROFILE", "RUSTPHP_BUILD_PROFILE"),
        ("RUSTPHP_BUILD_REVISION", "RUSTPHP_BUILD_REVISION"),
        ("SOURCE_DATE_EPOCH", "RUSTPHP_BUILD_EPOCH"),
    ] {
        if let Ok(value) = std::env::var(source) {
            if !value.chars().any(char::is_control) {
                println!("cargo:rustc-env={destination}={value}");
            }
        }
    }
}
