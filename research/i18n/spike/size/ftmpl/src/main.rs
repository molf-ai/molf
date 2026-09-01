use fluent_templates::{static_loader, Loader};

static_loader! {
    static LOCALES = {
        locales: "./locales",
        fallback_language: "en",
    };
}

fn main() {
    let en = "en".parse().expect("langid");
    println!("{}", LOCALES.lookup(&en, "plugin-not-responding"));
}
