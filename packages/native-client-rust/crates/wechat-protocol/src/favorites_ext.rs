//! Extended Favorites protocol codecs: star feature enablement (9565) and item starring (14387).
//!
//! Storage quota (`getfavinfo`, CGI 438) is already implemented in [`crate::favorites`].

use crate::errors::{Service, ServiceRejected};
use crate::{protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};

/// CGI number for `enablefavstar`.
pub const ENABLE_FAV_STAR_CGI: u16 = 9565;
/// Short-link path for `enablefavstar`.
pub const ENABLE_FAV_STAR_PATH: &str = "/cgi-bin/micromsg-bin/enablefavstar";

/// CGI number for `starfav`.
pub const STAR_FAV_CGI: u16 = 14387;
/// Short-link path for `starfav`.
pub const STAR_FAV_PATH: &str = "/cgi-bin/micromsg-bin/starfav";

fn check_fav_base(fields: &[p::Field]) -> Result<()> {
    ServiceRejected::check(Service::Favorites, p::base_code(fields)?)
}

/// Encode `EnableFavStarRequest` (`enablefavstar`, CGI 9565).
pub fn encode_enable_fav_star_request(state: &AccountState) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    p::message(&[p::bytes(1, &base)])
}

/// Decode `EnableFavStarResponse` (`enablefavstar`, CGI 9565).
pub fn decode_enable_fav_star_response(raw: &[u8]) -> Result<()> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Favorites reply too large");
    let fields = p::decode(raw)?;
    check_fav_base(&fields)
}

/// Encode `StarFavRequest` (`starfav`, CGI 14387).
pub fn encode_star_fav_request(state: &AccountState, fav_id: u32, star: bool) -> Result<Vec<u8>> {
    let base = wire::base_request(&state.device, state.uin, 0)?;
    let action = if star { 1u64 } else { 2u64 };
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, u64::from(fav_id)),
        p::uint(3, action),
    ])
}

/// Decode `StarFavResponse` (`starfav`, CGI 14387).
pub fn decode_star_fav_response(raw: &[u8]) -> Result<()> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "Favorites reply too large");
    let fields = p::decode(raw)?;
    check_fav_base(&fields)
}
