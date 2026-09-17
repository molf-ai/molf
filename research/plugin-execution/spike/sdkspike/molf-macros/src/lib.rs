//! `#[molf::plugin]` and the three identifier derives. The derives share one
//! body: an enum variant becomes `kebab-name` or `kebab-name:arg:arg` on the
//! wire, so a typo in the code is a compile error and a stale string from an
//! old host is a decode failure the SDK logs, never a silent `_ => {}`.
use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::{Data, DeriveInput, Fields, ItemStruct, parse_macro_input};

#[proc_macro_attribute]
pub fn plugin(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let st = parse_macro_input!(item as ItemStruct);
    let name = &st.ident;
    // Local aliases shadow the prelude's generic names, so the author writes
    // `Event` and `ViewEvent` without `<Self>`.
    quote! {
        #st
        #[allow(dead_code)]
        type Event = molf::Event<#name>;
        #[allow(dead_code)]
        type ViewEvent = molf::ViewEvent<#name>;
        fn main() { molf::run::<#name>() }
    }
    .into()
}

fn kebab(s: &str) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 { out.push('-'); }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn ident_impl(input: DeriveInput, marker: &str) -> TokenStream {
    let name = &input.ident;
    let marker = format_ident!("{marker}");
    let Data::Enum(e) = &input.data else { panic!("identifier derives take an enum") };
    let mut enc = Vec::new();
    let mut dec = Vec::new();
    for v in &e.variants {
        let vi = &v.ident;
        let wire = kebab(&vi.to_string());
        match &v.fields {
            Fields::Unit => {
                enc.push(quote! { Self::#vi => ::std::string::String::from(#wire) });
                dec.push(quote! { (#wire, []) => Some(Self::#vi) });
            }
            Fields::Unnamed(f) => {
                let n = f.unnamed.len();
                let binds: Vec<_> = (0..n).map(|i| format_ident!("a{i}")).collect();
                enc.push(quote! {
                    Self::#vi(#(#binds),*) => {
                        let mut s = ::std::string::String::from(#wire);
                        #( s.push(':'); s.push_str(&molf::Arg::to_arg(#binds)); )*
                        s
                    }
                });
                dec.push(quote! {
                    (#wire, [#(#binds),*]) => Some(Self::#vi(#(molf::Arg::from_arg(#binds)?),*))
                });
            }
            Fields::Named(_) => panic!("identifier variants take positional arguments"),
        }
    }
    quote! {
        impl molf::Ident for #name {
            fn encode(&self) -> ::std::string::String {
                match self { #(#enc),* }
            }
            fn decode(s: &str) -> Option<Self> {
                let mut it = s.split(':');
                let head = it.next()?;
                let args: Vec<&str> = it.collect();
                match (head, args.as_slice()) {
                    #(#dec,)*
                    _ => None,
                }
            }
        }
        impl molf::marker::#marker for #name {}
    }
    .into()
}

#[proc_macro_derive(Act)]
pub fn derive_act(input: TokenStream) -> TokenStream {
    ident_impl(parse_macro_input!(input as DeriveInput), "Act")
}

#[proc_macro_derive(Tag)]
pub fn derive_tag(input: TokenStream) -> TokenStream {
    ident_impl(parse_macro_input!(input as DeriveInput), "Tag")
}

#[proc_macro_derive(Part)]
pub fn derive_part(input: TokenStream) -> TokenStream {
    ident_impl(parse_macro_input!(input as DeriveInput), "Part")
}
