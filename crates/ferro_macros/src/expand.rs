//! Code generation for the derives: parsing of the helper attributes and the generated impls.

use proc_macro2::TokenStream;
use quote::quote;
use syn::ext::IdentExt as _;
use syn::{Data, DeriveInput, Error, LitStr, Member, Result};

/// Which trait a derive implements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// `ferro_ecs::Component`.
    Component,
    /// `ferro_ecs::Resource`.
    Resource,
    /// `ferro_ecs::Event`.
    Event,
}

impl Kind {
    /// Helper attribute and noun used in messages (`component`, ...).
    fn attribute(self) -> &'static str {
        match self {
            Self::Component => "component",
            Self::Resource => "resource",
            Self::Event => "event",
        }
    }

    /// Path of the implemented trait.
    fn trait_path(self) -> TokenStream {
        match self {
            Self::Component => quote!(::ferro_ecs::Component),
            Self::Resource => quote!(::ferro_ecs::Resource),
            Self::Event => quote!(::ferro_ecs::Event),
        }
    }
}

/// Expands one derive into the trait impl, or into the error to show at the right span.
pub(crate) fn derive(kind: Kind, input: &DeriveInput) -> Result<TokenStream> {
    if let Data::Union(data) = &input.data {
        return Err(Error::new_spanned(
            data.union_token,
            format!("`{}` cannot be derived for unions", kind.attribute()),
        ));
    }
    let name = type_name(kind, input)?;
    let fields = match kind {
        Kind::Event => event_fields(input)?,
        Kind::Component | Kind::Resource => {
            reject_field_attributes(kind, input)?;
            EventFields::default()
        }
    };
    let ident = &input.ident;
    let trait_path = kind.trait_path();
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();
    // Every derived component can be borrowed mutably; only `Name` (a manual impl in
    // `ferro_ecs`) is immutable.
    let mutability = (kind == Kind::Component).then(|| {
        quote! { type Mutability = ::ferro_ecs::Mutable; }
    });
    let entity_fn = fields
        .entity
        .map(|member| entity_accessor(&quote!(entity), &member));
    let by_fn = fields
        .by
        .map(|member| entity_accessor(&quote!(by), &member));
    Ok(quote! {
        impl #impl_generics #trait_path for #ident #type_generics #where_clause {
            const NAME: &'static str = #name;
            #mutability
            #entity_fn
            #by_fn
        }
    })
}

/// `fn <accessor>(&self) -> Option<Entity>` reading the marked field.
fn entity_accessor(accessor: &TokenStream, member: &Member) -> TokenStream {
    quote! {
        fn #accessor(&self) -> ::core::option::Option<::ferro_ecs::Entity> {
            ::ferro_ecs::EventEntity::event_entity(&self.#member)
        }
    }
}

/// The registered name: `#[<kind>(name = "...")]` or the type name.
fn type_name(kind: Kind, input: &DeriveInput) -> Result<String> {
    let attribute = kind.attribute();
    let mut name: Option<LitStr> = None;
    for attr in input.attrs.iter().filter(|a| a.path().is_ident(attribute)) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("name") {
                if name.is_some() {
                    return Err(meta.error(format!("`{attribute}(name)` is given twice")));
                }
                name = Some(meta.value()?.parse()?);
                Ok(())
            } else if kind == Kind::Event && meta.path.is_ident("entity") {
                Err(meta.error("`event(entity)` goes on the field holding the entity"))
            } else if kind == Kind::Event && meta.path.is_ident("by") {
                Err(meta.error(
                    "`event(by)` goes on the field holding the entity that caused the event",
                ))
            } else {
                Err(meta.error(format!(
                    "unknown `{attribute}` attribute; expected `name = \"...\"`"
                )))
            }
        })?;
    }
    match name {
        Some(literal) => {
            let value = literal.value();
            check_name(kind, &value).map_err(|message| Error::new(literal.span(), message))?;
            Ok(value)
        }
        None => {
            let value = input.ident.unraw().to_string();
            check_name(kind, &value).map_err(|message| Error::new(input.ident.span(), message))?;
            Ok(value)
        }
    }
}

/// Names must be usable in paths like `Health.current`: `[A-Za-z_][A-Za-z0-9_]*`.
fn check_name(kind: Kind, name: &str) -> std::result::Result<(), String> {
    let mut chars = name.chars();
    let valid = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if valid {
        Ok(())
    } else {
        Err(format!(
            "invalid {} name `{name}`: use letters, digits and `_`, not starting with a digit \
             (names appear in paths like `Health.current`)",
            kind.attribute()
        ))
    }
}

