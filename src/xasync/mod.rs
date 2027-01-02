// SPDX-License-Identifier: GPL-3.0-only
//! XTaskQueue threading implementation and the XAsync provider helpers.

mod provider;
pub mod task_queue;

pub use provider::{
    begin, begin_generic, complete, finish_generic, get_result, get_result_size, schedule,
};
