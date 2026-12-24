//! A single free-only HSM completion. Read the prompt from stdin.
use hyper_stigmergy::{
    llm::{LlmClient, LlmRequest, Message},
    model_config::OPENCODE_FREE_MODEL,
};
use std::io::Read;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut prompt = String::new();
    std::io::stdin().read_to_string(&mut prompt)?;
    anyhow::ensure!(!prompt.trim().is_empty(), "provide a prompt on stdin");
    let reply = LlmClient::new()?
        .chat(LlmRequest {
            model: OPENCODE_FREE_MODEL.to_owned(),
            messages: vec![Message::user(prompt)],
            ..Default::default()
        })
        .await?;
    eprintln!(
        "{} · {} tokens · {} ms",
        reply.model, reply.usage.total_tokens, reply.latency_ms
    );
    println!("{}", reply.content);
    Ok(())
}
