const LINES: &[&str] = &[
    "not home, not work. somewhere in between.",
    "pull up a chair; the regulars won't mind.",
    "you don't need a reason to be here.",
    "the conversation is the main event.",
    "a room that's open when you are.",
    "come as you are, leave when you like.",
    "somewhere the lights are always on.",
    "a familiar crowd, a few new faces.",
    "nobody's keeping score in here.",
    "a front porch for the internet.",
    "your corner table is still free.",
    "say hi, or just sit with it.",
    "the door's open. it usually is.",
    "a place to be, between places.",
];

const LATE: &[&str] = &[
    "last call. the room stays open anyway.",
    "the night shift is the friendliest one.",
    "just the regulars now.",
    "someone's always up. tonight it's you.",
    "the chairs are up, but nobody's leaving.",
];

pub fn of_the_day(place: &str) -> &'static str {
    let day = chrono::Local::now().date_naive().to_string();
    let h = format!("{day}/{place}").bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    use chrono::Timelike;
    let lines = if (1..5).contains(&chrono::Local::now().hour()) { LATE } else { LINES };
    lines[(h % lines.len() as u64) as usize]
}

pub fn whos_around() -> String {
    use chrono::Timelike;
    let when = match chrono::Local::now().hour() {
        5..=11 => "this morning",
        12..=16 => "this afternoon",
        17..=21 => "tonight",
        _ => "at this hour",
    };
    format!("who's around {when}.")
}
