use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo::rerun-if-env-changed=OPENTUNNEL_WEBSITE_DIR");
    if env::var_os("CARGO_FEATURE_EMBED_WEBSITE").is_none() {
        return;
    }

    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let root = match env::var_os("OPENTUNNEL_WEBSITE_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => manifest_dir.join("../../dist/website"),
    };
    let root = fs::canonicalize(&root).unwrap_or_else(|error| {
        panic!(
            "embed-website requires a built website at {} (run `bunx vite build` first): {error}",
            root.display()
        )
    });
    assert!(
        root.is_dir(),
        "embed-website path {} is not a directory",
        root.display()
    );

    let mut files = Vec::new();
    collect(&root, &root, &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(
        !files.is_empty(),
        "embed-website directory {} is empty (run `bunx vite build` first)",
        root.display()
    );

    let mut generated = String::from("pub static FILES: &[(&str, &[u8])] = &[\n");
    for (relative, full) in files {
        let full = full.to_str().unwrap_or_else(|| {
            panic!("non-UTF-8 website asset path: {}", full.display());
        });
        writeln!(generated, "    ({relative:?}, include_bytes!({full:?})),").unwrap();
    }
    generated.push_str("];\n");

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("embedded_website.rs"), generated).expect("write embedded_website.rs");
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    println!("cargo::rerun-if-changed={}", dir.display());
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("reading {}: {error}", dir.display()))
        .map(|entry| entry.expect("dir entry"))
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        if entry.file_type().expect("file type").is_dir() {
            collect(root, &path, out);
            continue;
        }
        println!("cargo::rerun-if-changed={}", path.display());
        let relative = path
            .strip_prefix(root)
            .expect("walked from root")
            .to_string_lossy()
            .replace('\\', "/");
        out.push((relative, path));
    }
}
