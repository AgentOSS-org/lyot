//! Bundle prebuilt dashboard assets and the separately routable product preview.
//! Cargo alone can build the filter without Node. Never serve arbitrary files.
use std::{env, fs, io, path::Path};
fn add(root: &Path, dir: &Path, result: &mut String) -> io::Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    let mut entries = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let name = path
            .strip_prefix(root)
            .map_err(io::Error::other)?
            .to_string_lossy();
        if entry.file_type()?.is_dir() {
            add(root, &path, result)?;
            continue;
        }
        let mime = match path.extension().and_then(|s| s.to_str()) {
            Some("html") => "text/html; charset=utf-8",
            Some("js") => "text/javascript; charset=utf-8",
            Some("css") => "text/css; charset=utf-8",
            Some("svg") => "image/svg+xml",
            Some("png") => "image/png",
            Some("woff2") => "font/woff2",
            Some("txt") => "text/plain; charset=utf-8",
            Some("xml") => "application/xml",
            _ => continue,
        };
        if entry.file_type()?.is_file() && !name.starts_with('.') {
            result.push_str(&format!("{name:?}=>Some(({mime:?},include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"),\"/\",{:?})))),\n",path.to_string_lossy()));
        }
    }
    Ok(())
}
fn main() -> io::Result<()> {
    let mut result = String::new();
    for (dir, name) in [("site", "site"), ("team-web", "team_asset")] {
        println!("cargo:rerun-if-changed={dir}");
        if !Path::new(dir).join("index.html").is_file() {
            result.push_str(&format!(
                "pub(crate) fn {name}(_name:&str)->Option<(&'static str,&'static [u8])>{{None}}\n"
            ));
            continue;
        }
        result.push_str(&format!(
            "pub(crate) fn {name}(name:&str)->Option<(&'static str,&'static [u8])>{{match name{{\n"
        ));
        add(Path::new(dir), Path::new(dir), &mut result)?;
        result.push_str("_=>None,}}\n");
    }
    let out = env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("No build output path"))?;
    fs::write(Path::new(&out).join("assets.rs"), result)
}