/// The fields of an event marked `#[event(entity)]` (the entity the event is about) and
/// `#[event(by)]` (the entity that caused it).
#[derive(Default)]
struct EventFields {
    entity: Option<Member>,
    by: Option<Member>,
}

/// The marked fields of an event (structs only, at most one of each, on different fields).
fn event_fields(input: &DeriveInput) -> Result<EventFields> {
    let mut found = EventFields::default();
    match &input.data {
        Data::Struct(data) => {
            for (field, member) in data.fields.iter().zip(data.fields.members()) {
                let mut marks: Vec<&'static str> = Vec::new();
                for attr in field.attrs.iter().filter(|a| a.path().is_ident("event")) {
                    attr.parse_nested_meta(|meta| {
                        let (mark, slot) = if meta.path.is_ident("entity") {
                            ("entity", &mut found.entity)
                        } else if meta.path.is_ident("by") {
                            ("by", &mut found.by)
                        } else {
                            return Err(meta.error(
                                "unknown `event` field attribute; expected `entity` or `by`",
                            ));
                        };
                        if slot.is_some() {
                            return Err(meta.error(format!(
                                "only one field can be marked `#[event({mark})]`"
                            )));
                        }
                        if !marks.is_empty() {
                            return Err(meta.error(
                                "a field cannot be both `#[event(entity)]` and `#[event(by)]`",
                            ));
                        }
                        marks.push(mark);
                        *slot = Some(member.clone());
                        Ok(())
                    })?;
                }
            }
        }
        Data::Enum(data) => {
            let marked = data
                .variants
                .iter()
                .flat_map(|variant| variant.fields.iter())
                .flat_map(|field| field.attrs.iter())
                .find(|attr| attr.path().is_ident("event"));
            if let Some(attr) = marked {
                return Err(Error::new_spanned(
                    attr,
                    "`#[event(entity)]` and `#[event(by)]` are supported on struct fields only",
                ));
            }
        }
        Data::Union(_) => {}
    }
    Ok(found)
}

