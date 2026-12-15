fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=assets/profiledeck.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let copyright = concat!("© ", env!("CARGO_PKG_AUTHORS"));
        winresource::WindowsResource::new()
            .set_icon("assets/profiledeck.ico")
            .set("ProductName", "ProfileDeck")
            .set("FileDescription", "ProfileDeck")
            .set("CompanyName", copyright)
            .set("LegalCopyright", copyright)
            .compile()?;
    }
    Ok(())
}
