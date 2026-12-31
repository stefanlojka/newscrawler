//! Small things that several modules do to text.

/// A value on one line: control characters, C1 included, become spaces, so that nothing a site
/// wrote can drive the terminal it is printed on.
pub fn one_line(v: &str) -> String {
    v.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_owned()
}

/// An environment variable, or `None` when it is empty or a settings file asked for it and it was not set.
pub fn env(name: &str) -> Option<String> {
    let v = std::env::var_os(name)?.to_string_lossy().trim().to_owned();
    (!v.is_empty() && v != format!("${{{name}:-}}")).then_some(v)
}

/// What the system says went wrong, without the number of the error.
pub fn why(e: &std::io::Error) -> String {
    let text = e.to_string();
    text.split(" (os error").next().unwrap_or(&text).to_owned()
}
