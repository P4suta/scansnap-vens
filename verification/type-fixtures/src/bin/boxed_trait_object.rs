fn value() -> std::boxed::Box<dyn std::fmt::Display> {
    std::boxed::Box::new(3_u8)
}

fn main() {
    let _value = value();
}
