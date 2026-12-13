#![no_std]

// Compile the predicates in isolation so imports from the driver fail here.
#[path = "../../../crates/vens-core/src/job"]
mod rules {
    mod specification;
}
