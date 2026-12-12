pub fn get(path: &str) -> Option<&'static [u8]> {
    Some(match path {
        "ax/art/search-ring.svg" => include_bytes!("../assets/ax/art/search-ring.svg"),
        "ax/art/search.svg" => include_bytes!("../assets/ax/art/search.svg"),
        _ => return None,
    })
}
