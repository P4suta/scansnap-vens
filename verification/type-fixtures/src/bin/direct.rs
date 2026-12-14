fn main() {
    let value: std::sync::Arc<u8> = std::sync::Arc::new(3);
    assert_eq!(*value, 3);
}
