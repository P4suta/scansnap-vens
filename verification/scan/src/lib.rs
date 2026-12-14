#![no_std]

// Compile the predicates and their proofs in isolation so imports from the driver fail here.
#[cfg(any(test, kani))]
#[path = "../../../crates/vens-core/src/job"]
mod rules {
    #[cfg(kani)]
    #[path = "specification/frames.rs"]
    mod frames;
    #[cfg(kani)]
    #[path = "specification/proofs.rs"]
    mod proofs;
    mod specification;
}
