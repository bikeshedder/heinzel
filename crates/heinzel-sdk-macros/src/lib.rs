//! The derives of heinzel-sdk, `#[derive(Device)]` and `#[derive(Entities)]`.
//! See `heinzel_sdk::Device` and `heinzel_sdk::Entities` for the
//! documentation; this crate is an implementation detail.
//!
//! Every key of the attributes ends up in the expansion with its span, as a
//! method call, so that editors complete, highlight and document the keys.
//! The keys the derives handle themselves (`command`, `id`) become calls to
//! no-ops in `heinzel_sdk::__derive`.
//!
//! Errors are reported next to the expansion rather than instead of it:
//! the implementation is always generated (with placeholders where needed),
//! so the compiler reports only the real error, at its cause, and editors
//! keep completing while an attribute is being typed. Only structs the
//! derives cannot implement at all (generic, enum, tuple) fail outright.

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{quote, quote_spanned};
use syn::{
    Attribute, Data, DeriveInput, Expr, Fields, GenericArgument, Ident, LitStr, PathArguments,
    Token, Type, meta::ParseNestedMeta, parse_macro_input, spanned::Spanned,
};

/// Derives `heinzel_sdk::Device`. Documented there.
#[proc_macro_derive(Device, attributes(device, entity))]
pub fn derive_device(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand(&input, Derive::Device)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Derives `heinzel_sdk::Entities`. Documented there.
#[proc_macro_derive(Entities, attributes(entities, entity))]
pub fn derive_entities(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand(&input, Derive::Entities)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

#[derive(Clone, Copy, PartialEq)]
enum Derive {
    Device,
    Entities,
}

impl Derive {
    fn name(self) -> &'static str {
        match self {
            Derive::Device => "Device",
            Derive::Entities => "Entities",
        }
    }

    /// The attribute on the struct.
    fn attribute(self) -> &'static str {
        match self {
            Derive::Device => "device",
            Derive::Entities => "entities",
        }
    }
}

/// What kind of entity a field is, from its type.
enum Kind {
    Sensor(Type),
    Control(Type),
    Button,
    /// Not an entity type (reported); the field gets a placeholder.
    Invalid,
}

/// A field of the struct.
struct Entity {
    field: Ident,
    kind: Kind,
    id: LitStr,
    command: Option<Expr>,
    /// The keys as spanned method calls.
    calls: Vec<TokenStream2>,
}

/// The errors found so far, reported next to the expansion.
#[derive(Default)]
struct Errors(Option<syn::Error>);

impl Errors {
    fn push(&mut self, error: syn::Error) {
        match &mut self.0 {
            Some(errors) => errors.combine(error),
            None => self.0 = Some(error),
        }
    }
}

