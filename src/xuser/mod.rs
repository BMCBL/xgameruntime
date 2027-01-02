// SPDX-License-Identifier: GPL-3.0-only
//! XUser interface implementation and the user device endpoints.

pub(crate) mod interface;
pub(crate) mod xuser_device;

pub(crate) use interface::{query_interface, session_for_user, valid_user};
pub use interface::user_xuid;
