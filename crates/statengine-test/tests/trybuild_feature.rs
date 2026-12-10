#![cfg(feature = "trybuild")]

#[test]
fn trybuild_is_reexported() {
    let _cases = statengine_test::trybuild::TestCases::new();
}
