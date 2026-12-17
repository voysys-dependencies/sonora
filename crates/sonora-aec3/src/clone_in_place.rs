//! Vendored copy: `Clone` for the state of the block processor, with a `clone_from` that
//! copies into the allocations the target already has.
//!
//! `EchoCanceller3` gives its block processor a fresh state when the render content changes
//! between mono and stereo. That happens inside a capture call, where nothing may allocate,
//! so it copies a block processor kept as made (`clone_from`) instead of making a new one.
//! A derived `clone_from` makes a new value and drops the old one; the one here clones field
//! by field, and `Vec`, `Option` and `Box` clone element by element into what is there, so
//! that nothing is allocated or freed when the two have the same shape.

/// Implements `Clone` for a struct, with `clone_from` field by field. Every field must be
/// listed: the destructuring in `clone_from` does not compile otherwise.
macro_rules! impl_clone_in_place {
    ($ty:ident { $($field:ident),+ $(,)? }) => {
        impl Clone for $ty {
            fn clone(&self) -> Self {
                Self {
                    $($field: self.$field.clone()),+
                }
            }

            fn clone_from(&mut self, source: &Self) {
                let Self { $($field),+ } = self;
                $($field.clone_from(&source.$field);)+
            }
        }
    };
}

pub(crate) use impl_clone_in_place;
