fn main() {
    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/icons/gitty.ico");
        res.set("ProductName", "Gitty");
        res.set("FileDescription", "Gitty - Native Git Diff & Commit Client");
        if let Err(err) = res.compile() {
            println!("cargo:warning=Failed to embed Windows icon resource: {err}");
        }
    }
}
