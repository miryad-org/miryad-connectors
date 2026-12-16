//! Standard protocol clients for the miryad ecosystem.
//!
//! No client is shipped yet: each one arrives with its own feature, off by default.

#![cfg_attr(docsrs, feature(doc_cfg))]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects,
        clippy::unwrap_in_result,
        clippy::panic_in_result_fn
    )
)]
