use player::{Player, PlayerOptions, Source};
use std::time::{Duration, Instant};

fn watch(p: &Player, d: Duration) {
    let until = Instant::now() + d;
    while Instant::now() < until {
        p.poll_frame();
        std::thread::sleep(Duration::from_millis(4));
    }
}

fn main() {
    env_logger::init();
    let id = std::env::args().nth(1).expect("vod id");
    let p = Player::new(PlayerOptions::default());
    p.open(Source::Vod { id, start: 0.0 });
    watch(&p, Duration::from_secs(3));
    for i in 0..200 {
        p.seek((i * 71 % 15000) as f64);
        watch(&p, Duration::from_millis(8));
    }
    p.seek(3600.0);
    for _ in 0..10 {
        watch(&p, Duration::from_millis(500));
        let s = p.status();
        println!("{:?} pos={:.1} err={:?}", s.state, s.position, s.error);
    }
}
