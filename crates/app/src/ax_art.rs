pub fn get(path: &str) -> Option<&'static [u8]> {
    Some(match path {
        "ax/art/search-ring.svg" => include_bytes!("../assets/ax/art/search-ring.svg"),
        "ax/art/search.svg" => include_bytes!("../assets/ax/art/search.svg"),
        "ax/art/topo.svg" => include_bytes!("../assets/ax/art/topo.svg"),
        "ax/mark/full-p.svg" => include_bytes!("../assets/ax/mark/full-p.svg"),
        "ax/mark/full.svg" => include_bytes!("../assets/ax/mark/full.svg"),
        "ax/mark/l0.svg" => include_bytes!("../assets/ax/mark/l0.svg"),
        "ax/mark/l1.svg" => include_bytes!("../assets/ax/mark/l1.svg"),
        "ax/mark/l2.svg" => include_bytes!("../assets/ax/mark/l2.svg"),
        "ax/mark/l3.svg" => include_bytes!("../assets/ax/mark/l3.svg"),
        "ax/mark/l4.svg" => include_bytes!("../assets/ax/mark/l4.svg"),
        _ => return None,
    })
}
