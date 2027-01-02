#![cfg(feature = "docker")]

use mocktave::{Backend, Error, Interpreter};

#[test]
fn captures_docker_workspace_and_process_streams_separately() {
    let interpreter = Interpreter::new(Backend::Docker).unwrap();
    let result = interpreter
        .try_eval(
            "disp('mocktave progress'); \
             warning('mocktave diagnostic'); \
             label = ['café', char(13), char(10), 'second']; \
             x = 42;",
        )
        .unwrap();

    assert_eq!(result.get_scalar("x"), Some(42.0));
    assert_eq!(
        result.get_string("label").as_deref(),
        Some("café\r\nsecond")
    );
    assert!(result.raw.contains("# name: x"));
    assert!(result.raw.contains("café\r\nsecond"));
    assert!(!result.raw.contains("mocktave progress"));
    assert!(!result.raw.contains("mocktave diagnostic"));
    assert!(result.stdout().contains("mocktave progress"));
    assert!(!result.stdout().contains("mocktave diagnostic"));
    assert!(!result.stdout().contains("# name: x"));
    assert!(result.stderr().contains("mocktave diagnostic"));
    assert!(!result.stderr().contains("mocktave progress"));
    assert!(!result.stderr().contains("# name: x"));
}

#[test]
fn preserves_docker_failure_diagnostics_and_reuses_the_container() {
    let interpreter = Interpreter::new(Backend::Docker).unwrap();
    let error = interpreter
        .try_eval("disp('before failure'); error('deliberate failure');")
        .unwrap_err();

    match error {
        Error::DockerExecution { status, output } => {
            assert!(matches!(status, Some(code) if code != 0));
            assert!(output.contains("before failure"));
            assert!(output.contains("deliberate failure"));
        }
        other => panic!("expected Octave's Docker execution error, got {other}"),
    }

    let result = interpreter.try_eval("x = 17;").unwrap();
    assert_eq!(result.get_scalar("x"), Some(17.0));
    assert!(!result.raw.contains("before failure"));
    assert!(!result.stdout().contains("before failure"));
}
