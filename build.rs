use std::{env, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=src/blood");
    println!("cargo:rerun-if-changed=package.blood");
    println!("cargo:rerun-if-env-changed=BLOOD_BIN");
    if env::var_os("CARGO_FEATURE_BLOOD_KERNEL").is_none() {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let blood = env::var_os("BLOOD_BIN").unwrap_or_else(|| "blood".into());
    let status = Command::new(blood)
        .args(["build", "bam", "--emit", "staticlib", "--emit-header"])
        .arg(out.join("bam.h"))
        .arg("-o")
        .arg(out.join("libbam_core.a"))
        .status()
        .expect("Install Blood or set BLOOD_BIN");
    assert!(status.success(), "Blood build failed");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=bam_core");
}
