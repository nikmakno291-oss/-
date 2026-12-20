fn main() {
    println!("cargo:rerun-if-changed=assets/AndroidControl.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winres::WindowsResource::new();
        resource.set_icon("assets/AndroidControl.ico");
        resource.set("FileDescription", "AndroidControl");
        resource.set("ProductName", "AndroidControl");
        resource.compile().expect("failed to embed AndroidControl Windows icon");
    }
}
