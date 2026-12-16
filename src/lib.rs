pub mod error;
pub use error::{ParseError, ParserContext, TinygitError};

pub mod object;
pub mod storage;

pub mod fs;
pub mod identity;
pub mod time;

pub mod parsing;

#[cfg(feature = "native")]
mod repo;
#[cfg(feature = "native")]
pub use repo::Repo;

#[cfg(feature = "native")]
pub mod ignore;
#[cfg(feature = "native")]
pub use ignore::Ignore;

pub mod ende;
