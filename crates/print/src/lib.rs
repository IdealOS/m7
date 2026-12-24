//! Printing to AirPrint and IPP Everywhere printers, which need no drivers: find
//! them on the network ([`find`]), ask the
//! printer what it takes ([`client`], [`printer`]), work out how each page goes on
//! its paper ([`plan`]), and send the pages as PWG raster ([`raster`]), the one
//! format every such printer takes. Pages are drawn by `pdf-worker`
//! (`pdfd::worker`), never here: PDFs are untrusted.
//!
//! A job is sent as it's drawn ([`pipe`]), so only one page is held at a time.

pub mod client;
pub mod find;
pub mod pipe;
pub mod plan;
pub mod printer;
pub mod raster;
