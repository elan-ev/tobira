//! Definition of the GraphQL API.

use self::{
    mutation::Mutation,
    query::Query,
    subscription::Subscription,
};


mod common;
mod context;
mod err;
mod execute;
mod id;
mod jwt;
mod model;
mod mutation;
mod query;
mod subscription;
mod util;

#[cfg(test)]
mod tests;

pub(crate) use self::{
    id::Id,
    context::Context,
    common::{Node, NodeValue},
    execute::{execute, ExecuteError},
    util::object_scalar,
};


/// Creates and returns the API root node.
pub(crate) fn root_node() -> RootNode {
    RootNode::new(Query, Mutation, Subscription::new())
}

/// Type of our API root node.
pub(crate) type RootNode = juniper::RootNode<Query, Mutation, Subscription>;