fn expand(input: &DeriveInput, derive: Derive) -> syn::Result<TokenStream2> {
    let name = &input.ident;
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new(
            input.generics.span(),
            format!("`{}` cannot be derived for generic structs", derive.name()),
        ));
    }
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new(
            Span::call_site(),
            format!("`{}` can only be derived for structs", derive.name()),
        ));
    };
    let named = match &data.fields {
        Fields::Named(fields) => Some(&fields.named),
        Fields::Unit => None,
        Fields::Unnamed(_) => {
            return Err(syn::Error::new(
                data.fields.span(),
                format!("`{}` needs named fields or a unit struct", derive.name()),
            ));
        }
    };

    let mut errors = Errors::default();
    let (command, struct_calls) = struct_attribute(input, derive, &mut errors);
    let entities: Vec<Entity> = named
        .into_iter()
        .flatten()
        .map(|field| entity(field, &mut errors))
        .collect();

    let has_commands = entities
        .iter()
        .any(|entity| matches!(entity.kind, Kind::Control(_) | Kind::Button));
    let command_type = match command {
        Some(command) => quote!(#command),
        None => {
            if has_commands {
                errors.push(syn::Error::new(
                    name.span(),
                    format!(
                        "controls and buttons need `#[{}(command = Type)]`",
                        derive.attribute()
                    ),
                ));
            }
            quote!(::core::convert::Infallible)
        }
    };

    // Stands in for what an error left out; never runs, as the code doesn't
    // compile.
    let placeholder = quote!(::core::unreachable!());
    let inits = entities.iter().map(|entity| {
        let Entity { field, id, .. } = entity;
        let command = entity
            .command
            .as_ref()
            .map_or_else(|| placeholder.clone(), |command| quote!(#command));
        let handle = match (&entity.kind, derive) {
            (Kind::Invalid, _) => return quote!(#field: #placeholder),
            (Kind::Sensor(value), _) => quote!(builder.sensor::<#value>(#id)),
            (Kind::Control(value), Derive::Device) => {
                let command = match &entity.command {
                    Some(command) => quote!(#command),
                    None => quote!(|_| #placeholder),
                };
                quote!(builder.control::<#value>(#id, #command))
            }
            (Kind::Control(value), Derive::Entities) => quote! {{
                let map = ::std::sync::Arc::clone(&map);
                let command = ::heinzel_sdk::__derive::control::<#value, Self::Command, _>(#command);
                builder.control::<#value>(#id, move |value| map(command(value)))
            }},
            (Kind::Button, Derive::Device) => quote!(builder.button(#id, || #command)),
            (Kind::Button, Derive::Entities) => quote! {{
                let map = ::std::sync::Arc::clone(&map);
                builder.button(#id, move || map(#command))
            }},
        };
        let calls = &entity.calls;
        quote!(#field: #handle #(#calls)* .into())
    });
    let value = match named {
        Some(_) => quote!(Self { #(#inits,)* }),
        None => quote!(Self),
    };
    // Presses arrive as commands, so button handles are often never read;
    // don't warn about them.
    let buttons = entities
        .iter()
        .filter(|entity| matches!(entity.kind, Kind::Button))
        .map(|entity| &entity.field);
    let body = quote! {
        #[allow(unused_imports)]
        use ::heinzel_sdk::__derive::EntityKeys as _;
        let _ = &builder;
        let value = #value;
        #(let _ = &value.#buttons;)*
        value
    };

    let implementation = match derive {
        Derive::Device => quote! {
            #[automatically_derived]
            impl ::heinzel_sdk::Device for #name {
                type Command = #command_type;

                fn builder(
                    id: impl ::core::convert::Into<::std::string::String>,
                ) -> ::heinzel_sdk::DeviceBuilder<Self> {
                    #[allow(unused_imports)]
                    use ::heinzel_sdk::__derive::DeviceKeys as _;
                    ::heinzel_sdk::DeviceBuilder::new(id, |builder| { #body })
                        .info(::heinzel_sdk::Info::new() #(#struct_calls)*)
                }
            }
        },
        Derive::Entities => quote! {
            #[automatically_derived]
            impl ::heinzel_sdk::Entities for #name {
                type Command = #command_type;

                fn add<D: ::heinzel_sdk::Device>(
                    builder: &mut ::heinzel_sdk::DeviceBuilder<D>,
                    map: ::heinzel_sdk::CommandMap<Self::Command, D::Command>,
                ) -> Self {
                    let _ = ::heinzel_sdk::__derive::EntitiesKeys #(#struct_calls)*;
                    let _ = &map;
                    #body
                }
            }
        },
    };
    let errors = errors.0.map(syn::Error::into_compile_error);
    Ok(quote!(#implementation #errors))
}

/// `#[device(...)]` or `#[entities(...)]`: the command type and the keys as
/// calls (to `Info` or `EntitiesKeys`).
fn struct_attribute(
    input: &DeriveInput,
    derive: Derive,
    errors: &mut Errors,
) -> (Option<Type>, Vec<TokenStream2>) {
    let mut command = None;
    let mut calls = Vec::new();
    if let Some(attr) = only_one(&input.attrs, derive.attribute(), "struct", errors) {
        let result = attr.parse_nested_meta(|meta| {
            let key = key(&meta)?;
            let call = if !meta.input.peek(Token![=]) {
                quote_spanned!(key.span()=> .#key())
            } else if key == "command" {
                command = Some(meta.value()?.parse::<Type>()?);
                quote_spanned!(key.span()=> .#key())
            } else {
                let value: Expr = meta.value()?.parse()?;
                quote_spanned!(key.span()=> .#key(#value))
            };
            calls.push(call);
            Ok(())
        });
        if let Err(error) = result {
            errors.push(error);
        }
    }
    (command, calls)
}

fn entity(field: &syn::Field, errors: &mut Errors) -> Entity {
    let ident = field.ident.clone().expect("named field");
    let kind = kind(&field.ty).unwrap_or_else(|error| {
        errors.push(error);
        Kind::Invalid
    });
    let unraw = ident.to_string().trim_start_matches("r#").to_owned();
    let mut id = LitStr::new(&unraw.replace('_', "-"), ident.span());
    let mut command = None;
    let mut command_key = None;
    let mut calls = Vec::new();
    if let Some(attr) = only_one(&field.attrs, "entity", "field", errors) {
        let result = attr.parse_nested_meta(|meta| {
            let key = key(&meta)?;
            // A bare key while typing becomes `.key()`, which keeps the
            // expansion intact; the compiler reports the missing argument.
            let value = meta.input.peek(Token![=]);
            if key == "id" {
                if value {
                    id = meta.value()?.parse()?;
                }
                calls.push(quote_spanned!(key.span()=> .#key()));
            } else if key == "command" {
                command_key = Some(key.span());
                if value {
                    command = Some(meta.value()?.parse::<Expr>()?);
                }
                if matches!(kind, Kind::Sensor(_)) {
                    command = None;
                    errors.push(syn::Error::new(key.span(), "sensors have no commands"));
                }
                calls.push(quote_spanned!(key.span()=> .#key()));
            } else if value {
                let value: Expr = meta.value()?.parse()?;
                calls.push(quote_spanned!(key.span()=> .#key(#value)));
            } else {
                calls.push(quote_spanned!(key.span()=> .#key()));
            }
            Ok(())
        });
        if let Err(error) = result {
            errors.push(error);
        }
    }
    let needs_command = match kind {
        Kind::Control(_) => Some("controls"),
        Kind::Button => Some("buttons"),
        Kind::Sensor(_) | Kind::Invalid => None,
    };
    if let (Some(what), None) = (needs_command, &command) {
        errors.push(syn::Error::new(
            command_key.unwrap_or(ident.span()),
            format!("{what} need `#[entity(command = …)]`"),
        ));
    }
    Entity {
        field: ident,
        kind,
        id,
        command,
        calls,
    }
}

/// The attribute `name`; a second one is reported and ignored.
fn only_one<'a>(
    attrs: &'a [Attribute],
    name: &str,
    on: &str,
    errors: &mut Errors,
) -> Option<&'a Attribute> {
    let mut attrs = attrs.iter().filter(|attr| attr.path().is_ident(name));
    let first = attrs.next();
    for extra in attrs {
        errors.push(syn::Error::new(
            extra.span(),
            format!("only one `#[{name}(...)]` per {on}"),
        ));
    }
    first
}

fn key(meta: &ParseNestedMeta<'_>) -> syn::Result<Ident> {
    meta.path
        .get_ident()
        .cloned()
        .ok_or_else(|| meta.error("expected `key = value`"))
}

/// The kind of entity from the field type: `Sensor<T>`, `Control<T>` or
/// `Button`, possibly with a path.
fn kind(ty: &Type) -> syn::Result<Kind> {
    let error = || syn::Error::new(ty.span(), "expected `Sensor<T>`, `Control<T>` or `Button`");
    let Type::Path(path) = ty else {
        return Err(error());
    };
    let segment = path.path.segments.last().ok_or_else(error)?;
    let value = || match &segment.arguments {
        PathArguments::AngleBracketed(args) if args.args.len() == 1 => match &args.args[0] {
            GenericArgument::Type(value) => Ok(value.clone()),
            _ => Err(error()),
        },
        _ => Err(error()),
    };
    match segment.ident.to_string().as_str() {
        "Sensor" => Ok(Kind::Sensor(value()?)),
        "Control" => Ok(Kind::Control(value()?)),
        "Button" if segment.arguments.is_none() => Ok(Kind::Button),
        _ => Err(error()),
    }
}
