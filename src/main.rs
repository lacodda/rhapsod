use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use rhapsod::{app, auth, config, db, library, revisions};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

/// A self-hosted reader for a markdown library: progress, notes and spaced
/// repetition.
#[derive(Parser)]
#[command(version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the HTTP server: the API and the reading app.
    Serve,
    /// Put a reader's side back into a database from an export.
    ///
    /// For a stand that was rebuilt: the image is pulled again and the library
    /// republished from the vault, but what the reader did exists nowhere else
    /// unless it was carried out. Rows that are already there are left alone,
    /// so running this against a live stand cannot overwrite anything.
    Restore {
        /// The export document, as `GET /api/export` produces it.
        file: std::path::PathBuf,
    },
    /// Say whether this stand is well: library, database, backups, app, door.
    ///
    /// The questions asked when something is wrong are always the same ones,
    /// and each used to have its own way of being asked - a curl, a docker
    /// run with a volume mounted, a look in a directory. This asks them
    /// together, against the configuration the server itself runs on.
    ///
    /// Exits non-zero only when something stops the stand doing its job, so
    /// it can be the last line of a deployment script.
    Doctor,
    /// Hash a password for `RHAPSOD_PASSWORD_HASH`.
    ///
    /// Without a hash to put in the variable, locking a stand means finding
    /// an Argon2 tool elsewhere, and most of what turns up online is a web
    /// form asking for the password.
    Hash {
        /// The password to hash. Prompted for if omitted.
        password: Option<String>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    // Arguments first: `--help` and `--version` answer anywhere, including
    // next to a .env this program cannot read.
    let cli = Cli::parse();

    // Loaded before the logger so RUST_LOG can live in .env too. A missing
    // file is normal: in production the environment is set by the deployment.
    match dotenvy::dotenv() {
        Ok(_) | Err(dotenvy::Error::Io(_)) => {}
        Err(error) => return Err(error).context("failed to read .env"),
    }

    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("rhapsod=info,tower_http=info")))
        .init();

    // The configuration is read only where it is needed: hashing a password
    // is the first thing an owner does, before there is a library to point
    // RHAPSOD_CONTENT_DIR at.
    match cli.command {
        Some(Command::Hash { password }) => {
            let password = match password {
                Some(password) => password,
                None => rpassword::prompt_password("Password: ").context("failed to read the password")?,
            };
            anyhow::ensure!(!password.trim().is_empty(), "an empty password is not a password");
            println!("{}", auth::hash(&password)?);
            Ok(())
        }
        Some(Command::Doctor) => {
            let report = rhapsod::doctor::examine(&config::Config::from_env()?).await?;
            print!("{report}");
            // Only an illness is an error. A stand with no backup yet, or an
            // empty library on a machine set up this morning, is worth saying
            // and not worth failing a deployment over: a check that stops a
            // script for those gets worked around rather than fixed.
            if report.is_ill() {
                std::process::exit(1);
            }
            Ok(())
        }
        Some(Command::Restore { file }) => {
            let config = config::Config::from_env()?;
            let document = tokio::fs::read_to_string(&file)
                .await
                .with_context(|| format!("failed to read the export at {}", file.display()))?;
            let export: rhapsod::restore::Export = serde_json::from_str(&document).with_context(|| format!("{} is not an export document", file.display()))?;

            let pool = db::connect(&config.database_url).await?;
            let done = rhapsod::restore::restore(&pool, &export).await?;
            // Closed before the report, for the same reason the server closes
            // on the way out: the database is left as one whole file.
            pool.close().await;

            println!(
                "restored {} pieces of reading state, {} notes, {} quotes, {} schedules, {} bookmarks, {} requests, {} reactions, {} typos, {} openings from an export taken at {}",
                done.reading,
                done.notes,
                done.quotes,
                done.reviews,
                done.bookmarks,
                done.requests,
                done.reactions,
                done.typos,
                done.openings,
                export.exported_at
            );
            // Silence about what was skipped would read as "nothing to do"
            // when the real answer is "this stand already had it".
            let skipped = (export.reading.len() - done.reading)
                + (export.notes.len() - done.notes)
                + (export.quotes.len() - done.quotes)
                + (export.reviews.len() - done.reviews)
                + (export.bookmarks.len() - done.bookmarks)
                + (export.requests.len() - done.requests)
                + (export.reactions.len() - done.reactions)
                + (export.typos.len() - done.typos)
                + (export.openings.len() - done.openings);
            if skipped > 0 {
                println!("{skipped} rows were already there and were left alone");
            }
            Ok(())
        }
        // Running the binary with no arguments serves, which is what a
        // container image or a systemd unit expects.
        None | Some(Command::Serve) => serve(&config::Config::from_env()?).await,
    }
}

async fn serve(config: &config::Config) -> Result<()> {
    // The library is the reason the server exists; a directory that is not
    // there is a deployment error and is reported before anything listens.
    anyhow::ensure!(
        config.content_dir.is_dir(),
        "RHAPSOD_CONTENT_DIR is not a directory: {}",
        config.content_dir.display()
    );

    let pool = db::connect(&config.database_url).await?;

    // The index is built before the port is bound: a server that answers
    // before it has read the library would serve an empty one for the first
    // seconds after every restart.
    let content_dir = config.content_dir.clone();
    let library = tokio::task::spawn_blocking(move || library::Library::load(&content_dir))
        .await
        .context("the library could not be indexed")??;
    tracing::info!(pieces = library.len(), sections = library.sections().len(), "library indexed");

    // The files may have changed while the stand was down, and the library
    // served from here on is the one the next publication is compared with.
    match revisions::settle(&pool, &library).await {
        Ok(publication) => tracing::info!(changes = publication.summary(), "library recorded"),
        Err(error) => tracing::warn!(%error, "what changed in the library could not be recorded"),
    }

    // A copy a day of the one file that cannot be republished. Spawned rather
    // than awaited: a stand that refused to serve because it could not write a
    // backup would make the safety net the thing that breaks.
    match db::file_of(&config.database_url) {
        Ok(file) => rhapsod::backup::spawn(pool.clone(), file),
        Err(error) => tracing::warn!(%error, "backups are off: the database path could not be worked out"),
    }

    let listener = TcpListener::bind(config.addr)
        .await
        .with_context(|| format!("failed to bind {}", config.addr))?;
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        addr = %config.addr,
        content = %config.content_dir.display(),
        "rhapsod listening"
    );

    axum::serve(
        listener,
        app::router(pool.clone(), &config.web_dir, library, config.content_dir.clone(), config.password_hash.clone()),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .context("server error")?;

    // Closed rather than dropped with the process: the last connection to
    // close folds the write-ahead log back into the database file. A stopped
    // stand is then one whole file, which is what a copy taken after
    // `docker compose stop` relies on; a stand killed with its log beside it
    // loses nothing, but a copy of the database alone would.
    pool.close().await;
    tracing::info!("database closed");
    Ok(())
}

/// Ctrl-C at a terminal, or SIGTERM from whatever runs the server.
///
/// In a container the server is process 1, and `docker compose stop` sends
/// SIGTERM, not SIGINT. Listening for Ctrl-C alone meant every stop waited out
/// Docker's ten seconds and ended in a kill, with the database never closed.
async fn shutdown_signal() {
    let interrupt = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(%error, "failed to install the interrupt handler");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::error!(%error, "failed to install the terminate handler");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = interrupt => {}
        () = terminate => {}
    }
    tracing::info!("shutting down");
}
