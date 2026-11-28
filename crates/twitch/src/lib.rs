pub mod badges;
pub mod chat;
pub mod emotes;
pub mod gql;
pub mod helix;
pub mod irc;

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("other-place/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .expect("http client")
}
