// The programs vms need (qemu, its firmware, debugfs, e2fsck, ssh), built static by tools.sh and
// carried in this binary, so a worker needs none of them installed. They are written out the first
// time they are needed, once per version of them, into a directory named after their contents.

use crate::workdir;
use openssl::sha::Sha256;
use rust_embed::Embed;
use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

#[derive(Embed)]
#[cfg_attr(target_arch = "x86_64", folder = "../target/tools/x86_64/")]
#[cfg_attr(target_arch = "aarch64", folder = "../target/tools/aarch64/")]
struct Tools;

/// Where the tool `name` is, written out from this binary if it is not there: on every call, so an
/// unpacking that failed (a full disk) is tried again, and a tool systemd-tmpfiles aged out of
/// /var/tmp comes back.
pub fn path(name: &str) -> Result<PathBuf, String> {
    let dir = unpack().map_err(|e| format!("could not unpack the vm tools: {e}"))?;
    Ok(dir.join(name))
}

fn unpack() -> io::Result<PathBuf> {
    let files: Vec<_> = Tools::iter()
        .filter_map(|name| Some((Tools::get(&name)?, name)))
        .collect();
    let mut hash = Sha256::new();
    for (file, name) in &files {
        hash.update(name.as_bytes());
        hash.update(&file.metadata.sha256_hash());
    }
    let version = crate::auth::hex(&hash.finish()[..8]);
    let tools = workdir::dir("tools")?;
    let dir = tools.join(&version);
    workdir::shared_dir(&dir)?;
    let mut wrote = false;
    for (file, name) in &files {
        let tool = dir.join(&**name);
        if tool.exists() {
            continue;
        }
        // Written beside it and renamed, so a half-written tool is never taken for a whole one.
        let partial = tools.join(format!(".{}", uuid::Uuid::new_v4().simple()));
        if let Err(e) = write(file, &partial).and_then(|()| fs::rename(&partial, &tool)) {
            let _ = fs::remove_file(&partial);
            return Err(io::Error::other(format!("{name}: {e}")));
        }
        wrote = true;
    }
    // Older versions' tools. Their vms that are still running keep going; qemu has its file open.
    if wrote {
        for entry in fs::read_dir(&tools)?.flatten() {
            let name = entry.file_name();
            if name != *version && !name.to_string_lossy().starts_with('.') {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
    Ok(dir)
}

fn write(file: &rust_embed::EmbeddedFile, to: &Path) -> io::Result<()> {
    let mut out = fs::File::create_new(to)?;
    out.set_permissions(fs::Permissions::from_mode(0o755))?;
    let mut decoder =
        ruzstd::decoding::StreamingDecoder::new(&*file.data).map_err(io::Error::other)?;
    io::copy(&mut decoder, &mut out)?;
    Ok(())
}

#[cfg(test)]
#[path = "../test/tools.rs"]
mod tests;
