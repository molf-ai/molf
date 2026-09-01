rust_i18n::i18n!("locales", fallback = "en");

fn main() {
    rust_i18n::set_locale("en");
    println!("{}", rust_i18n::t!("plugin-not-responding"));
}
