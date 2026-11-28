fn main() {
    lang_files();
    println!("cargo:rerun-if-changed=assets/snapy.ico");
    println!("cargo:rerun-if-changed=assets/snapy.rc");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/snapy.rc", embed_resource::NONE).manifest_optional().unwrap();
    }
}

/// Lists every `lang/<code>.toml` (except the template) for `lang.rs` to build in.
fn lang_files() {
    println!("cargo:rerun-if-changed=lang");
    let mut entries: Vec<_> = std::fs::read_dir("lang")
        .map(|dir| dir.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "toml") && p.file_stem().is_some_and(|s| s != "template")).collect())
        .unwrap_or_default();
    entries.sort();
    let mut code = String::from("&[\n");
    for path in entries {
        let full = std::fs::canonicalize(&path).unwrap();
        println!("cargo:rerun-if-changed={}", path.display());
        code.push_str(&format!("    ({:?}, include_str!({:?})),\n", path.file_stem().unwrap().to_string_lossy(), full.display().to_string()));
    }
    code.push_str("]\n");
    std::fs::write(std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("lang_files.rs"), code).unwrap();
}
