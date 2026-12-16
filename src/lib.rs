//! Standard protocol clients for the miryad ecosystem.
//!
//! Each client has its own feature, off by default: `systemone`.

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

/// Client of the System One decision API (`POST /v1/systemone`).
#[cfg(feature = "systemone")]
#[cfg_attr(docsrs, doc(cfg(feature = "systemone")))]
pub mod systemone;
