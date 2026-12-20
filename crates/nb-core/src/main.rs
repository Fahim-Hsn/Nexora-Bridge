//! nexora-bridge-daemon entry point.

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        proto = nb_protocol::PROTO_VERSION,
        port = nb_net::DEFAULT_PORT,
        "nexora-bridge-daemon starting (skeleton — v0.1 not implemented yet)"
    );
    Ok(())
}
