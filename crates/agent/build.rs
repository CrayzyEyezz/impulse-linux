use std::{env, path::PathBuf, process::Command};

fn main() {
    let target = env::var("TARGET").unwrap_or_default();
    if !target.contains("windows") {
        return;
    }
    let source = PathBuf::from("trust_shim.c");
    println!("cargo:rerun-if-changed={}", source.display());
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let x86 = compile(&source, &out.join("trust_shim_x86.dll"), "i686");
    let x64 = compile(&source, &out.join("trust_shim_x64.dll"), "x86_64");
    println!("cargo:rustc-env=TRUST_SHIM_X86={}", x86.display());
    println!("cargo:rustc-env=TRUST_SHIM_X64={}", x64.display());
}

fn compile(source: &PathBuf, output: &PathBuf, arch: &str) -> PathBuf {
    let gcc = mingw(arch).unwrap_or_else(|| panic!("no {arch}-w64-mingw32-gcc for the trust shim"));
    let status = Command::new(gcc)
        .args(["-shared", "-O2", "-o"])
        .arg(output)
        .arg(source)
        .args(["-lkernel32", "-static-libgcc"])
        .status()
        .expect("trust shim compiler");
    if !status.success() {
        panic!("trust shim failed to compile for {arch}");
    }
    output.clone()
}

fn mingw(arch: &str) -> Option<PathBuf> {
    let name = format!("{arch}-w64-mingw32-gcc");
    if let Ok(path) = env::var("PATH") {
        for dir in env::split_paths(&path) {
            let candidate = dir.join(&name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let mut prefixes = vec![PathBuf::from("/usr/bin"), PathBuf::from("/usr/local/bin"), PathBuf::from("/opt/homebrew/bin")];
    if let Some(home) = env::var_os("HOME") {
        prefixes.push(PathBuf::from(home).join(".linuxbrew/bin"));
    }
    prefixes.push(PathBuf::from("/home/linuxbrew/.linuxbrew/bin"));
    prefixes.into_iter().map(|dir| dir.join(&name)).find(|candidate| candidate.is_file())
}
