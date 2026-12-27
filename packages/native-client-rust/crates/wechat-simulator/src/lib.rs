//! Local decoded upstream simulator for the real hub. No WeChat transport is used.
pub mod adapter;
mod article_fixture;
mod contract;
pub mod counts;
pub mod engine;
#[cfg(test)]
mod inbound_quote_tests;
pub mod large_account;
#[cfg(test)]
mod local_search_tests;
#[cfg(test)]
mod media_reply_tests;
mod message_reading_fixture;
mod message_reminders_fixture;
mod miniprogram_fixture;
#[cfg(test)]
mod official_accounts_search_tests;
pub mod profile_counts;
pub mod service;
#[cfg(test)]
pub(crate) mod test_hub;
#[cfg(test)]
mod unsafe_projections_tests;
#[cfg(test)]
mod unsafe_pushes_tests;
#[cfg(test)]
mod unsafe_rpc_tests;
pub mod workspace;
pub use contract::{Control, SendFault};
