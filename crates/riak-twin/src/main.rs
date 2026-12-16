//! A stand-in for Riak KV 2.2.3 and Riak Search, for development and tests.

mod engine;
mod etf;
mod http;

use clap::{Parser, ValueEnum};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use twin_index::{ERLANG_TERM, Extractors, FlatErlangExtractor};

#[derive(Parser)]
#[command(version, about)]
struct Options {
    /// Where the store file lives.
    #[arg(long, default_value = "./data")]
    data_dir: PathBuf,
    /// Keep everything in memory; nothing survives a stop.
    #[arg(long, conflicts_with = "data_dir")]
    ephemeral: bool,
    /// Milliseconds between a write and its visibility in search, like Riak's lag.
    #[arg(long, default_value_t = 1000)]
    index_delay: u64,
    /// Riak HTTP listener.
    #[arg(long, default_value = "127.0.0.1:8098")]
    http: SocketAddr,
    /// Solr listener, for the list of cores.
    #[arg(long, default_value = "127.0.0.1:8093")]
    solr: SocketAddr,
    /// Fields of objects stored as Erlang terms (`application/x-erlang-binary`).
    #[arg(long, value_enum, default_value_t = ErlangFields::Flat)]
    erlang_fields: ErlangFields,
    /// Atoms that mean "no value" in Erlang terms, separated by commas: not indexed.
    #[arg(long, value_delimiter = ',', default_value = "nil")]
    erlang_null: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ErlangFields {
    /// Nested keys joined with `_`. The extractor of a cluster may have other rules.
    Flat,
    /// None, like Riak without a custom extractor: only the key is searchable.
    None,
}

pub fn now_ms() -> i64 {
    let since_epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    since_epoch.as_millis() as i64
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .init();
    let options = Options::parse();

    let store = if options.ephemeral {
        twin_store::in_memory()
    } else {
        twin_store::open(&options.data_dir)?
    };
    let delay = Duration::from_millis(options.index_delay);
    let extractors = match options.erlang_fields {
        ErlangFields::Flat => {
            tracing::info!(
                "fields of Erlang terms follow the twin's own rules, a cluster may have others"
            );
            let extractor = FlatErlangExtractor::new(options.erlang_null);
            Extractors::stock().with(ERLANG_TERM, Arc::new(extractor))
        }
        ErlangFields::None => Extractors::stock(),
    };
    let engine =
        tokio::task::spawn_blocking(move || engine::Engine::start(store, extractors, delay))
            .await??;
    let app = http::App { engine };

    let kv = tokio::net::TcpListener::bind(options.http).await?;
    let solr = tokio::net::TcpListener::bind(options.solr).await?;
    tracing::info!(
        http = %kv.local_addr()?,
        solr = %solr.local_addr()?,
        store = %if options.ephemeral { "memory".into() } else { options.data_dir.display().to_string() },
        index_delay_ms = options.index_delay,
        "riak-twin listening"
    );

    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let stopped = |mut rx: tokio::sync::watch::Receiver<bool>| async move {
        let _ = rx.wait_for(|stop| *stop).await;
    };
    let kv_server = axum::serve(kv, http::kv_router(app.clone()))
        .with_graceful_shutdown(stopped(stop_rx.clone()));
    let solr_server =
        axum::serve(solr, http::solr_router(app)).with_graceful_shutdown(stopped(stop_rx));
    let kv_task = tokio::spawn(async move { kv_server.await });
    let solr_task = tokio::spawn(async move { solr_server.await });

    shutdown_signal().await;
    tracing::info!("stopping");
    let _ = stop_tx.send(true);
    kv_task.await??;
    solr_task.await??;
    tracing::info!("stopped");
    Ok(())
}

async fn shutdown_signal() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}
