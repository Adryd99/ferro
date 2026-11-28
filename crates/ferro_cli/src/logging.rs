//! Structured logging on stderr (`tracing`): compact text for humans, JSON Lines with `--json`.

use tracing_subscriber::filter::LevelFilter;

use crate::cli::LogLevel;

/// Installs the global subscriber. Logs always go to stderr so stdout stays parseable.
pub fn init(level: LogLevel, json: bool) {
    let builder = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(LevelFilter::from(level));
    // `try_init` fails only if a subscriber is already installed; keeping the first is correct.
    let _ = if json {
        builder
            .json()
            .with_current_span(true)
            .with_span_list(false)
            .try_init()
    } else {
        builder.compact().with_target(false).try_init()
    };
}
