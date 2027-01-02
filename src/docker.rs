use std::io;
use std::sync::atomic::{AtomicU64, Ordering};

use bollard::container::LogOutput;
use bollard::exec::{CreateExecOptions, StartExecResults};
use futures_util::TryStreamExt;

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
    next_workspace_id: AtomicU64,
}

impl Interpreter {
    pub(crate) fn try_new() -> Result<Self, Error> {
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

            Ok(Self {
                docker,
                id,
                next_workspace_id: AtomicU64::new(0),
            })
        })
    }

    pub(crate) fn try_eval(&self, input: &str) -> Result<InterpreterResults, Error> {
        let workspace_id = self.next_workspace_id.fetch_add(1, Ordering::Relaxed);
        let workspace = format!("/tmp/mocktave-workspace-{workspace_id}.txt");
        let script = format!("{input}\n\nsave(\"-text\", \"{workspace}\", \"*\");");

        tokio::runtime::Runtime::new()?.block_on(async {
            let frames = match self.run_exec(vec!["octave", "--eval", &script], true).await {
                Ok(frames) => frames,
                Err(error) => {
                    let _ = self
                        .run_exec(vec!["rm", "-f", "--", &workspace], false)
                        .await;
                    return Err(error);
                }
            };
            let (stdout, stderr) = split_output(frames);

            // This exec reads and removes only the saved workspace. Its output
            // stays separate from the Octave process streams.
            let workspace_frames = self
                .run_exec(
                    vec![
                        "sh",
                        "-c",
                        "cat -- \"$1\"; status=$?; rm -f -- \"$1\" && exit \"$status\"",
                        "mocktave-read-workspace",
                        &workspace,
                    ],
                    false,
                )
                .await?;
            let (raw, _) = split_output(workspace_frames);
            Ok(InterpreterResults::from(raw).with_streams(stdout, stderr))
        })
    }

    async fn run_exec(&self, command: Vec<&str>, echo: bool) -> Result<Vec<LogOutput>, Error> {
        let exec = self
            .docker
            .create_exec(
                &self.id,
                CreateExecOptions {
                    attach_stdout: Some(true),
                    attach_stderr: Some(true),
                    tty: Some(false),
                    cmd: Some(command),
                    ..Default::default()
                },
            )
            .await?
            .id;
        let StartExecResults::Attached { mut output, .. } =
            self.docker.start_exec(&exec, None).await?
        else {
            return Err(io::Error::other("Docker exec did not attach its output").into());
        };

        let mut frames = Vec::new();
        while let Some(frame) = output.try_next().await? {
            if echo {
                print!("{frame}");
            }
            frames.push(frame);
        }

        let status = self.docker.inspect_exec(&exec).await?.exit_code;
        if status != Some(0) {
            let bytes: Vec<_> = frames
                .iter()
                .flat_map(|frame| frame.as_ref())
                .copied()
                .collect();
            return Err(Error::DockerExecution {
                status,
                output: String::from_utf8_lossy(&bytes).into_owned(),
            });
        }

        Ok(frames)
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

fn split_output(frames: Vec<LogOutput>) -> (String, String) {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    for frame in frames {
        match frame {
            LogOutput::StdOut { message } | LogOutput::Console { message } => {
                stdout.extend_from_slice(&message);
            }
            LogOutput::StdErr { message } => stderr.extend_from_slice(&message),
            LogOutput::StdIn { .. } => {}
        }
    }
    // A multibyte character can span more than one Docker frame.
    (
        String::from_utf8_lossy(&stdout).into_owned(),
        String::from_utf8_lossy(&stderr).into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_docker_streams_before_decoding_utf8() {
        let frames = vec![
            LogOutput::StdOut {
                message: b"caf\xc3".as_slice().into(),
            },
            LogOutput::StdErr {
                message: "warning: hello stderr\n".into(),
            },
            LogOutput::StdOut {
                message: b"\xa9\n".as_slice().into(),
            },
        ];

        let (stdout, stderr) = split_output(frames);
        assert_eq!(stdout, "café\n");
        assert_eq!(stderr, "warning: hello stderr\n");
    }

    #[test]
    fn reports_combined_docker_console_output_on_stdout() {
        let frame = LogOutput::Console {
            message: "combined output\n".into(),
        };

        let (stdout, stderr) = split_output(vec![frame]);
        assert_eq!(stdout, "combined output\n");
        assert!(stderr.is_empty());
    }
}
