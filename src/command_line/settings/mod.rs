//! Settings registry
//! Configuration-driven registry for :set command options

pub(crate) mod descriptor;
pub(crate) mod registry;
#[cfg(all(test, feature = "plugins"))]
pub(crate) mod reference;
pub(crate) mod resolver;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
