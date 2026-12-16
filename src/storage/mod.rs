#[cfg(feature = "native")]
pub mod index;
pub mod object;
pub mod reference;

#[cfg(feature = "native")]
mod store;
#[cfg(feature = "native")]
pub use store::Store;
