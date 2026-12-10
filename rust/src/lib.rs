#![forbid(unsafe_code)]

//! Lightweight in-memory process monitor for CLI and terminal UI use.
//!
//! This crate runs side by side with the Python implementation and shares
//! the same configuration file.

pub mod cache;
pub mod cli;
pub mod config;
pub mod gpu;
pub mod graphs;
pub mod platform;
pub mod sampler;
pub mod sensors;
pub mod ui;
