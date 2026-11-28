//! `tr!("Ru {x}", "En {x}", args…)`: `format!` in the interface language.
//!
//! Russian and English format directly. For any other language the English
//! text is the key into its translation file (`lang/<code>.toml`); the
//! translated template gets every placeholder filled with the value it has
//! in the English one, formatted the same way (`{err:#}`, `{:02}`, `{}`).

use proc_macro::TokenStream;
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::{Expr, LitStr, Token, parse_macro_input};

struct Input {
    ru: LitStr,
    en: LitStr,
    args: Vec<Expr>,
}

impl Parse for Input {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let ru = input.parse()?;
        input.parse::<Token![,]>()?;
        let en = input.parse()?;
        let mut args = Vec::new();
        while !input.is_empty() {
            input.parse::<Token![,]>()?;
            if input.is_empty() {
                break;
            }
            args.push(input.parse()?);
        }
        Ok(Self { ru, en, args })
    }
}

/// Placeholders of a format string in order: (`{text}`, name, spec).
fn placeholders(s: &str) -> Result<Vec<(String, String, String)>, String> {
    let mut out = Vec::new();
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '{' if chars.peek().is_some_and(|&(_, n)| n == '{') => {
                chars.next();
            }
            '}' if chars.peek().is_some_and(|&(_, n)| n == '}') => {
                chars.next();
            }
            '{' => {
                let end = s[i..].find('}').ok_or_else(|| format!("unclosed {{ in {s:?}"))? + i;
                let inner = &s[i + 1..end];
                let (name, spec) = inner.split_once(':').unwrap_or((inner, ""));
                out.push((s[i..=end].to_string(), name.trim().to_string(), spec.to_string()));
                while chars.peek().is_some_and(|&(j, _)| j <= end) {
                    chars.next();
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

#[proc_macro]
pub fn tr(input: TokenStream) -> TokenStream {
    let Input { ru, en, args } = parse_macro_input!(input as Input);
    let list = match placeholders(&en.value()) {
        Ok(list) => list,
        Err(e) => return syn::Error::new(en.span(), e).to_compile_error().into(),
    };
    let mut next = 0;
    let mut pieces = Vec::new();
    for (text, name, spec) in list {
        let fmt = if spec.is_empty() { "{}".to_string() } else { format!("{{:{spec}}}") };
        let value = if name.is_empty() || name.parse::<usize>().is_ok() {
            let index = name.parse::<usize>().unwrap_or_else(|_| {
                next += 1;
                next - 1
            });
            match args.get(index) {
                Some(arg) => quote!(#arg),
                None => return syn::Error::new(en.span(), format!("no argument for {text}")).to_compile_error().into(),
            }
        } else {
            let ident = syn::Ident::new(&name, en.span());
            quote!(#ident)
        };
        pieces.push(quote!((#text, ::std::format!(#fmt, #value))));
    }
    quote!({
        match crate::lang::table() {
            ::std::option::Option::None => {
                if crate::lang::en() { ::std::format!(#en #(, #args)*) } else { ::std::format!(#ru #(, #args)*) }
            }
            ::std::option::Option::Some(table) => match table.get(#en) {
                ::std::option::Option::Some(template) => crate::lang::fill(template, &[#(#pieces),*]),
                ::std::option::Option::None => ::std::format!(#en #(, #args)*),
            },
        }
    })
    .into()
}
