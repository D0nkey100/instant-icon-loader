//! Stand-in for the `webbrowser` crate: opens a link with the default browser.

pub fn open(url: &str) -> std::io::Result<()> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a web link"));
    }
    std::process::Command::new("explorer").arg(url).spawn().map(|_| ())
}
