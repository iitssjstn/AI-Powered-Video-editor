use cutline_server::{config::Config, start};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,sqlx=warn".into()),
        )
        .init();
    let running = start(Config::from_env(), None).await?;
    tokio::select! {
        r = running.server => r??,
        _ = tokio::signal::ctrl_c() => {}
    }
    Ok(())
}
