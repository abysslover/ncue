use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=web/dist/index.html.gz");
    println!("cargo:rerun-if-changed=web/dist/styles.css.gz");
    println!("cargo:rerun-if-changed=web/dist/app.js.gz");

    for asset in [
        "web/dist/index.html.gz",
        "web/dist/styles.css.gz",
        "web/dist/app.js.gz",
    ] {
        if !Path::new(asset).exists() {
            panic!(
                "missing built web asset `{asset}` — run `bun run build` before `cargo build`"
            );
        }
    }
}
