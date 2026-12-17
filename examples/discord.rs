use soulsteads_chat::{
    Reply,
    discord::{Discord, Scope},
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let allowed_user = std::env::var("DISCORD_ALLOWED_USER_ID")?;
    let discord = Discord::new(
        std::env::var("DISCORD_BOT_TOKEN")?,
        std::env::var("DISCORD_BOT_USER_ID")?,
    )?;
    let mut gateway = discord.connect(Scope::DirectMessages).await?;
    eprintln!("Listening for direct messages from the allowed user.");
    loop {
        let message = gateway.next_message().await?;
        if message.sender_id() == allowed_user && message.text().trim() == "ping" {
            discord.reply(&message, "pong").await?;
        }
    }
}
