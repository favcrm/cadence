use std::path::{Path, PathBuf};

fn main() {
    if std::env::var_os("CARGO_FEATURE_UI").is_none() {
        return;
    }
    emit_embedded_ui_assets();
}

fn emit_embedded_ui_assets() {
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let assets_dir = Path::new(&manifest_dir).join("../../ui/dist/assets");
    let canon_dir = assets_dir.canonicalize();
    let watch_dir = canon_dir.as_deref().unwrap_or(&assets_dir);
    println!("cargo:rerun-if-changed={}", watch_dir.display());
    let mut raw_entries: Vec<(String, PathBuf, Option<PathBuf>, Option<PathBuf>)> = Vec::new();
    if let Ok(canon_dir) = canon_dir {
        if let Ok(read_dir) = std::fs::read_dir(&canon_dir) {
            let mut names: Vec<String> = read_dir
                .filter_map(|entry| entry.ok())
                .filter_map(|entry| {
                    let path = entry.path();
                    path.is_file()
                        .then(|| entry.file_name().to_str().map(str::to_string))
                        .flatten()
                })
                .collect();
            names.sort();
            for name in names {
                let is_font = name.ends_with(".woff2");
                let is_build_meta = name == "ui-build.json";
                let is_chunk = (name.ends_with(".js") || name.ends_with(".css"))
                    && name != "index.js"
                    && name != "index.css";
                if !is_font && !is_chunk && !is_build_meta {
                    continue;
                }
                let raw_path = canon_dir.join(&name);
                println!("cargo:rerun-if-changed={}", raw_path.display());
                let br_path = canon_dir.join(format!("{name}.br"));
                let gz_path = canon_dir.join(format!("{name}.gz"));
                let br = br_path.is_file().then(|| {
                    println!("cargo:rerun-if-changed={}", br_path.display());
                    br_path
                });
                let gz = gz_path.is_file().then(|| {
                    println!("cargo:rerun-if-changed={}", gz_path.display());
                    gz_path
                });
                raw_entries.push((name, raw_path, br, gz));
            }
        }
    }

    let mut out = String::new();
    let emit_map = |buf: &mut String, static_name: &str, items: &[(String, PathBuf)]| {
        if items.is_empty() {
            buf.push_str(&format!(
                "pub static {static_name}: LazyLock<HashMap<&'static str, &'static [u8]>> = LazyLock::new(HashMap::new);\n"
            ));
            return;
        }
        buf.push_str(&format!(
            "pub static {static_name}: LazyLock<HashMap<&'static str, &'static [u8]>> = LazyLock::new(|| {{\n    HashMap::from([\n"
        ));
        for (name, path) in items {
            let path_str = path.to_str().expect("utf8 asset path");
            buf.push_str(&format!(
                "        ({name:?}, include_bytes!({path_str:?}) as &[u8]),\n",
            ));
        }
        buf.push_str("    ])\n});\n");
    };
    let raw_items: Vec<(String, PathBuf)> = raw_entries
        .iter()
        .map(|(n, p, _, _)| (n.clone(), p.clone()))
        .collect();
    let br_items: Vec<(String, PathBuf)> = raw_entries
        .iter()
        .filter_map(|(n, _, br, _)| br.as_ref().map(|p| (n.clone(), p.clone())))
        .collect();
    let gz_items: Vec<(String, PathBuf)> = raw_entries
        .iter()
        .filter_map(|(n, _, _, gz)| gz.as_ref().map(|p| (n.clone(), p.clone())))
        .collect();
    emit_map(&mut out, "ASSETS", &raw_items);
    emit_map(&mut out, "ASSETS_BR", &br_items);
    emit_map(&mut out, "ASSETS_GZ", &gz_items);

    let out_dir = std::env::var_os("OUT_DIR").expect("OUT_DIR");
    let dest = Path::new(&out_dir).join("embedded_ui_assets.rs");
    if std::fs::read(&dest).ok().as_deref() != Some(out.as_bytes()) {
        std::fs::write(&dest, out).expect("emit embedded_ui_assets.rs");
    }
}
