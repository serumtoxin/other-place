use std::io::Write;
fn main() {
    let ch = std::env::args().nth(1).unwrap();
    let c = player::access::http_client();
    let dev = player::access::random_device_id();
    let tok = player::access::live_access_token(&c, &dev, &ch, "popout", &[]).unwrap();
    let url = player::access::live_master_url(&ch, &player::access::usher_params(), &tok);
    let master = c.get(&url).send().unwrap().text().unwrap();
    let v = player::hls::parse_master(&master, &url);
    let v: Vec<_> = { let mut v = v; v.sort_by_key(|x| std::cmp::Reverse(x.bandwidth)); v };
    println!("variant {}", v[0].name);
    let media = c.get(&v[0].url).send().unwrap().text().unwrap();
    let pl = player::hls::parse_media(&media, &v[0].url);
    let seg = pl.segments.iter().find(|s| !s.prefetch).unwrap();
    let data = c.get(&seg.url).send().unwrap().bytes().unwrap();
    std::fs::write("/tmp/other-place-seg.ts", &data).unwrap();
    let mut d = player::ts::TsDemuxer::new();
    let pes = d.demux(&data);
    let mut f = std::fs::File::create("/tmp/other-place-seg.h264").unwrap();
    let mut n = 0;
    for p in &pes { if p.kind == player::ts::EsKind::Video { f.write_all(&p.data).unwrap(); if n < 3 { println!("pes len {} pts {:?} head {:02x?}", p.data.len(), p.pts, &p.data[..32.min(p.data.len())]); } n += 1; } }
    println!("video pes {n}, total {}", pes.len());
    let nf = std::env::args().nth(2).is_some();
    let mut dec = if nf { openh264::decoder::Decoder::with_api_config(openh264::OpenH264API::from_source(), openh264::decoder::DecoderConfig::new().flush_after_decode(openh264::decoder::Flush::NoFlush)).unwrap() } else { openh264::decoder::Decoder::new().unwrap() };
    let t0 = std::time::Instant::now();
    let mut ok = 0; let mut err = 0;
    for (_, data) in player::ts::video_access_units(&pes) {
        match dec.decode(&data) { Ok(Some(_)) => ok += 1, Ok(None) => {}, Err(e) => { if err < 2 { println!("{e}"); } err += 1 } }
    }
    println!("decoded ok={ok} err={err} in {:?}", t0.elapsed());
}
