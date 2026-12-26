//! A manufacturing graph, its candidate physical implementations and the
//! connecting nets share a coordinate system. Entity construction and
//! routing check the selected assignment before it can enter the archive.
pub(crate) mod domain;
pub(crate) mod finite;
pub(crate) mod floor;
mod packing;
pub(crate) mod pressure;
