//! Layer 1 (TS1): the service against temporary directories and a real `git`,
//! with a watcher the test controls. No daemon, no window, no socket.

mod diffs;
mod directories;
mod files;
mod live;
mod support;
