use crate::{Error, InterpreterResults};

/// Reuse a Docker container for multiple evaluations.
///
/// Each evaluation starts a fresh Octave process; variables do not persist between calls.
/// ```
/// let interp = mocktave::Interpreter::default();
/// let res1 = interp.eval("a = 5+2");
/// assert_eq!(res1.get_scalar("a").unwrap(), 7_f64);
/// let res2 = interp.eval("a = ones(2, 2)");
/// assert_eq!(res2.get_matrix("a").unwrap(), vec![vec![1.0_f64; 2]; 2]);
/// let res3 = interp.eval("a = 'asdf'");
/// assert_eq!(res3.get_string("a").unwrap(), "asdf");
/// ```
pub struct Interpreter {
    docker: bollard::Docker,
    id: String,
}

impl Interpreter {
    pub(crate) fn try_new() -> Result<Self, Error> {
        use futures_util::TryStreamExt;
        tokio::runtime::Runtime::new()?.block_on(async {
            let docker = bollard::Docker::connect_with_local_defaults()?;
            docker
                .create_image(
                    Some(bollard::image::CreateImageOptions {
                        from_image: "gnuoctave/octave",
                        tag: "8.1.0",
                        ..Default::default()
                    }),
                    None,
                    None,
                )
                .try_collect::<Vec<_>>()
                .await?;

            let alpine_config = bollard::container::Config {
                image: Some("gnuoctave/octave:8.1.0"),
                tty: Some(true),
                ..Default::default()
            };

            let id = docker
                .create_container::<&str, &str>(None, alpine_config)
                .await?
                .id;

            docker.start_container::<String>(&id, None).await?;

            Ok(Interpreter { docker, id })
        })
    }
}

impl Interpreter {
    /// This function does the heavy lifting in the interpreter struct.
    pub(crate) fn try_eval(&self, input: &str) -> Result<InterpreterResults, Error> {
        use futures_util::stream::StreamExt;
        tokio::runtime::Runtime::new()?.block_on(async {
            // non interactive
            let exec = self
                .docker
                .create_exec(
                    &self.id.clone(),
                    bollard::exec::CreateExecOptions {
                        attach_stdout: Some(true),
                        attach_stderr: Some(true),
                        cmd: Some(vec![
                            "octave",
                            "--eval",
                            &(input.to_string() + "\n\nsave(\"-\", \"*\");"),
                        ]),
                        ..Default::default()
                    },
                )
                .await?
                .id;

            let mut raw = String::new();
            let mut stdout = String::new();
            let mut stderr = String::new();

            if let bollard::exec::StartExecResults::Attached { mut output, .. } =
                self.docker.start_exec(&exec, None).await?
            {
                while let Some(msg) = output.next().await {
                    let msg = msg?;
                    print!("{}", msg);
                    record_log_output(&msg, &mut raw, &mut stdout, &mut stderr);
                }
            } else {
                unreachable!();
            }

            let status = self.docker.inspect_exec(&exec).await?.exit_code;
            if status != Some(0) {
                return Err(Error::DockerExecution {
                    status,
                    output: raw,
                });
            }
            Ok(InterpreterResults::from(raw).with_streams(stdout, stderr))
        })
    }
}

impl Drop for Interpreter {
    fn drop(&mut self) {
        if let Ok(runtime) = tokio::runtime::Runtime::new() {
            let _ = runtime.block_on(self.docker.remove_container(
                &self.id,
                Some(bollard::container::RemoveContainerOptions {
                    force: true,
                    ..Default::default()
                }),
            ));
        }
    }
}

fn record_log_output(
    msg: &bollard::container::LogOutput,
    raw: &mut String,
    stdout: &mut String,
    stderr: &mut String,
) {
    let text = msg.to_string();
    raw.push_str(&text);
    match msg {
        bollard::container::LogOutput::StdOut { .. }
        | bollard::container::LogOutput::Console { .. } => stdout.push_str(&text),
        bollard::container::LogOutput::StdErr { .. } => stderr.push_str(&text),
        bollard::container::LogOutput::StdIn { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bollard::container::LogOutput;

    #[test]
    fn separates_docker_stdout_and_stderr_frames() {
        let mut raw = String::new();
        let mut stdout = String::new();
        let mut stderr = String::new();

        let frames = [
            LogOutput::StdOut {
                message: "hello stdout\n# name: x\n# type: scalar\n42\n".into(),
            },
            LogOutput::StdErr {
                message: "warning: hello stderr\n".into(),
            },
        ];
        for frame in &frames {
            record_log_output(frame, &mut raw, &mut stdout, &mut stderr);
        }

        let result = InterpreterResults::from(raw).with_streams(stdout, stderr);
        assert_eq!(result.get_scalar("x"), Some(42.0));
        assert!(result.stdout().contains("hello stdout"));
        assert!(!result.stdout().contains("hello stderr"));
        assert!(result.stderr().contains("hello stderr"));
        assert!(!result.stderr().contains("hello stdout"));
    }

    #[test]
    fn reports_combined_docker_console_output_on_stdout() {
        let mut raw = String::new();
        let mut stdout = String::new();
        let mut stderr = String::new();

        let frame = LogOutput::Console {
            message: "combined output\n# name: x\n# type: scalar\n7\n".into(),
        };
        record_log_output(&frame, &mut raw, &mut stdout, &mut stderr);

        let result = InterpreterResults::from(raw).with_streams(stdout, stderr);
        assert_eq!(result.get_scalar("x"), Some(7.0));
        assert!(result.stdout().contains("combined output"));
        assert_eq!(result.stderr(), "");
    }
}
