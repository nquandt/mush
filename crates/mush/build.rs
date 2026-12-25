//! The portal pages come from `web/dist`. Without them, the program gets a short page that
//! tells how to make them, so `cargo build` works without Node.js.
use std::{fmt::Write, path::Path};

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
    docs();
    #[cfg(windows)]
    properties();
}

/// `DOCS` for src/docs.rs: the pages in docs/index.json, with their text.
fn docs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let index = root.join("docs/index.json");
    println!("cargo:rerun-if-changed={}", index.display());
    let index = std::fs::read(&index).expect("cannot read docs/index.json");
    let pages: Vec<serde_json::Value> =
        serde_json::from_slice(&index).expect("docs/index.json is not good");
    let mut out = String::from("static DOCS: &[Doc] = &[\n");
    for p in &pages {
        let get = |k: &str| {
            p[k].as_str()
                .expect("a page has no id, title, about or file")
        };
        let file = root.join(get("file"));
        println!("cargo:rerun-if-changed={}", file.display());
        let text = std::fs::read_to_string(&file).expect("cannot read a page of docs/index.json");
        writeln!(
            out,
            "Doc {{ id: {:?}, title: {:?}, about: {:?}, text: {:?} }},",
            get("id"),
            get("title"),
            get("about"),
            text.replace("\r\n", "\n")
        )
        .expect("cannot write to a string");
    }
    out += "];\n";
    let to = std::env::var("OUT_DIR").expect("Cargo sets OUT_DIR");
    std::fs::write(Path::new(&to).join("docs.rs"), out).expect("cannot write docs.rs");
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
