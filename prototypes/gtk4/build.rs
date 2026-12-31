use std::{env, fs, path::PathBuf};
fn main() {
    println!("cargo:rerun-if-env-changed=SOURCCEY_SOURCE");
    let root = env::var_os("SOURCCEY_SOURCE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("../.."))
        .canonicalize()
        .expect("kiosk root");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let system = root.join("src-tauri/src/system.rs");
    let icon = root.join("src/components/icon.tsx");
    for path in [
        &system,
        &icon,
        &root.join("robot/telemetry/device.rs"),
        &root.join("public/sourccey-logo.png"),
    ] {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    fs::copy(root.join("public/sourccey-logo.png"), out.join("logo.png")).unwrap();
    let src = fs::read_to_string(icon).unwrap();
    let paths = src
        .split_once("const paths = {")
        .unwrap()
        .1
        .split_once("} as const;")
        .unwrap()
        .0;
    let mut code=format!("#[path={system:?}] mod system;\npub fn icon_path(name:&str)->&'static str {{ match name {{\n");
    for entry in paths.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (name, svg) = entry.split_once(':').expect("kiosk icon format");
        let svg = svg
            .trim()
            .strip_prefix('"')
            .unwrap()
            .strip_suffix('"')
            .unwrap();
        code.push_str(&format!("{name:?} => {svg:?},\n"));
    }
    code.push_str("_=>panic!(\"Unknown icon {name}\"),}}\n");
    fs::write(out.join("shared.rs"), code).unwrap();
}
