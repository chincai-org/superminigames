fn main() {
    // The origin is baked in at build time for the mobile shells (see `main.rs`);
    // without this a changed `SMG_APP_URL` would not trigger a rebuild.
    println!("cargo:rerun-if-env-changed=SMG_APP_URL");
    tauri_build::build();
}
