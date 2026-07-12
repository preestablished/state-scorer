//! state-scorerd — the tonic server binary (gRPC :7440, HTTP :7441).

use std::path::PathBuf;
use std::sync::Arc;

use clap::Parser;

use scorer_proto::StateScorerServer;
use scorer_service::{Config, ScorerService};

#[derive(Parser, Debug)]
#[command(name = "state-scorerd", version)]
struct Args {
    /// gRPC listen address
    #[arg(long, env = "SCORER_GRPC_ADDR", default_value = "0.0.0.0:7440")]
    grpc_addr: std::net::SocketAddr,
    /// HTTP /healthz + /metrics listen address
    #[arg(long, env = "SCORER_HTTP_ADDR", default_value = "0.0.0.0:7441")]
    http_addr: std::net::SocketAddr,
    /// Data directory (checkpoint blobs live under checkpoints/)
    #[arg(long, env = "SCORER_DATA_DIR", default_value = "./data")]
    data_dir: PathBuf,
    /// Server-side inflight ScoreBatch cap
    #[arg(long, env = "SCORER_MAX_INFLIGHT", default_value_t = 4)]
    max_inflight: usize,
    /// Max items per batch
    #[arg(long, env = "SCORER_MAX_BATCH", default_value_t = 256)]
    max_batch: usize,
    /// Checkpoints retained per experiment
    #[arg(long, env = "SCORER_KEEP_CHECKPOINTS", default_value_t = 8)]
    keep_checkpoints: usize,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let args = Args::parse();
    let config = Config {
        grpc_addr: args.grpc_addr,
        http_addr: args.http_addr,
        data_dir: args.data_dir,
        max_batch: args.max_batch,
        max_inflight_batches: args.max_inflight,
        keep_checkpoints: args.keep_checkpoints,
        ..Config::default()
    };

    let service = ScorerService::new(config.clone(), Arc::new(scorer_archive::SystemClock));
    let registry = service.registry.clone();

    let http = axum::serve(
        tokio::net::TcpListener::bind(config.http_addr).await?,
        scorer_service::http::router(registry),
    );
    tracing::info!(addr = %config.http_addr, "http listening");

    let grpc = tonic::transport::Server::builder()
        .tcp_nodelay(true)
        .add_service(StateScorerServer::new(service).max_decoding_message_size(64 * 1024 * 1024))
        .serve(config.grpc_addr);
    tracing::info!(addr = %config.grpc_addr, version = %scorer_service::version_string(), "grpc listening");

    tokio::select! {
        r = grpc => r?,
        r = http => r?,
        _ = tokio::signal::ctrl_c() => tracing::info!("shutting down"),
    }
    Ok(())
}
