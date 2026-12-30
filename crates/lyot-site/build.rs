//! Only publish the known website routes. No directory walk over the checkout,
//! preview template, console or file system access at request time.
use sha2::{Digest, Sha256};
use std::{env, fs, io, path::Path};

fn public_copy(input: &str, expected: usize) -> io::Result<String> {
    let mut output = String::new();
    let mut remainder = input;
    let mut removed = 0;
    while let Some((before, after)) = remainder.split_once("<!--local-only-->") {
        let (_, rest) = after
            .split_once("<!--/local-only-->")
            .ok_or_else(|| io::Error::other("Unclosed local preview block"))?;
        output.push_str(before);
        remainder = rest;
        removed += 1;
    }
    output.push_str(remainder);
    if removed != expected
        || [
            "local-only-->",
            "example.test",
            "api/interest",
            "<form",
            "local preview",
            "Local development preview",
        ]
        .iter()
        .any(|marker| output.contains(marker))
    {
        return Err(io::Error::other(
            "Unexpected local preview content in public site. Check scripts/site.py.",
        ));
    }
    Ok(output)
}

fn main() -> io::Result<()> {
    let site = Path::new("../../site");
    println!("cargo:rerun-if-changed={}", site.display());
    let out = env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("Missing OUT_DIR"))?;
    let out = Path::new(&out);
    let mut routes = String::from(
        "fn asset(path: &str) -> Option<(&'static str, &'static [u8])> { match path {\n",
    );
    let mut embed = |route: &str, mime: &str, bytes: &[u8]| -> io::Result<()> {
        let file = if route == "/" {
            "home".to_owned()
        } else {
            route[1..].replace('/', "_")
        };
        fs::write(out.join(&file), bytes)?;
        routes.push_str(&format!("{route:?} => Some(({mime:?}, include_bytes!(concat!(env!(\"OUT_DIR\"), \"/\", {file:?})))),\n"));
        Ok(())
    };
    let mut pages = String::new();
    for page in [
        "index",
        "agents",
        "features",
        "teams",
        "docs",
        "security",
        "privacy",
        "downloads",
        "404",
    ] {
        let path = site.join(format!("{page}.html"));
        let content = public_copy(
            &fs::read_to_string(path)?,
            usize::from(matches!(page, "index" | "privacy")),
        )?;
        let route = if page == "index" {
            String::from("/")
        } else {
            format!("/{page}")
        };
        embed(&route, "text/html; charset=utf-8", content.as_bytes())?;
        pages.push_str(&content);
    }
    for file in ["build-report.json", "build-errors.json", "build-runs.json"] {
        let bytes = fs::read(site.join(file))?;
        embed(&format!("/examples/{file}"), "application/json", &bytes)?;
    }
    for (name, mime) in [
        ("sitemap.xml", "application/xml; charset=utf-8"),
        ("llms.txt", "text/plain; charset=utf-8"),
        ("brand/agentoss.svg", "image/svg+xml"),
        ("brand/mark.svg", "image/svg+xml"),
        ("brand/logo.svg", "image/svg+xml"),
        ("brand/logo.reverse.svg", "image/svg+xml"),
        ("brand/og-card.png", "image/png"),
        ("brand/font-license.txt", "text/plain; charset=utf-8"),
        ("assets/instrument-sans-5_3_1_var.woff2", "font/woff2"),
    ] {
        let bytes = fs::read(site.join(name))?;
        if name == "llms.txt" {
            public_copy(std::str::from_utf8(&bytes).map_err(io::Error::other)?, 0)?;
        }
        embed(&format!("/{name}"), mime, &bytes)?;
    }
    for (prefix, ext, mime) in [
        ("site", "css", "text/css"),
        ("demo", "js", "text/javascript"),
    ] {
        // The generator fingerprints each stylesheet and script with ten hex digits.
        let start = format!("/assets/{prefix}-");
        let mut matches = pages.match_indices(&start).map(|(i, _)| i);
        let pos = matches
            .next()
            .ok_or_else(|| io::Error::other("No website asset reference"))?;
        let len = start.len() + 11 + ext.len();
        let route = pages
            .get(pos..pos + len)
            .ok_or_else(|| io::Error::other("Bad asset path"))?;
        if !route.ends_with(&format!(".{ext}"))
            || !route.as_bytes()[start.len()..start.len() + 10]
                .iter()
                .all(u8::is_ascii_hexdigit)
            || matches.any(|i| !pages[i..].starts_with(route))
        {
            return Err(io::Error::other(
                "Mismatched website assets. Regenerate the site.",
            ));
        }
        let bytes = fs::read(site.join(&route[1..]))?;
        if !hex(&Sha256::digest(&bytes)).starts_with(&route[start.len()..start.len() + 10]) {
            return Err(io::Error::other(
                "Stale asset fingerprint. Regenerate the site.",
            ));
        }
        embed(route, mime, &bytes)?;
    }
    routes.push_str("_ => None, } }\n");
    fs::write(out.join("routes.rs"), routes)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}
