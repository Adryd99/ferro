//! The logs of the tests: a `tracing` subscriber that keeps the errors logged on this thread,
//! one line each (`message; field=value; ...`), so a test can check what the trainer reports.

use std::fmt;
use std::sync::{Arc, Mutex, OnceLock};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

/// The error lines logged while it is the default subscriber.
#[derive(Clone, Default)]
struct Errors(Arc<Mutex<Vec<String>>>);

/// One event as a line.
#[derive(Default)]
struct Line(String);

impl Line {
    fn push(&mut self, field: &Field, value: &dyn fmt::Display) {
        if !self.0.is_empty() {
            self.0.push_str("; ");
        }
        if field.name() == "message" {
            self.0.push_str(&value.to_string());
        } else {
            self.0.push_str(&format!("{}={value}", field.name()));
        }
    }
}

impl Visit for Line {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.push(field, &format_args!("{value:?}"));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.push(field, &value);
    }
}

impl Subscriber for Errors {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        if *event.metadata().level() != Level::ERROR {
            return;
        }
        let mut line = Line::default();
        event.record(&mut line);
        if let Ok(mut lines) = self.0.lock() {
            lines.push(line.0);
        }
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

/// Runs `f` and returns the errors it logged on this thread, in order.
pub(crate) fn errors(f: impl FnOnce()) -> Vec<String> {
    // With a single registered dispatcher `tracing` caches the interest of a callsite from the
    // thread that hits it first (another test, without a subscriber): a second dispatcher that
    // lives forever makes it ask every dispatcher, so no error of `f` is filtered out.
    static SECOND: OnceLock<tracing::Dispatch> = OnceLock::new();
    SECOND.get_or_init(|| tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new()));
    let errors = Errors::default();
    tracing::subscriber::with_default(errors.clone(), f);
    errors
        .0
        .lock()
        .map(|lines| lines.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::errors;

    #[test]
    fn only_the_errors_of_the_closure_are_kept() {
        let lines = errors(|| {
            tracing::warn!("not an error");
            tracing::error!(weapon = "player/weapon", problems = %"a; b", "it cannot fire");
        });
        assert_eq!(
            lines,
            ["it cannot fire; weapon=player/weapon; problems=a; b"]
        );
        assert!(errors(|| {}).is_empty());
    }
}
