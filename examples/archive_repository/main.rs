use createos::{ArchiveSource, Client, CreateSandboxRequest, ExecOptions, RunCommandRequest};

#[tokio::main]
async fn main() -> createos::Result<()> {
    let client = Client::from_env()?;
    let sandbox = client
        .create_sandbox(CreateSandboxRequest {
            shape: "s-1vcpu-1gb".into(),
            rootfs: Some("devbox:1".into()),
            timeout_minutes: Some(10),
            source: Some(
                ArchiveSource {
                    url: std::env::var("ARCHIVE_URL").unwrap_or_default(),
                    strip_components: 1,
                }
                .into(),
            ),
            ..Default::default()
        })
        .await?;
    println!("created: {}", sandbox.id());
    let result = async {
        for (cwd, expected) in [(None, "/workspace/repo"), (Some("/tmp"), "/tmp")] {
            let output = sandbox
                .run_command(
                    RunCommandRequest {
                        command: "pwd".into(),
                        ..Default::default()
                    },
                    ExecOptions {
                        cwd: cwd.map(str::to_owned),
                        ..Default::default()
                    },
                )
                .await?;
            if output.result.exit_code != 0
                || !output.result.error_message.is_empty()
                || output.result.standard_output.trim() != expected
            {
                return Err(createos::Error::InvalidArgument(
                    "archive directory inspection failed".into(),
                ));
            }
        }
        Ok(())
    }
    .await;
    // Cleanup runs even when a directory check or command request failed.
    let cleanup = sandbox.destroy().await;
    if cleanup.is_ok() {
        println!("destroyed: {}", sandbox.id());
    }
    result?;
    cleanup?;
    println!("Archive extracted into /workspace/repo");
    Ok(())
}
