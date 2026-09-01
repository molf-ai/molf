// A toy t!() macro: identity for plain strings, format! for interpolation.
macro_rules! t {
    ($msg:literal) => { $msg.to_string() };
    ($msg:literal, $($rest:tt)*) => { format!($msg, $($rest)*) };
}

fn main() {
    println!("{}", t!("Plugin is not responding"));
    println!("{}", t!("plugin restarted ({count})", count = 3));
    let s = t!("Source Control");
    // Bare literals with no marker at all:
    let bare = "No snapshot from the plugin yet";
    let assembled = String::from("Changes") + " - " + "3 files";
    eprintln!("{s} {bare} {assembled}");
}
