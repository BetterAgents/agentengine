#![doc = include_str!("../README.md")]

use proc_macro::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Error, Fields, parse_macro_input};

/// Save the named fields of a mod. Omit temporary fields with `#[keep(skip)]`.
#[proc_macro_derive(Keep, attributes(keep))]
pub fn keep(input: TokenStream) -> TokenStream {
    match expand(parse_macro_input!(input as DeriveInput)) {
        Ok(tokens) => tokens,
        Err(error) => error.into_compile_error().into(),
    }
}

fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    let expected = || Error::new_spanned(name, "derive Keep on a struct with named fields or a unit struct");
    let Data::Struct(data) = &input.data else { return Err(expected()) };
    if matches!(data.fields, Fields::Unnamed(_)) {
        return Err(expected());
    }
    let mut fields = Vec::new();
    for field in &data.fields {
        let mut skip = false;
        for attr in field.attrs.iter().filter(|attr| attr.path().is_ident("keep")) {
            attr.parse_nested_meta(|meta| {
                if !meta.path.is_ident("skip") || skip {
                    return Err(meta.error("use #[keep(skip)] on a temporary field"));
                }
                skip = true;
                Ok(())
            })?;
        }
        if !skip {
            fields.push(field.ident.as_ref().ok_or_else(expected)?);
        }
    }
    let (parameters, arguments, constraints) = input.generics.split_for_impl();
    let methods = if fields.is_empty() {
        quote! {
            fn keep(&self) -> ::std::result::Result<::agentengine_mod::Value, ::std::string::String> {
                Ok(::agentengine_mod::Value::Null)
            }
        }
    } else {
        quote! {
            fn keep(&self) -> ::std::result::Result<::agentengine_mod::Value, ::std::string::String> {
                let mut saved = ::agentengine_mod::Map::new();
                #(
                    saved.insert(stringify!(#fields).into(),
                        ::agentengine_mod::keep_field(&self.#fields)
                            .map_err(|error| format!("cannot keep {}: {error}", stringify!(#fields)))?);
                )*
                Ok(::agentengine_mod::Value::Object(saved))
            }

            fn restore(&mut self, kept: ::agentengine_mod::Value) -> ::std::result::Result<(), ::std::string::String> {
                let ::agentengine_mod::Value::Object(mut saved) = kept else {
                    return Err(format!("expected saved fields for {}", stringify!(#name)));
                };
                #(
                    if let Some(value) = saved.swap_remove(stringify!(#fields)) {
                        self.#fields = ::agentengine_mod::serde_json::from_value(value)
                            .map_err(|error| format!("cannot restore {}: {error}", stringify!(#fields)))?;
                    }
                )*
                Ok(())
            }
        }
    };
    Ok(quote! {
        impl #parameters ::agentengine_mod::Keep for #name #arguments #constraints {
            #methods
        }
    }
    .into())
}
