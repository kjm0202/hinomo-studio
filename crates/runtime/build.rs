use std::{env, fs, path::PathBuf};
fn main() {
    let list = "../../scripts/portable-files.txt";
    println!("cargo:rerun-if-changed={list}");
    let mut entries = String::from("&[\n");
    for path in fs::read_to_string(list).unwrap().lines() {
        let source = format!("../../{path}");
        println!("cargo:rerun-if-changed={source}");
        let bytes = fs::read(source).unwrap();
        let hash = ring::digest::digest(&ring::digest::SHA256, &bytes);
        entries.push_str(&format!(
            "({path:?},{},{:?}),\n",
            bytes.len(),
            hash.as_ref()
        ));
    }
    entries.push(']');
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("owned.rs"),
        entries,
    )
    .unwrap();
}
