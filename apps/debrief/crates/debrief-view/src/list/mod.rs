//! A list of any length of which only the part around the view is known: which rows are there and what is asked for, whether the view goes along
//! with new rows, and which rows are chosen. The kit's table scrolls and draws it.

pub mod block;
pub mod chosen;
pub mod follow;
