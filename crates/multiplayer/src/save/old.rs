//! What older versions of the save format held, and how to turn it into today's.
//!
//! Each old version keeps the types that differ from the next version's, and a conversion to that
//! one. When a new version changes a type of today's, move a copy of the type here first. The
//! folder next to this file has a small world of each old version, and a test opens them all.

/// Version 1 had no list of materials, and only one generator.
pub mod version_1 {
    use serde::Deserialize;

    use crate::save::format;

    #[derive(Deserialize)]
    pub struct Header {
        name: String,
        seed: u64,
        relief: f32,
        /// Its fingerprint.
        generator: u64,
        number: u64,
        saved_at: i64,
    }

    /// The fingerprint of the last hills of version 1, and that of the same hills now that it's
    /// calculated in another way.
    const HILLS: (u64, u64) = (0xEC20_E079_0B93_EBFB, 0x7D80_400D_FDFE_6AC4);

    impl From<Header> for format::Header {
        fn from(old: Header) -> Self {
            Self {
                name: old.name,
                seed: old.seed,
                relief: old.relief,
                generator: "base:hills".into(),
                // Earlier hills keep their old one, so they're still refused.
                fingerprint: if old.generator == HILLS.0 {
                    HILLS.1
                } else {
                    old.generator
                },
                number: old.number,
                saved_at: old.saved_at,
            }
        }
    }

    /// The materials of every world, numbered from 1.
    pub fn materials() -> Vec<String> {
        [
            "base:stone",
            "base:dirt",
            "base:grass",
            "base:snow",
            "base:wood",
            "base:brick",
            "base:white",
            "base:dark_grey",
        ]
        .map(String::from)
        .into()
    }
}
