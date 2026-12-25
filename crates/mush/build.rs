//! The portal pages come from `web/dist`. Without them, the program gets a short page that
//! tells how to make them, so `cargo build` works without Node.js.
use std::path::Path;

fn main() {
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/dist");
    println!("cargo:rerun-if-changed={}", dist.display());
    if !dist.join("index.html").exists() {
        std::fs::create_dir_all(&dist).expect("cannot make web/dist");
        std::fs::write(
            dist.join("index.html"),
            "<!DOCTYPE html><title>mush</title><p>This program has no portal pages. \
             Run <code>npm install</code> and <code>npm run build</code> in <code>web</code>, \
             then build mush again.</p>",
        )
        .expect("cannot write web/dist/index.html");
    }
    #[cfg(windows)]
    properties();
}

/// What Windows shows in the properties of `mush.exe`. The version comes from Cargo.
#[cfg(windows)]
fn properties() {
    println!("cargo:rerun-if-changed=build.rs");
    winresource::WindowsResource::new()
        .set("ProductName", "mush")
        .set("FileDescription", "mush: manage the computers that you own")
        .set("CompanyName", "mush project")
        .set("OriginalFilename", "mush.exe")
        .set("InternalName", "mush")
        .set("Comments", "https://github.com/nquandt/mush")
        .compile()
        .expect("cannot add the properties to mush.exe");
}
