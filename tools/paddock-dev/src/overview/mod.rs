//! `./dev overview`: one page for a phone that says what ran, which errors are still open, what waits and how long the CI of the landings
//! took. The reader fills [`facts::Facts`], the page is made from them alone.

pub mod facts;
pub mod open;
pub mod page;
pub mod read;
