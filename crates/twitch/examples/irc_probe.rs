use futures::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (login, token, channel) = (&a[1], &a[2], &a[3]);
    let (ws, _) = tokio_tungstenite::connect_async("wss://irc-ws.chat.twitch.tv:443").await.unwrap();
    let (mut sink, mut stream) = ws.split();
    for l in [
        "CAP REQ :twitch.tv/tags twitch.tv/commands twitch.tv/membership".to_string(),
        if token == "-" { "PASS SCHMOOPIIE".to_string() } else { format!("PASS oauth:{token}") },
        format!("NICK {login}"),
        format!("JOIN #{channel}"),
    ] {
        sink.send(Message::text(l)).await.unwrap();
    }
    let secs: u64 = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(6);
    let deadline = tokio::time::sleep(std::time::Duration::from_secs(secs));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => break,
            m = stream.next() => match m {
                Some(Ok(Message::Text(t))) => for l in t.lines() {
                    if l.contains("PRIVMSG") && secs <= 6 { continue }
                    println!("< {}", l.chars().take(220).collect::<String>());
                },
                _ => break,
            }
        }
    }
}
