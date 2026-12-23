use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=assets/opticx-icon.png");
    let ico = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("opticx.ico");
    image::open("assets/opticx-icon.png")
        .unwrap()
        .resize_exact(256, 256, image::imageops::FilterType::Lanczos3)
        .save(&ico)
        .unwrap();
    let mut res = winresource::WindowsResource::new();
    res.set_icon(ico.to_str().unwrap());
    res.set("ProductName", "Optic X Studio");
    res.set("FileDescription", "Optic X Studio");
    res.compile().unwrap();
}
