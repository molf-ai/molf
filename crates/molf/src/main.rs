//! molf: one executable, two roles (A1).
//!
//!   molf [DIR]      the window: connect to the daemon (start one if none
//!                   answers), restore the windows, and with DIR open one more
//!                   in that folder
//!   molf --daemon   the service that owns the sessions

mod fonts;
mod gui;
mod i18n;

fn main() {
    i18n::follow_system_language();
    std::process::exit(gui::run());
}
