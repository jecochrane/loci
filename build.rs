fn main() {
    println!("cargo:rerun-if-env-changed=LOCI_VERSION");
    println!(
        "cargo:rustc-env=LOCI_VERSION={}",
        std::env::var("LOCI_VERSION").unwrap_or_else(|_| {
            std::env::var("CARGO_PKG_VERSION").expect("Cargo package version is required")
        })
    );
}
