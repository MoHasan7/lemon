// Embeds the app icon and version info into lemon.exe.
// Runs only when building on Windows (GitHub Actions or build.bat).
#[cfg(not(windows))]
use winresource as _;

fn main() {
    println!("cargo:rerun-if-changed=assets/lemon.ico");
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
