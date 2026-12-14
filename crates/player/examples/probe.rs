use std::time::{Duration, Instant};

fn main() {
    env_logger::init();
    let args: Vec<String> = std::env::args().collect();
    let source = match (args.get(1).map(|s| s.as_str()), args.get(2)) {
        (Some("vod"), Some(id)) => player::Source::Vod { id: id.clone(), start: args.get(3).and_then(|s| s.parse().ok()).unwrap_or(0.0) },
        (Some("clip"), Some(slug)) => player::Source::Clip { slug: slug.clone(), start: 0.0 },
        (_, Some(ch)) => player::Source::Live { channel: ch.clone() },
        _ => { eprintln!("usage: probe live|vod|clip <id>"); return; }
    };
    let p = player::Player::new(player::PlayerOptions { volume: 0.0, ..Default::default() });
    p.open(source);
    let start = Instant::now();
    let mut shown = 0u64;
    let mut last_print = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        if p.poll_frame().is_some() { shown += 1; }
        std::thread::sleep(Duration::from_millis(4));
        if last_print.elapsed() > Duration::from_secs(1) {
            last_print = Instant::now();
            let s = p.status();
            println!("{:>5.1}s state={:?} pos={:.2} dur={:?} buf={:.2} q={:?} size={:?} shown={} decoded={} dropped={} decoder={:?} lat={:?} ads={:?} muted_segs={} in_muted={} err={:?}",
                start.elapsed().as_secs_f64(), s.state, s.position, s.duration.map(|d| d.round()), s.buffered, s.quality, s.video_size, shown, s.decoded_frames, s.dropped_frames, s.decoder, s.latency.map(|l| (l*10.0).round()/10.0), s.ads.showing_ad, s.muted_segments.len(), s.is_in_muted_segment(), s.error);
        }
    }
}
