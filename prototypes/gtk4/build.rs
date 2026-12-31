use std::{env, fs, path::PathBuf};
fn main() {
    println!("cargo:rerun-if-env-changed=SOURCCEY_SOURCE");
    let root = env::var_os("SOURCCEY_SOURCE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("../.."))
        .canonicalize()
        .expect("kiosk root");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let manifest = root.join("package.json");
    println!("cargo:rerun-if-changed={}", manifest.display());
    let package: serde_json::Value = serde_json::from_slice(&fs::read(manifest).unwrap()).unwrap();
    println!(
        "cargo:rustc-env=KIOSK_VERSION={}",
        package["version"].as_str().unwrap()
    );
    let mut code = String::new();
    for (name, relative) in [
        ("system", "system.rs"),
        ("station", "shared/station.rs"),
        ("power", "shared/power.rs"),
        ("updates", "shared/updates.rs"),
        ("ui_session", "ui_session.rs"),
    ] {
        let path = root.join("src-tauri/src").join(relative);
        println!("cargo:rerun-if-changed={}", path.display());
        code.push_str(&format!("#[path={path:?}] mod {name};\n"));
    }
    for name in ["calibration-pose", "shoulder-alignment"] {
        let path = root.join(format!("public/{name}.webp"));
        println!("cargo:rerun-if-changed={}", path.display());
        image::open(path)
            .unwrap()
            .save(out.join(format!("{name}.png")))
            .unwrap();
    }
    let icon = root.join("src/components/icon.tsx");
    for path in [
        &root.join("deploy/robot/runtime.json"),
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
    code.push_str("pub fn icon_path(name:&str)->&'static str { match name {\n");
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
