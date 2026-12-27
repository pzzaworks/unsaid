//! Reads the conversations coding agents leave on disk into one event model.
//!
//! Every agent stores its transcripts differently. This crate turns them into
//! a [`Session`]: an ordered list of what the user typed, what a program put in
//! the user's place, what the agent said, which tools it called and what those
//! tools answered. Agents without a
//! readable local log can be captured through their hooks (see [`hook`]). [`setup`]
//! registers a tool with those hooks, with a [`skill`] beside them, and [`reply`] answers through them. [`pages`]
//! keeps what a tool took from each conversation, and [`words`] prepares what was
//! said in one for being told in another.

pub mod action;
pub mod discover;
pub mod hook;
pub mod model;
pub mod pages;
pub mod parse;
pub mod reply;
pub mod seek;
pub mod setup;
pub mod shell;
pub mod skill;
pub mod words;

pub use action::{Action, actions};
pub use discover::{Source, discover, helpers, latest, load, map_sessions, map_sources};
pub use model::{Event, EventKind, Session};

/// Ends quietly when the reader of our output has left, as in `| head`.
pub fn allow_closed_pipe() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info.payload().downcast_ref::<String>().map_or("", String::as_str);
        if message.starts_with("failed printing to stdout") && message.contains("Broken pipe") {
            std::process::exit(0);
        }
        report(info);
    }));
}
