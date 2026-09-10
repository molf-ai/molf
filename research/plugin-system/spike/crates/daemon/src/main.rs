//! The daemon on its own, for tests and for a service unit. In the product
//! this is the same executable as the client, called with `--daemon`.
fn main() -> anyhow::Result<()> {
    molf_daemon::run()
}
