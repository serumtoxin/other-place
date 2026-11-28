use futures::StreamExt;
#[tokio::main]
async fn main() {
    let id = std::env::args().nth(1).unwrap_or("71092938".into());
    let (ev, mut rx) = twitch::badges::SevenTvEvents::start(&tokio::runtime::Handle::current());
    ev.subscribe_channel(&id);
    let t = tokio::time::sleep(std::time::Duration::from_secs(20));
    tokio::pin!(t);
    let mut n = 0;
    loop { tokio::select! { _ = &mut t => break, e = rx.next() => { n += 1; if n < 6 { println!("{e:?}"); } } } }
    println!("{n} events");
    let http = twitch::http_client();
    println!("7tv ch {}", twitch::emotes::seventv_channel(&http, &id).await.unwrap().len());
    println!("7tv gl {}", twitch::emotes::seventv_global(&http).await.unwrap().len());
    println!("ffz ch {}", twitch::emotes::ffz_channel(&http, &id).await.unwrap().emotes.len());
    println!("ffz gl {}", twitch::emotes::ffz_global(&http).await.unwrap().len());
    println!("bttv gl {}", twitch::emotes::bttv_global(&http).await.unwrap().len());
    println!("ffz badges users {}", twitch::badges::ffz_badges(&http).await.unwrap().len());
    println!("bttv badges users {}", twitch::badges::bttv_badges(&http).await.unwrap().len());
    println!("chatterino badges users {}", twitch::badges::chatterino_badges(&http).await.unwrap().len());
    let rm = twitch::chat::recent_messages(&http, "xqc", 20).await.unwrap();
    println!("recent {} first {:?}", rm.len(), rm.first().map(|m| (&m.display_name, &m.text)));
}
