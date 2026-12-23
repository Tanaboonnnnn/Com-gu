//! Interactive TTY dashboard for ComGu-CLI.
//!
//! [`run`] is called from `main` only when the interactive dashboard is
//! selected: `comgu` with no subcommand on an interactive colour terminal, or
//! the explicit `comgu tui` command. Plain commands, `--json` and non-TTY
//! output are untouched.

mod app;
mod layout;
mod live;
mod model;
mod render;
mod text;

pub use live::run;
