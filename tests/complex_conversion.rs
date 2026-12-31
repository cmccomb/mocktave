use mocktave::OctaveType;

#[test]
fn reports_the_expected_complex_conversion() {
    let error = OctaveType::Scalar(7.0).try_into_tuple_f64().unwrap_err();
    let message = error.to_string();
    assert!(message.contains("ComplexScalar"), "{message}");
    assert!(message.contains("(f64, f64)"), "{message}");
}

#[test]
fn converts_complex_scalar_in_real_then_imaginary_order() {
    let value = OctaveType::ComplexScalar(2.0, 3.0)
        .try_into_tuple_f64()
        .unwrap();
    assert_eq!(value, (2.0, 3.0));
}
