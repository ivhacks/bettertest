// Copies the web UI that trunk built (frontend/dist) into OUT_DIR/web, where the boss embeds it,
// with brotli (.br) and gzip (.gz) copies beside it, compressed once here at their smallest. A copy
// that saves little (woff2 and png are compressed already) is left out. So is an SVG's: Chrome
// fetches a compressed SVG image again on the next load.
//
// Builds the vm tools the binary carries too (tools.sh), so every build of it has them; tools.sh
// does nothing while target/tools/<arch>/ is from this version of it.

use std::{
    error::Error,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
};

#[path = "dist_fresh.rs"]
mod dist_fresh;

fn main() -> Result<(), Box<dyn Error>> {
    let dist = Path::new("../frontend/dist");
    println!("cargo:rerun-if-changed={}", dist.display());
    let web = PathBuf::from(std::env::var("OUT_DIR")?).join("web");
    if web.exists() {
        fs::remove_dir_all(&web)?;
    }
    fs::create_dir_all(&web)?;
    // A checkout that has not built the frontend yet still builds; its boss serves no UI.
    // One that has, but from before the frontend or shared changed, would serve a page that
    // cannot read the boss. Trunk rewrites index.html, so that file's time is the build's.
    if dist.is_dir() {
        ensure_fresh(dist)?;
        copy(dist, &web)?;
    }

    let arch = std::env::var("CARGO_CFG_TARGET_ARCH")?;
    println!("cargo:rerun-if-changed=../tools.sh");
    println!("cargo:rerun-if-changed=../target/tools/{arch}.stamp");
    // Its progress to stderr: cargo reads a build script's stdout as instructions.
    let tools = Command::new("../tools.sh")
        .arg(&arch)
        .stdout(io::stderr())
        .status()?;
    if !tools.success() {
        return Err(format!("tools.sh {arch} failed").into());
    }
    Ok(())
}

fn ensure_fresh(dist: &Path) -> Result<(), Box<dyn Error>> {
    let index = dist.join("index.html");
    if !index.is_file() {
        return Err(
            "frontend/dist has no index.html: run ./build.sh (or frontend/build.sh)".into(),
        );
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()?;
    let inputs = dist_fresh::wasm_inputs(&repo)?;
    for path in &inputs {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let stale = dist_fresh::newer_than(&index, &inputs)?;
    if stale.is_empty() {
        return Ok(());
    }
    let shown: Vec<String> = stale
        .iter()
        .take(8)
        .map(|path| {
            path.strip_prefix(&repo)
                .unwrap_or(path)
                .display()
                .to_string()
        })
        .collect();
    let more = stale.len().saturating_sub(shown.len());
    let extra = if more == 0 {
        String::new()
    } else {
        format!(" and {more} more")
    };
    Err(format!(
        "frontend/dist is older than {}{}: run ./build.sh (or frontend/build.sh) before building bettertest",
        shown.join(", "),
        extra
    )
    .into())
}

fn copy(from: &Path, to: &Path) -> Result<(), Box<dyn Error>> {
    for entry in fs::read_dir(from)? {
        let path = entry?.path();
        let target = to.join(path.file_name().ok_or("a file without a name")?);
        if path.is_dir() {
            fs::create_dir_all(&target)?;
            copy(&path, &target)?;
            continue;
        }
        let data = fs::read(&path)?;
        fs::write(&target, &data)?;
        if path.extension().is_some_and(|extension| extension == "svg") {
            continue;
        }
        let mut gzip = flate2::write::GzEncoder::new(vec![], flate2::Compression::best());
        gzip.write_all(&data)?;
        let mut br = vec![];
        let best = brotli::enc::BrotliEncoderParams::default();
        brotli::BrotliCompress(&mut data.as_slice(), &mut br, &best)?;
        for (extension, copy) in [("gz", gzip.finish()?), ("br", br)] {
            if copy.len() * 10 < data.len() * 9 {
                fs::write(target.with_added_extension(extension), copy)?;
            }
        }
    }
    Ok(())
}
