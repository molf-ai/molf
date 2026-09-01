fn main() {
    let a = gettext("Hello from gettext call");
    let b = gettext!("Hello from gettext macro");
    println!("{a}{b}");
}
