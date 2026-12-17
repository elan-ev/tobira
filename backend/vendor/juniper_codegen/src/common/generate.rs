//! Common code generated parts, used by this crate.

use proc_macro2::TokenStream;
use quote::quote;

/// Generate the code resolving some [GraphQL type][1] in a synchronous manner.
///
/// Value of a [GraphQL type][1] should be stored in a `res` binding in the generated code, before
/// including this piece of code.
///
/// The actual glue lives in [`juniper::macros::helper::resolve_value`], so it's monomorphized once
/// per resolved type instead of being duplicated for every field.
///
/// [1]: https://spec.graphql.org/October2021#sec-Types
pub(crate) fn sync_resolving_code() -> TokenStream {
    quote! {
        ::juniper::macros::helper::resolve_value(res, info, executor)
    }
}

/// Generate the code resolving some [GraphQL type][1] in an asynchronous manner.
///
/// Value of a [GraphQL type][1] should be resolvable with `fut` binding representing a [`Future`]
/// in the generated code, before including this piece of code.
///
/// Optional `ty` argument may be used to annotate a concrete type of the resolving
/// [GraphQL type][1] (the [`Future::Output`]).
///
/// [1]: https://spec.graphql.org/October2021#sec-Types
pub(crate) fn async_resolving_code(ty: Option<&syn::Type>) -> TokenStream {
    let ty = ty.map(|t| quote! { : #t });

    quote! {
        ::std::boxed::Box::pin(async move {
            let res #ty = fut.await;
            ::juniper::macros::helper::resolve_value_async(res, info, executor).await
        })
    }
}

/// Generate the code resolving some already available (not a [`Future`]) value of a
/// [GraphQL type][1] in an asynchronous manner.
///
/// Value of a [GraphQL type][1] should be stored in a `res` binding in the generated code, before
/// including this piece of code.
///
/// Optional `ty` argument may be used to annotate a concrete type of the value.
///
/// [`Future`]: std::future::Future
/// [1]: https://spec.graphql.org/October2021#sec-Types
pub(crate) fn async_resolving_value_code(ty: Option<&syn::Type>) -> TokenStream {
    let ty = ty.map(|t| quote! { : #t });

    quote! {{
        let res #ty = res;
        ::std::boxed::Box::pin(::juniper::macros::helper::resolve_value_async(res, info, executor))
    }}
}
