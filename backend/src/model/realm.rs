use juniper::GraphQLEnum;
use postgres_types::{FromSql, ToSql};


/// Represents the `realm_order` type defined in `03-realms.sql`: how the
/// children of a realm are ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, FromSql, ToSql, GraphQLEnum)]
#[postgres(name = "realm_order")]
pub(crate) enum RealmOrder {
    #[postgres(name = "by_index")]
    ByIndex,
    #[postgres(name = "alphabetic:asc")]
    AlphabeticAsc,
    #[postgres(name = "alphabetic:desc")]
    AlphabeticDesc,
}