/// Components and resources have no field attributes: a stray one is a mistake.
fn reject_field_attributes(kind: Kind, input: &DeriveInput) -> Result<()> {
    let attribute = kind.attribute();
    let fields: Vec<&syn::Field> = match &input.data {
        Data::Struct(data) => data.fields.iter().collect(),
        Data::Enum(data) => data.variants.iter().flat_map(|v| v.fields.iter()).collect(),
        Data::Union(_) => Vec::new(),
    };
    match fields
        .iter()
        .flat_map(|field| field.attrs.iter())
        .find(|attr| attr.path().is_ident(attribute))
    {
        Some(attr) => Err(Error::new_spanned(
            attr,
            format!("`#[{attribute}(...)]` goes on the type, not on a field"),
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use quote::quote;
    use syn::{DeriveInput, parse_quote};

    use super::{Kind, derive};

    fn expand(kind: Kind, input: DeriveInput) -> String {
        derive(kind, &input).expect("valid input").to_string()
    }

    fn error(kind: Kind, input: DeriveInput) -> String {
        derive(kind, &input).expect_err("invalid input").to_string()
    }

    #[test]
    fn component_name_defaults_to_the_type_name() {
        let out = expand(
            Kind::Component,
            parse_quote!(
                struct Health(i32);
            ),
        );
        let expected = quote! {
            impl ::ferro_ecs::Component for Health {
                const NAME: &'static str = "Health";
                type Mutability = ::ferro_ecs::Mutable;
            }
        };
        assert_eq!(out, expected.to_string());
    }

    #[test]
    fn name_attribute_overrides_and_generics_are_kept() {
        let out = expand(
            Kind::Resource,
            parse_quote! {
                #[resource(name = "Config_2")]
                struct Wrapper<T: Send + Sync + 'static> where T: Clone { value: T }
            },
        );
        let expected = quote! {
            impl<T: Send + Sync + 'static> ::ferro_ecs::Resource for Wrapper<T> where T: Clone {
                const NAME: &'static str = "Config_2";
            }
        };
        assert_eq!(out, expected.to_string());
        let raw = expand(
            Kind::Component,
            parse_quote!(
                struct r#Type;
            ),
        );
        assert!(raw.contains("\"Type\""), "{raw}");
    }

    #[test]
    fn event_entity_and_by_fields_are_reported() {
        let out = expand(
            Kind::Event,
            parse_quote! {
                struct Kill { #[event(entity)] victim: Entity, #[event(by)] killer: Entity, amount: i32 }
            },
        );
        let expected = quote! {
            impl ::ferro_ecs::Event for Kill {
                const NAME: &'static str = "Kill";
                fn entity(&self) -> ::core::option::Option<::ferro_ecs::Entity> {
                    ::ferro_ecs::EventEntity::event_entity(&self.victim)
                }
                fn by(&self) -> ::core::option::Option<::ferro_ecs::Entity> {
                    ::ferro_ecs::EventEntity::event_entity(&self.killer)
                }
            }
        };
        assert_eq!(out, expected.to_string());
        let tuple = expand(
            Kind::Event,
            parse_quote!(
                struct Spawned(u32, #[event(entity)] Option<Entity>);
            ),
        );
        assert!(tuple.contains("self . 1"), "{tuple}");
        assert!(!tuple.contains("fn by"), "{tuple}");
        let resource = expand(
            Kind::Resource,
            parse_quote!(
                struct Config;
            ),
        );
        assert!(!resource.contains("Mutability"), "{resource}");
    }

    #[test]
    fn invalid_names_and_attributes_are_rejected_with_a_reason() {
        let bad = error(
            Kind::Component,
            parse_quote!(
                #[component(name = "Bot Brain")]
                struct B;
            ),
        );
        assert!(bad.contains("invalid component name `Bot Brain`"), "{bad}");
        let digit = error(
            Kind::Event,
            parse_quote!(
                #[event(name = "1st")]
                struct E;
            ),
        );
        assert!(digit.contains("invalid event name"), "{digit}");
        let unknown = error(
            Kind::Component,
            parse_quote!(
                #[component(nmae = "X")]
                struct C;
            ),
        );
        assert!(
            unknown.contains("unknown `component` attribute"),
            "{unknown}"
        );
        let twice = error(
            Kind::Component,
            parse_quote!(
                #[component(name = "A", name = "B")]
                struct C;
            ),
        );
        assert!(twice.contains("given twice"), "{twice}");
        let union = error(Kind::Component, parse_quote!(union U { a: u32 }));
        assert!(union.contains("cannot be derived for unions"), "{union}");
        let on_field = error(
            Kind::Component,
            parse_quote!(
                struct C {
                    #[component(name = "x")]
                    a: u32,
                }
            ),
        );
        assert!(on_field.contains("goes on the type"), "{on_field}");
    }

    #[test]
    fn event_entity_marker_is_validated() {
        let two = error(
            Kind::Event,
            parse_quote!(
                struct E {
                    #[event(entity)]
                    a: Entity,
                    #[event(entity)]
                    b: Entity,
                }
            ),
        );
        assert!(two.contains("only one field"), "{two}");
        let two_by = error(
            Kind::Event,
            parse_quote!(
                struct E {
                    #[event(by)]
                    a: Entity,
                    #[event(by)]
                    b: Entity,
                }
            ),
        );
        assert!(
            two_by.contains("only one field can be marked `#[event(by)]`"),
            "{two_by}"
        );
        let both = error(
            Kind::Event,
            parse_quote!(
                struct E {
                    #[event(entity, by)]
                    a: Entity,
                }
            ),
        );
        assert!(both.contains("cannot be both"), "{both}");
        let on_type = error(
            Kind::Event,
            parse_quote!(
                #[event(entity)]
                struct E;
            ),
        );
        assert!(on_type.contains("goes on the field"), "{on_type}");
        let by_on_type = error(
            Kind::Event,
            parse_quote!(
                #[event(by)]
                struct E;
            ),
        );
        assert!(by_on_type.contains("caused the event"), "{by_on_type}");
        let in_enum = error(
            Kind::Event,
            parse_quote!(
                enum E {
                    A {
                        #[event(entity)]
                        who: Entity,
                    },
                }
            ),
        );
        assert!(in_enum.contains("struct fields only"), "{in_enum}");
        let unknown = error(
            Kind::Event,
            parse_quote!(
                struct E {
                    #[event(entitty)]
                    a: Entity,
                }
            ),
        );
        assert!(unknown.contains("expected `entity` or `by`"), "{unknown}");
    }
}
