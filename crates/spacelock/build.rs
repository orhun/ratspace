fn main() {
    println!("cargo:rerun-if-changed=src/auth.c");
    cc::Build::new()
        .file("src/auth.c")
        .compile("spacelock_auth");
    println!("cargo:rustc-link-lib=pam");
}
