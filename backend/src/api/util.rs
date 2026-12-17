
macro_rules! impl_object_with_dummy_field {
    ($ty:ident) => {
        #[juniper::graphql_object(Context = crate::api::Context)]
        impl $ty {
            /// Unused dummy field for this marker type. GraphQL requires all objects to
            /// have at least one field. Always returns `null`.
            fn dummy() -> Option<bool> {
                None
            }
        }
    };
}

pub(crate) use impl_object_with_dummy_field;

/// Implements all traits required for a GraphQL scalar for `$ty`, which
/// is output as JSON object. The type needs inherent
/// `to_output<S: ScalarValue>(&self) -> juniper::Value<S>` and
/// `from_input(&str) -> Result<Self, String>` methods. Input is parsed from a
/// string token.
///
/// Since juniper 0.17, `#[derive(GraphQLScalar)]` only supports scalars whose
/// output is a single `ScalarValue`. `TranslatedString` and `ExtraMetadata`
/// are output as JSON objects, so we implement the traits manually here
/// (mirroring what the derive generated in 0.16).
///
/// Unfortunately, this requires implementing the `#[doc(hidden)]`
/// `juniper::macros::reflect` traits, as the code generated for GraphQL
/// objects requires them for all field types. These are not covered by
/// semver, so any juniper update might break this. We accepted that for
/// now: if it breaks, it's a compile error, not a silent bug, and the traits
/// were unchanged from 0.16 to 0.18. The alternative would be to model these
/// types as lists of entries in GraphQL (no map type in GraphQL), which
/// requires larger changes in backend and frontend.
/// See <https://github.com/graphql-rust/juniper/issues/1433>.
macro_rules! object_scalar {
    ($ty:ty, $name:literal $(, description = $desc:literal)? $(,)?) => {
        impl<S: ::juniper::ScalarValue> ::juniper::marker::IsInputType<S> for $ty {}
        impl<S: ::juniper::ScalarValue> ::juniper::marker::IsOutputType<S> for $ty {}

        impl<S: ::juniper::ScalarValue> ::juniper::GraphQLType<S> for $ty {
            fn name(_: &Self::TypeInfo) -> Option<::juniper::ArcStr> {
                Some(::juniper::arcstr::literal!($name))
            }

            fn meta(
                info: &Self::TypeInfo,
                registry: &mut ::juniper::Registry<S>,
            ) -> ::juniper::meta::MetaType<S> {
                registry.build_scalar_type::<Self>(info)
                    $(.description(::juniper::arcstr::literal!($desc)))?
                    .into_meta()
            }
        }

        impl<S: ::juniper::ScalarValue> ::juniper::GraphQLValue<S> for $ty {
            type Context = ();
            type TypeInfo = ();

            fn type_name(&self, info: &Self::TypeInfo) -> Option<::juniper::ArcStr> {
                <Self as ::juniper::GraphQLType<S>>::name(info)
            }

            fn resolve(
                &self,
                _info: &(),
                _selection: Option<&[::juniper::Selection<'_, S>]>,
                _executor: &::juniper::Executor<'_, '_, Self::Context, S>,
            ) -> ::juniper::ExecutionResult<S> {
                Ok(self.to_output::<S>())
            }
        }

        impl<S: ::juniper::ScalarValue + Send + Sync> ::juniper::GraphQLValueAsync<S> for $ty {
            fn resolve_async<'b>(
                &'b self,
                info: &'b Self::TypeInfo,
                selection_set: Option<&'b [::juniper::Selection<'_, S>]>,
                executor: &'b ::juniper::Executor<'_, '_, Self::Context, S>,
            ) -> ::juniper::BoxFuture<'b, ::juniper::ExecutionResult<S>> {
                let v = ::juniper::GraphQLValue::resolve(self, info, selection_set, executor);
                Box::pin(::std::future::ready(v))
            }
        }

        impl<S: ::juniper::ScalarValue> ::juniper::ToInputValue<S> for $ty {
            fn to_input_value(&self) -> ::juniper::InputValue<S> {
                let v = self.to_output::<S>();
                ::juniper::ToInputValue::to_input_value(&v)
            }
        }

        impl<S: ::juniper::ScalarValue> ::juniper::FromInputValue<S> for $ty {
            type Error = ::juniper::FieldError<S>;

            fn from_input_value(input: &::juniper::InputValue<S>) -> Result<Self, Self::Error> {
                let s = input.as_scalar()
                    .and_then(|s| s.try_as_str())
                    .ok_or_else(|| ::juniper::FieldError::<S>::from(
                        format!("expected string, found: {input}"),
                    ))?;
                Self::from_input(s).map_err(::juniper::FieldError::<S>::from)
            }
        }

        impl<S: ::juniper::ScalarValue> ::juniper::ParseScalarValue<S> for $ty {
            fn from_str(
                token: ::juniper::parser::ScalarToken<'_>,
            ) -> ::juniper::ParseScalarResult<S> {
                <String as ::juniper::ParseScalarValue<S>>::from_str(token)
            }
        }

        impl<S: ::juniper::ScalarValue> ::juniper::macros::reflect::BaseType<S> for $ty {
            const NAME: ::juniper::macros::reflect::Type = $name;
        }

        impl<S: ::juniper::ScalarValue> ::juniper::macros::reflect::BaseSubTypes<S> for $ty {
            const NAMES: ::juniper::macros::reflect::Types =
                &[<Self as ::juniper::macros::reflect::BaseType<S>>::NAME];
        }

        impl<S: ::juniper::ScalarValue> ::juniper::macros::reflect::WrappedType<S> for $ty {
            const VALUE: ::juniper::macros::reflect::WrappedValue = 1;
        }
    };
}

pub(crate) use object_scalar;

use postgres_types::ToSql;

use crate::{api::{Id, id::IdKind}, model::{Key, OpencastId}};


#[derive(Debug, Clone, Copy)]
pub(crate) enum LazyLoad<T> {
    Loaded(T),
    NotLoaded,
}

impl<T> LazyLoad<T> {
    pub fn unwrap(self) -> T {
        match self {
            LazyLoad::Loaded(t) => t,
            LazyLoad::NotLoaded => panic!("unwrapped a unloaded LazyLoad"),
        }
    }

    // Currently unused, but might come in handy again at some point.
    #[allow(dead_code)]
    pub fn as_ref(&self) -> LazyLoad<&T> {
        match self {
            LazyLoad::Loaded(t) => LazyLoad::Loaded(t),
            LazyLoad::NotLoaded => LazyLoad::NotLoaded,
        }
    }
}

/// An ID referring to an OC item. Can be `Key`, `Id` or `OpencastId`.
pub trait OcItemId {
    fn column(&self) -> &'static str;
    fn arg(&self, kind: IdKind) -> Option<impl ToSql + Sync>;
}

impl OcItemId for Key {
    fn column(&self) -> &'static str {
        "id"
    }
    fn arg(&self, _kind: IdKind) -> Option<impl ToSql + Sync> {
        Some(*self)
    }
}
impl OcItemId for Id {
    fn column(&self) -> &'static str {
        "id"
    }
    fn arg(&self, kind: IdKind) -> Option<impl ToSql + Sync> {
        self.key_for(kind)
    }
}
impl OcItemId for OpencastId {
    fn column(&self) -> &'static str {
        "opencast_id"
    }
    fn arg(&self, _kind: IdKind) -> Option<impl ToSql + Sync> {
        Some(&**self)
    }
}
