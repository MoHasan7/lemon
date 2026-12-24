// Embeds the app icon and version info into lemon.exe.
// Runs only when building on Windows (GitHub Actions or build.bat).
#[cfg(not(windows))]
use winresource as _;

fn main() {
    println!("cargo:rerun-if-changed=assets/lemon.ico");
    // 8 MB main-thread stack (Windows default is 1 MB)
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/lemon.ico");
        res.set("ProductName", "Lemon");
        res.set("FileDescription", "Lemon browser");
        res.set("CompanyName", "Lemon");
        if let Err(e) = res.compile() {
            println!("cargo:warning=icon not embedded: {e}");
        }
    }
}
