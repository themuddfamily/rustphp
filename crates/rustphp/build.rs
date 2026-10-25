use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let icon = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../../packaging/windows/rustphp.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let rc = out.join("rustphp.rc");
    let path = icon.canonicalize().expect("RustPHP Windows icon is missing");
    let escaped = path.display().to_string().replace('\\', "\\\\");
    fs::write(&rc, format!("1 ICON \"{escaped}\"\n"))
        .expect("cannot write RustPHP icon resource script");

    let target = env::var("TARGET").unwrap();
    let resource = if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let res = out.join("rustphp.res");
        let compiler = if cfg!(windows) { "rc.exe" } else { "llvm-rc" };
        compile(compiler, &["/nologo", &format!("/fo{}", res.display())], &rc);
        res
    } else {
        let object = out.join("rustphp-res.o");
        let compiler = format!("{}-windres", target.replace("-pc-windows-gnu", "-w64-mingw32"));
        let status = Command::new(&compiler)
            .args(["--input", rc.to_str().unwrap(), "--output", object.to_str().unwrap()])
            .status()
            .unwrap_or_else(|e| panic!("cannot run {compiler} for RustPHP icon: {e}"));
        assert!(status.success(), "{compiler} failed to compile the RustPHP icon");
        object
    };
    println!("cargo:rustc-link-arg-bin=rustphp={}", resource.display());
}

fn compile(compiler: &str, args: &[&str], script: &Path) {
    let status = Command::new(compiler)
        .args(args)
        .arg(script)
        .status()
        .unwrap_or_else(|e| panic!("cannot run {compiler} for RustPHP icon: {e}"));
    assert!(status.success(), "{compiler} failed to compile the RustPHP icon");
}
